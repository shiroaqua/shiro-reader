mod container;
mod cover;
mod detection;
mod metadata;
#[cfg(test)]
mod tests;

pub(super) use container::BookFileContentReader;
pub use detection::detect_book_file_type;
pub use metadata::extract_book_metadata_title;

use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use blake3::Hash;
use bytes::Bytes;
use dashmap::DashMap;
use futures_util::{StreamExt, stream};
use image::ImageFormat;
use pdfium_render::prelude::Pdfium;
use rayon::prelude::*;
use shiro_application::library::ports::{
    BookFileMetadata, BookFileStorageError, BookFileStore, CoverByteStream,
    ExtractedBookMetadata, OpenedBookFile,
};
use shiro_domain::library::book::{navigation::BookNavigation, value_objects::BookFileType};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, Take},
};
use tokio_util::io::ReaderStream;

use super::book_navigation;
use container::{
    BOOK_FILE_HEADER_SIZE, BOOK_FILE_VERSION, encode_book_file_header, open_book_content_reader,
    read_book_file_exact_at, read_book_file_hash, read_book_file_type,
};
use cover::{blank_cover, extract_epub_cover, inspect_pdf_on_import};
use metadata::extract_book_metadata_from_file;

// -----------------------------------------------------------------------------
// Storage Types & Lifecycle
// -----------------------------------------------------------------------------

const COVERS_DIR_NAME: &str = "covers";
const TEMP_DIR_NAME: &str = ".temp";
const IMPORT_BUFFER_SIZE: usize = 64 * 1024;

pub type StorageResult<T> = Result<T, BookFileStorageError>;

pub struct LocalBookFileStorage {
    dir: PathBuf,
    ext: String,
    files: Arc<DashMap<Hash, BookFileMetadata>>,
    covers: Arc<DashMap<Hash, (PathBuf, ImageFormat)>>,
    pdfium: Option<Arc<Mutex<Pdfium>>>,
}

impl LocalBookFileStorage {
    pub fn new(
        dir: PathBuf,
        ext: impl Into<String>,
        pdfium: Option<Arc<Mutex<Pdfium>>>,
    ) -> StorageResult<Self> {
        if dir.exists() && !dir.is_dir() {
            return Err(BookFileStorageError::Io(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("book storage path is not a directory: {}", dir.display()),
            )));
        }
        std::fs::create_dir_all(dir.join(COVERS_DIR_NAME))?;
        // 必须保证临时目录和目标目录在同一文件系统中，否则无法保证原子替换。
        std::fs::create_dir_all(dir.join(TEMP_DIR_NAME))?;

        Ok(Self {
            dir,
            ext: ext.into(),
            files: Arc::new(DashMap::new()),
            covers: Arc::new(DashMap::new()),
            pdfium,
        })
    }

    fn book_file_path(&self, hash: &Hash) -> PathBuf {
        self.dir
            .join(hash.to_hex().as_str())
            .with_extension(&self.ext)
    }

    pub fn scan(&mut self) -> io::Result<()> {
        let (files, covers) = scan_book_storage(&self.dir, &self.ext)?;
        self.files = Arc::new(files);
        self.covers = Arc::new(covers);
        Ok(())
    }

    pub async fn scan_async(mut self) -> io::Result<Self> {
        let dir = self.dir.clone();
        let ext = self.ext.clone();
        let (files, covers) = tokio::task::spawn_blocking(move || scan_book_storage(&dir, &ext))
            .await
            .map_err(|err| io::Error::other(format!("book storage scan panicked: {err}")))??;
        self.files = Arc::new(files);
        self.covers = Arc::new(covers);
        Ok(self)
    }

    /// Extracts the unified navigation index (TOC and linear units) for a stored book file.
    ///
    /// Returns an empty [`BookNavigation`] if the file is missing or parsing fails,
    /// logging a warning with the failure reason.
    pub async fn extract_navigation(&self, hash: &Hash) -> BookNavigation {
        let Some(meta) = self.get_meta(hash) else {
            tracing::warn!(
                hash = %hash.to_hex(),
                reason = "book file metadata not found in storage",
                "failed to extract book navigation, returning empty navigation"
            );
            return BookNavigation::empty();
        };

        let path = self.book_file_path(hash);
        let pdfium = self.pdfium.clone();
        let hash_hex = hash.to_hex().to_string();
        let log_hash = hash_hex.clone();
        let log_path = path.display().to_string();

        match tokio::task::spawn_blocking(move || {
            extract_book_navigation_from_file(&path, meta, pdfium.as_deref(), &hash_hex)
        })
        .await
        {
            Ok(Ok(navigation)) => navigation,
            Ok(Err(err)) => {
                tracing::warn!(
                    hash = %log_hash,
                    file_type = %meta.file_type,
                    path = %log_path,
                    reason = %format!("{err:#}"),
                    "failed to extract book navigation, returning empty navigation"
                );
                BookNavigation::empty()
            }
            Err(err) => {
                tracing::warn!(
                    hash = %log_hash,
                    file_type = %meta.file_type,
                    path = %log_path,
                    reason = %err,
                    "book navigation extraction task failed, returning empty navigation"
                );
                BookNavigation::empty()
            }
        }
    }

    /// Best-effort extracts embedded descriptive metadata from a stored book file.
    ///
    /// Returns an empty [`ExtractedBookMetadata`] if the file is missing or parsing fails.
    pub async fn extract_metadata(&self, hash: &Hash) -> ExtractedBookMetadata {
        let Some(meta) = self.get_meta(hash) else {
            tracing::warn!(
                hash = %hash.to_hex(),
                reason = "book file metadata not found in storage",
                "failed to extract book metadata, returning empty metadata"
            );
            return ExtractedBookMetadata::default();
        };

        let path = self.book_file_path(hash);
        let pdfium = self.pdfium.clone();
        let log_hash = hash.to_hex().to_string();
        let log_path = path.display().to_string();

        match tokio::task::spawn_blocking(move || {
            extract_book_metadata_from_file(&path, meta, pdfium.as_deref())
        })
        .await
        {
            Ok(Ok(extracted)) => extracted,
            Ok(Err(err)) => {
                tracing::warn!(
                    hash = %log_hash,
                    file_type = %meta.file_type,
                    path = %log_path,
                    reason = %format!("{err:#}"),
                    "failed to extract book metadata, returning empty metadata"
                );
                ExtractedBookMetadata::default()
            }
            Err(err) => {
                tracing::warn!(
                    hash = %log_hash,
                    file_type = %meta.file_type,
                    path = %log_path,
                    reason = %err,
                    "book metadata extraction task failed, returning empty metadata"
                );
                ExtractedBookMetadata::default()
            }
        }
    }
}

// -----------------------------------------------------------------------------
// BookFileStore Implementation
// -----------------------------------------------------------------------------

impl BookFileStore for LocalBookFileStorage {
    type Reader = Take<File>;

    fn get_meta(&self, hash: &Hash) -> Option<BookFileMetadata> {
        // 书籍永不删除，因此这边的线程安全问题无需在意。
        self.files.get(hash).map(|entry| *entry.value())
    }

    async fn import<R>(&self, hash: &Hash, mut reader: R) -> Result<(), BookFileStorageError>
    where
        R: AsyncRead + Unpin + Send,
    {
        let temp_dir = self.dir.join(TEMP_DIR_NAME);
        let mut temp_file = tempfile::NamedTempFile::new_in(&temp_dir)?;
        let std_writer = temp_file.as_file().try_clone()?;
        let mut async_writer = File::from_std(std_writer);

        // 预留文件头空间，finalize 阶段原地回填，避免整本文件二次磁盘拷贝。
        async_writer
            .write_all(&[0u8; BOOK_FILE_HEADER_SIZE as usize])
            .await?;

        let mut hasher = blake3::Hasher::new();
        let mut file_size = 0u64;
        let mut buf = vec![0u8; IMPORT_BUFFER_SIZE];
        loop {
            let bytes_read = reader.read(&mut buf).await?;
            if bytes_read == 0 {
                break;
            }
            let chunk = &buf[..bytes_read];
            hasher.update(chunk);
            async_writer.write_all(chunk).await?;
            file_size += bytes_read as u64;
        }
        async_writer.flush().await?;
        drop(async_writer);

        let file_hash = hasher.finalize();
        if file_hash != *hash {
            return Err(BookFileStorageError::HashMismatch);
        }

        let dir = self.dir.clone();
        let ext = self.ext.clone();
        let pdfium = self.pdfium.clone();
        let files = Arc::clone(&self.files);
        let covers = Arc::clone(&self.covers);
        tokio::task::spawn_blocking(move || {
            let temp_dir = dir.join(TEMP_DIR_NAME);

            // 独立作用域确保克隆句柄在回填 Header 和 persist_noclobber 前关闭（兼容 Windows）。
            let (file_type, page_count, extracted_cover) = {
                let mut content = BookFileContentReader::new(
                    temp_file.as_file().try_clone()?,
                    BOOK_FILE_HEADER_SIZE,
                    file_size,
                )?;

                let file_type = match detect_book_file_type(&mut content) {
                    Ok(file_type) => file_type,
                    Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                        return Err(BookFileStorageError::Unsupported);
                    }
                    Err(err) => return Err(BookFileStorageError::Io(err)),
                };

                content.seek(SeekFrom::Start(0))?;
                let (page_count, cover) = match file_type {
                    BookFileType::PDF => match pdfium.as_deref() {
                        Some(pdfium) => inspect_pdf_on_import(content, pdfium),
                        None => (None, Err(anyhow::anyhow!("Pdfium library is not loaded"))),
                    },
                    BookFileType::EPUB => (None, extract_epub_cover(content)),
                };
                let cover =
                    cover.and_then(|bytes| Ok((image::guess_format(&bytes)?, Bytes::from(bytes))));

                (file_type, page_count, cover)
            };

            let (cover_format, cover) = match extracted_cover {
                Ok(pair) => pair,
                Err(err) => {
                    tracing::warn!(
                        hash = %file_hash.to_hex(),
                        file_type = %file_type,
                        error = %err,
                        "failed to extract cover image, falling back to blank PNG cover"
                    );
                    (ImageFormat::Png, blank_cover())
                }
            };

            let header = encode_book_file_header(file_type, &file_hash, file_size, page_count);

            temp_file.seek(SeekFrom::Start(0))?;
            temp_file.write_all(&header)?;
            temp_file.as_file_mut().flush()?;

            let hash_hex = file_hash.to_hex().to_string();
            let cover_path = dir
                .join(COVERS_DIR_NAME)
                .join(&hash_hex)
                .with_extension(cover_format.extensions_str()[0]);
            let mut temp_cover_file = tempfile::NamedTempFile::new_in(&temp_dir)?;
            temp_cover_file.write_all(&cover)?;
            temp_cover_file.as_file_mut().flush()?;
            drop(cover);

            match temp_cover_file.persist_noclobber(&cover_path) {
                Ok(_) => {}
                Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {
                    tracing::debug!(path = %cover_path.display(), "reusing existing cover file");
                }
                Err(err) => return Err(BookFileStorageError::Io(err.error)),
            }

            let final_path = dir.join(&hash_hex).with_extension(ext);
            match temp_file.persist_noclobber(&final_path) {
                Ok(_) => {
                    covers.insert(file_hash, (cover_path, cover_format));
                    files.insert(
                        file_hash,
                        BookFileMetadata {
                            file_type,
                            size: file_size,
                            page_count,
                        },
                    );
                    Ok(())
                }
                Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {
                    Err(BookFileStorageError::AlreadyExists)
                }
                Err(err) => Err(BookFileStorageError::Io(err.error)),
            }
        })
        .await
        .map_err(|err| {
            BookFileStorageError::Io(io::Error::other(format!(
                "book file finalization task failed: {err}"
            )))
        })?
    }

    async fn open_range(
        &self,
        hash: &Hash,
        offset: u64,
        length: Option<u64>,
    ) -> Result<OpenedBookFile<Self::Reader>, BookFileStorageError> {
        let meta = self.get_meta(hash).ok_or(BookFileStorageError::NotFound)?;
        let is_empty_req = length == Some(0) || (meta.size == 0 && offset == 0 && length.is_none());
        let in_bounds = if is_empty_req {
            offset <= meta.size
        } else {
            offset < meta.size
        };
        if !in_bounds {
            return Err(BookFileStorageError::RangeOutOfBounds {
                offset,
                len: length,
                size: meta.size,
            });
        }

        let remaining = meta.size - offset;
        let actual_len = length.map_or(remaining, |n| n.min(remaining));
        let physical_offset = BOOK_FILE_HEADER_SIZE.checked_add(offset).ok_or_else(|| {
            BookFileStorageError::Io(io::Error::from(io::ErrorKind::InvalidInput))
        })?;

        let path = self.book_file_path(hash);
        let mut file = match File::open(&path).await {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(BookFileStorageError::NotFound);
            }
            Err(err) => return Err(BookFileStorageError::Io(err)),
        };

        let mut version = [0u8; 1];
        file.read_exact(&mut version).await?;
        if version[0] != BOOK_FILE_VERSION {
            return Err(BookFileStorageError::Unsupported);
        }

        file.seek(SeekFrom::Start(physical_offset)).await?;
        Ok(OpenedBookFile {
            reader: file.take(actual_len),
            total_size: meta.size,
            offset,
            length: actual_len,
        })
    }

    async fn read_exact_at(
        &self,
        hash: &Hash,
        offset: u64,
        len: usize,
    ) -> Result<Bytes, BookFileStorageError> {
        let meta = self.get_meta(hash).ok_or(BookFileStorageError::NotFound)?;
        if len == 0 {
            return if offset <= meta.size {
                Ok(Bytes::new())
            } else {
                Err(BookFileStorageError::RangeOutOfBounds {
                    offset,
                    len: Some(0),
                    size: meta.size,
                })
            };
        }

        let len_u64 = u64::try_from(len).map_err(|_| BookFileStorageError::RangeOutOfBounds {
            offset,
            len: Some(u64::MAX),
            size: meta.size,
        })?;
        if offset
            .checked_add(len_u64)
            .is_none_or(|end| end > meta.size)
        {
            return Err(BookFileStorageError::RangeOutOfBounds {
                offset,
                len: Some(len_u64),
                size: meta.size,
            });
        }

        let physical_offset = BOOK_FILE_HEADER_SIZE.checked_add(offset).ok_or_else(|| {
            BookFileStorageError::Io(io::Error::from(io::ErrorKind::InvalidInput))
        })?;
        let path = self.book_file_path(hash);

        tokio::task::spawn_blocking(move || read_book_file_exact_at(&path, physical_offset, len))
            .await
            .map_err(|err| {
                BookFileStorageError::Io(io::Error::other(format!(
                    "book file positional read task failed: {err}"
                )))
            })?
    }

    async fn open_cover(
        &self,
        hash: Hash,
    ) -> Result<(CoverByteStream, String), BookFileStorageError> {
        let cover = self.covers.get(&hash).map(|cover| cover.value().clone());
        if let Some((path, format)) = cover {
            match File::open(path).await {
                Ok(file) => {
                    return Ok((
                        ReaderStream::new(file).boxed(),
                        format.to_mime_type().to_owned(),
                    ));
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }

        let data = blank_cover();
        let stream = stream::once(async move { Ok(data) });
        Ok((stream.boxed(), ImageFormat::Png.to_mime_type().to_owned()))
    }

    async fn extract_navigation(&self, hash: &Hash) -> BookNavigation {
        LocalBookFileStorage::extract_navigation(self, hash).await
    }

    async fn extract_metadata(&self, hash: &Hash) -> ExtractedBookMetadata {
        LocalBookFileStorage::extract_metadata(self, hash).await
    }
}

// -----------------------------------------------------------------------------
// Navigation Extraction Bridge
// -----------------------------------------------------------------------------

fn extract_book_navigation_from_file(
    path: &Path,
    meta: BookFileMetadata,
    pdfium: Option<&Mutex<Pdfium>>,
    hash_hex: &str,
) -> anyhow::Result<BookNavigation> {
    let content = open_book_content_reader(path, meta.size)?;
    match meta.file_type {
        BookFileType::EPUB => book_navigation::extract_epub_navigation(content, hash_hex),
        BookFileType::PDF => match pdfium {
            Some(pdfium) => book_navigation::extract_pdf_navigation(content, pdfium, hash_hex),
            None => Err(anyhow::anyhow!("Pdfium library is not loaded")),
        },
    }
}

// -----------------------------------------------------------------------------
// Startup Storage Scan
// -----------------------------------------------------------------------------

type ScannedBookStorage = (
    DashMap<Hash, BookFileMetadata>,
    DashMap<Hash, (PathBuf, ImageFormat)>,
);

fn scan_book_storage(dir: &Path, ext: &str) -> io::Result<ScannedBookStorage> {
    let files = Arc::new(DashMap::new());
    std::fs::read_dir(dir)?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.is_file()
                && path.file_stem().is_some()
                && path.extension().and_then(|s| s.to_str()) == Some(ext))
            .then_some(path)
        })
        .par_bridge()
        .for_each(|path| {
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut hasher = blake3::Hasher::new();
            let mut file = match std::fs::File::open(&path) {
                Ok(f) => f,
                Err(err) => {
                    tracing::warn!("Skipped: Cannot open file {}: {}", file_name, err);
                    return;
                }
            };
            let mut version = [0u8; 1];
            if file.read_exact(&mut version).is_err() || version[0] != BOOK_FILE_VERSION {
                tracing::warn!("Skipped: Unsupported book file version: {}", file_name);
                return;
            }
            let file_type = match read_book_file_type(&mut file) {
                Ok(ft) => ft,
                Err(err) => {
                    tracing::warn!("Skipped: Cannot read file type from {}: {}", file_name, err);
                    return;
                }
            };
            let file_hash = match read_book_file_hash(&mut file) {
                Ok(h) => h,
                Err(err) => {
                    tracing::warn!("Skipped: Cannot read file hash from {}: {}", file_name, err);
                    return;
                }
            };
            let mut size_bytes = [0u8; 8];
            if let Err(err) = file.read_exact(&mut size_bytes) {
                tracing::warn!("Skipped: Cannot read file size from {}: {}", file_name, err);
                return;
            }
            let file_size = u64::from_be_bytes(size_bytes);

            let mut page_count_bytes = [0u8; 4];
            if let Err(err) = file.read_exact(&mut page_count_bytes) {
                tracing::warn!("Skipped: Cannot read page count from {}: {}", file_name, err);
                return;
            }
            let raw_page_count = u32::from_be_bytes(page_count_bytes);
            let page_count = match file_type {
                BookFileType::PDF => (raw_page_count > 0).then_some(raw_page_count),
                BookFileType::EPUB => None,
            };

            let actual_size = match std::io::copy(
                &mut Read::by_ref(&mut file).take(file_size),
                &mut hasher,
            ) {
                Ok(size) => size,
                Err(err) => {
                    tracing::warn!("Skipped: Invalid file {}: {}", file_name, err);
                    return;
                }
            };
            let has_trailing_data = match file.read(&mut [0u8; 1]) {
                Ok(size) => size != 0,
                Err(err) => {
                    tracing::warn!(
                        "Skipped: Cannot validate file length for {}: {}",
                        file_name,
                        err
                    );
                    return;
                }
            };

            let calculated_hash = hasher.finalize();
            if !has_trailing_data
                && file_size == actual_size
                && file_hash == calculated_hash
                && path.file_stem().and_then(|stem| stem.to_str())
                    == Some(file_hash.to_hex().as_str())
            {
                files.insert(
                    calculated_hash,
                    BookFileMetadata {
                        file_type,
                        size: file_size,
                        page_count,
                    },
                );
                tracing::debug!("loaded: {}", file_name);
            } else {
                tracing::warn!(
                    "Skipped: Book file integrity mismatch: {}. Expected: {} ({} bytes), Calculated: {} ({} bytes)",
                    file_name,
                    file_hash.to_hex(),
                    file_size,
                    calculated_hash.to_hex(),
                    actual_size
                );
            }
        });

    let files = Arc::try_unwrap(files).expect("scan owns all handles to files map");
    tracing::info!("Loaded {} books", files.len());

    let covers = DashMap::new();
    for entry in std::fs::read_dir(dir.join(COVERS_DIR_NAME))? {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }
        let Some(hash) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| Hash::from_hex(stem).ok())
        else {
            continue;
        };
        let format = std::fs::File::open(&path)
            .and_then(|file| {
                image::ImageReader::new(std::io::BufReader::new(file)).with_guessed_format()
            })
            .ok()
            .and_then(|reader| reader.format());
        if let Some(format) = format {
            covers.insert(hash, (path, format));
        }
    }

    Ok((files, covers))
}
