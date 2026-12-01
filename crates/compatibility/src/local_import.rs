use std::{
    future::Future,
    io::{self, ErrorKind, SeekFrom},
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
};

use shiro_core::{
    application::library::{
        book::{
            commands::CreateBookCommand,
            dto::GetBookOutput,
            file::errors::BookFileApplicationError,
        },
        errors::LibraryApplicationError,
    },
    infrastructure::{
        library_runtime::LocalLibrary,
        storage::book_file_storage::{detect_book_type, extract_book_file_metadata_title},
    },
};
use shiro_error_catalog::ErrorCode;
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, ReadBuf},
};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

use crate::cloud_client::{CloudClient, staging_limit_error};

pub(crate) const STREAM_CHUNK_BYTES: usize = 64 * 1024;

pub type ImportProgressCallback<'a> = &'a mut (dyn FnMut(u64) + Send);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileProbeStatus {
    Exists,
    Missing,
}

#[derive(Clone)]
pub(crate) enum ImportTarget {
    Local(Arc<LocalLibrary>),
    Cloud {
        client: Arc<CloudClient>,
        temp_dir: PathBuf,
    },
}

impl ImportTarget {
    pub(crate) fn is_cloud(&self) -> bool {
        matches!(self, Self::Cloud { .. })
    }

    pub(crate) fn size_limit(&self) -> Option<(u64, ErrorCode)> {
        match self {
            Self::Local(_) => None,
            Self::Cloud { client, .. } => {
                let max_bytes = client.max_upload_bytes();
                Some((max_bytes, staging_limit_error(max_bytes)))
            }
        }
    }

    pub(crate) fn staging_temp_dir(&self) -> PathBuf {
        match self {
            Self::Local(library) => library.root_dir().join("books").join(".temp"),
            Self::Cloud { temp_dir, .. } => temp_dir.clone(),
        }
    }

    pub(crate) async fn probe_file(&self, hash: &str) -> Result<FileProbeStatus, ErrorCode> {
        match self {
            Self::Local(library) => match library.book_file_service().probe_book_file(hash) {
                Ok(_) => Ok(FileProbeStatus::Exists),
                Err(LibraryApplicationError::BookFile(BookFileApplicationError::NotFound)) => {
                    Ok(FileProbeStatus::Missing)
                }
                Err(err) => Err(ErrorCode::from(&err)),
            },
            Self::Cloud { client, .. } => match client.file_exists(hash).await? {
                true => Ok(FileProbeStatus::Exists),
                false => Ok(FileProbeStatus::Missing),
            },
        }
    }

    pub(crate) async fn store_staged_file(
        &self,
        hash: &str,
        size: u64,
        file_name: &str,
        file: File,
        cancel: &CancellationToken,
        on_progress: Option<ImportProgressCallback<'_>>,
    ) -> Result<(), ErrorCode> {
        match self {
            Self::Local(library) => {
                if cancel.is_cancelled() {
                    return Err(ErrorCode::ImportCancelled);
                }
                let cancelled_flag = Arc::new(AtomicBool::new(false));
                let reader = CancellableProgressReader::new(
                    file,
                    cancel.clone(),
                    Arc::clone(&cancelled_flag),
                    on_progress,
                );
                match library
                    .book_file_service()
                    .upload_book_file(hash.to_owned(), size, reader)
                    .await
                {
                    Ok(())
                    | Err(LibraryApplicationError::BookFile(
                        BookFileApplicationError::AlreadyExists,
                    )) => Ok(()),
                    Err(_) if cancelled_flag.load(Ordering::Relaxed) || cancel.is_cancelled() => {
                        Err(ErrorCode::ImportCancelled)
                    }
                    Err(err) => Err(ErrorCode::from(&err)),
                }
            }
            Self::Cloud { client, .. } => {
                client
                    .upload_staged_book_file(hash, file_name, file, size, cancel, on_progress)
                    .await
            }
        }
    }

    pub(crate) async fn create_book(
        &self,
        title: String,
        file_hash: String,
    ) -> Result<GetBookOutput, ErrorCode> {
        match self {
            Self::Local(library) => library
                .book_command_service()
                .create_book(CreateBookCommand { title, file_hash })
                .await
                .map(Into::into)
                .map_err(|err| ErrorCode::from(&err)),
            Self::Cloud { client, .. } => {
                client.create_book(title, file_hash).await.map(Into::into)
            }
        }
    }
}

struct CancellableProgressReader<'a, R> {
    inner: R,
    cancel: CancellationToken,
    cancelled_fut: Pin<Box<WaitForCancellationFutureOwned>>,
    cancelled_flag: Arc<AtomicBool>,
    bytes_read: u64,
    on_progress: Option<ImportProgressCallback<'a>>,
}

impl<'a, R> CancellableProgressReader<'a, R> {
    fn new(
        inner: R,
        cancel: CancellationToken,
        cancelled_flag: Arc<AtomicBool>,
        on_progress: Option<ImportProgressCallback<'a>>,
    ) -> Self {
        let cancelled_fut = Box::pin(cancel.clone().cancelled_owned());
        Self {
            inner,
            cancel,
            cancelled_fut,
            cancelled_flag,
            bytes_read: 0,
            on_progress,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for CancellableProgressReader<'_, R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.cancel.is_cancelled() {
            this.cancelled_flag.store(true, Ordering::Relaxed);
            return Poll::Ready(Err(io::Error::new(
                ErrorKind::Interrupted,
                "import cancelled",
            )));
        }

        let before = buf.filled().len();
        match Pin::new(&mut this.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                let delta = buf.filled().len() - before;
                if delta > 0 {
                    this.bytes_read = this.bytes_read.saturating_add(delta as u64);
                    if let Some(cb) = this.on_progress.as_deref_mut() {
                        cb(this.bytes_read);
                    }
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            Poll::Pending => {
                if this.cancelled_fut.as_mut().poll(cx).is_ready() {
                    this.cancelled_flag.store(true, Ordering::Relaxed);
                    return Poll::Ready(Err(io::Error::new(
                        ErrorKind::Interrupted,
                        "import cancelled",
                    )));
                }
                Poll::Pending
            }
        }
    }
}

/// Derives a clean book title from a file name (or display name), stripping `.pdf`/`.epub`.
pub fn derive_book_title(file_name: &str) -> Result<String, ErrorCode> {
    let base = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .trim();

    let stripped = strip_known_extension(base).trim();
    if stripped.is_empty() {
        return Err(ErrorCode::BookMissingTitle);
    }
    Ok(stripped.to_owned())
}

fn strip_known_extension(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".pdf") {
        &name[..name.len() - 4]
    } else if lower.ends_with(".epub") {
        &name[..name.len() - 5]
    } else {
        name
    }
}

/// Returns `true` when `file_name` looks like an opaque Android SAF document identifier
/// (e.g. `"100001"` from `msf:100001`, `"document"`, or `"book"`) without a `.pdf`/`.epub` extension.
pub fn is_opaque_book_file_name(file_name: &str) -> bool {
    let base = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .trim();
    if base.is_empty() {
        return true;
    }
    let lower = base.to_ascii_lowercase();
    if lower.ends_with(".pdf") || lower.ends_with(".epub") {
        return false;
    }
    if matches!(lower.as_str(), "book" | "document" | "file" | "download") {
        return true;
    }
    let tail = base.rsplit(':').next().unwrap_or(base).trim();
    !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit())
}

/// Sanitizes an embedded document title (e.g. EPUB `<dc:title>`) without applying
/// filesystem path splitting or extension stripping.
pub(crate) fn sanitize_embedded_book_title(raw: &str) -> Option<String> {
    let mut normalized = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    if normalized.ends_with(' ') {
        normalized.pop();
    }
    use shiro_core::domain::library::book::value_objects::BookTitle;
    BookTitle::parse(normalized).ok().map(BookTitle::into_inner)
}

/// Resolves the final book title for a staged import:
/// - Normal file names keep their filename-derived title.
/// - Opaque Android SAF identifiers (such as `"100001"`) attempt to read embedded book metadata
///   (e.g. EPUB `<dc:title>`) and otherwise fall back to `book-<short_hash>`.
pub(crate) async fn resolve_staged_book_title(
    file_name: &str,
    staged: &mut StagedBook,
) -> Result<String, ErrorCode> {
    let initial = derive_book_title(file_name)?;
    if !is_opaque_book_file_name(file_name) {
        return Ok(initial);
    }

    let std_clone = staged
        .file
        .try_clone()
        .await
        .map_err(|_| ErrorCode::CommonInternalServerError)?
        .into_std()
        .await;
    let embedded = tokio::task::spawn_blocking(move || {
        let mut std_file = std_clone;
        extract_book_file_metadata_title(&mut std_file)
    })
    .await
    .ok()
    .flatten();

    staged
        .file
        .seek(SeekFrom::Start(0))
        .await
        .map_err(|_| ErrorCode::CommonInternalServerError)?;

    if let Some(meta_title) = embedded
        && let Some(valid) = sanitize_embedded_book_title(&meta_title)
    {
        return Ok(valid);
    }

    let short_hash = &staged.file_hash[..staged.file_hash.len().min(8)];
    Ok(format!("book-{short_hash}"))
}

pub(crate) struct StagedBook {
    pub file: File,
    pub file_hash: String,
    pub file_size: u64,
}

pub(crate) async fn stage_book<R>(
    temp_dir: &Path,
    mut reader: R,
    size_limit: Option<(u64, ErrorCode)>,
    cancel: &CancellationToken,
    mut on_progress: Option<ImportProgressCallback<'_>>,
) -> Result<StagedBook, ErrorCode>
where
    R: AsyncRead + Unpin + Send,
{
    std::fs::create_dir_all(temp_dir).map_err(|_| ErrorCode::CommonInternalServerError)?;
    let mut file = File::from_std(
        tempfile::tempfile_in(temp_dir).map_err(|_| ErrorCode::CommonInternalServerError)?,
    );

    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut size: u64 = 0;

    loop {
        let n = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ErrorCode::ImportCancelled),
            result = reader.read(&mut buf) => result.map_err(|_| ErrorCode::ImportReadFailed)?,
        };
        if n == 0 {
            break;
        }

        size = size.saturating_add(n as u64);
        if let Some((max_bytes, limit_error)) = size_limit
            && size > max_bytes
        {
            return Err(limit_error);
        }

        let chunk = &buf[..n];
        hasher.update(chunk);
        file.write_all(chunk)
            .await
            .map_err(|_| ErrorCode::CommonInternalServerError)?;

        if let Some(cb) = on_progress.as_deref_mut() {
            cb(size);
        }
    }

    file.flush()
        .await
        .map_err(|_| ErrorCode::CommonInternalServerError)?;
    let std_clone = file
        .try_clone()
        .await
        .map_err(|_| ErrorCode::CommonInternalServerError)?
        .into_std()
        .await;
    let detect_res = tokio::task::spawn_blocking(move || {
        let mut std_file = std_clone;
        detect_book_type(&mut std_file)
    })
    .await
    .map_err(|_| ErrorCode::CommonInternalServerError)?;
    detect_res.map_err(|_| ErrorCode::BookFileUnsupported)?;

    file.seek(SeekFrom::Start(0))
        .await
        .map_err(|_| ErrorCode::CommonInternalServerError)?;

    Ok(StagedBook {
        file,
        file_hash: hasher.finalize().to_hex().to_string(),
        file_size: size,
    })
}

pub async fn import_reader_into_local<R>(
    library: &LocalLibrary,
    file_name: &str,
    reader: R,
    cancel: Option<&CancellationToken>,
    on_progress: Option<ImportProgressCallback<'_>>,
) -> Result<shiro_core::application::library::book::dto::GetBookOutput, ErrorCode>
where
    R: AsyncRead + Unpin + Send,
{
    let uncancelled = CancellationToken::new();
    let cancel = cancel.unwrap_or(&uncancelled);
    let _ = derive_book_title(file_name)?;
    let temp_dir = library.root_dir().join("books").join(".temp");
    let mut staged = stage_book(&temp_dir, reader, None, cancel, on_progress).await?;
    let title = resolve_staged_book_title(file_name, &mut staged).await?;
    let StagedBook {
        file,
        file_hash,
        file_size,
    } = staged;
    if cancel.is_cancelled() {
        return Err(ErrorCode::ImportCancelled);
    }
    if library
        .book_file_service()
        .parse_existing_hash(&file_hash)
        .is_err()
    {
        match library
            .book_file_service()
            .upload_book_file(file_hash.clone(), file_size, file)
            .await
        {
            Ok(())
            // Expected dedup race: another concurrent upload already stored the exact hash.
            | Err(LibraryApplicationError::BookFile(BookFileApplicationError::AlreadyExists)) => {}
            Err(err) => return Err(ErrorCode::from(&err)),
        }
    }

    if cancel.is_cancelled() {
        return Err(ErrorCode::ImportCancelled);
    }

    let created = library
        .book_command_service()
        .create_book(CreateBookCommand { title, file_hash })
        .await
        .map_err(|err| ErrorCode::from(&err))?;

    Ok(created.into())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use shiro_http_contract::DEFAULT_MAX_UPLOAD_BYTES;

    use super::*;

    #[tokio::test]
    async fn staging_enforces_optional_net_limit_and_allows_unbounded_reads() {
        assert_eq!(DEFAULT_MAX_UPLOAD_BYTES, 512 * 1024 * 1024);
        const TEST_LIMIT: u64 = 128 * 1024;
        assert!(TEST_LIMIT > STREAM_CHUNK_BYTES as u64);

        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let pdf = include_bytes!("../../../scripts/packaging/fixtures/smoke_pattern.pdf");
        let stream =
            |size| Cursor::new(pdf).chain(tokio::io::repeat(b' ').take(size - pdf.len() as u64));

        let at_limit = stage_book(
            dir.path(),
            stream(TEST_LIMIT),
            Some((TEST_LIMIT, ErrorCode::ImportFileTooLarge)),
            &cancel,
            None,
        )
        .await
        .unwrap();
        assert_eq!(at_limit.file_size, TEST_LIMIT);
        drop(at_limit);

        let over_limit = stage_book(
            dir.path(),
            stream(TEST_LIMIT + 1),
            Some((TEST_LIMIT, ErrorCode::ImportFileTooLarge)),
            &cancel,
            None,
        )
        .await
        .err();
        assert_eq!(over_limit, Some(ErrorCode::ImportFileTooLarge));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        let unbounded = stage_book(
            dir.path(),
            stream(TEST_LIMIT + 1),
            None,
            &cancel,
            None,
        )
        .await
        .unwrap();
        assert_eq!(unbounded.file_size, TEST_LIMIT + 1);
        drop(unbounded);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        let lib_dir = tempfile::tempdir().unwrap();
        let library = LocalLibrary::open(lib_dir.path(), None).await.unwrap();
        let created = import_reader_into_local(
            &library,
            "MultiChunkLocalBook.pdf",
            stream(192 * 1024),
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(created.title, "MultiChunkLocalBook");
        assert_eq!(created.book_type, "PDF");
    }

    #[tokio::test]
    async fn resolves_embedded_epub_title_or_hash_fallback_for_opaque_android_saf_names() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();

        let epub = include_bytes!("../../../scripts/packaging/fixtures/smoke_cover.epub");
        let mut staged_epub = stage_book(
            dir.path(),
            Cursor::new(epub),
            None,
            &cancel,
            None,
        )
        .await
        .unwrap();
        let epub_title = resolve_staged_book_title("100001", &mut staged_epub)
            .await
            .unwrap();
        assert_ne!(epub_title, "100001");
        assert!(!epub_title.is_empty());

        let pdf = include_bytes!("../../../scripts/packaging/fixtures/smoke_pattern.pdf");
        let mut staged_pdf = stage_book(
            dir.path(),
            Cursor::new(pdf),
            None,
            &cancel,
            None,
        )
        .await
        .unwrap();
        let pdf_title = resolve_staged_book_title("100001", &mut staged_pdf)
            .await
            .unwrap();
        assert_eq!(pdf_title, format!("book-{}", &staged_pdf.file_hash[..8]));

        // Explicit real file names keep their filename-derived title unchanged.
        let named_title = resolve_staged_book_title("100001.pdf", &mut staged_pdf)
            .await
            .unwrap();
        assert_eq!(named_title, "100001");
    }

    #[tokio::test]
    async fn local_import_preserves_stored_book_files_when_create_book_fails() {
        let dir = tempfile::tempdir().unwrap();
        let library = LocalLibrary::open(dir.path(), None).await.unwrap();

        let epub = include_bytes!("../../../scripts/packaging/fixtures/smoke_cover.epub");
        let pdf = include_bytes!("../../../scripts/packaging/fixtures/smoke_pattern.pdf");
        let epub_hash = blake3::hash(epub).to_hex().to_string();
        let pdf_hash = blake3::hash(pdf).to_hex().to_string();

        // First import succeeds and stores epub file + cover.
        let created = import_reader_into_local(
            &library,
            "SharedTitle.epub",
            Cursor::new(epub.as_slice()),
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(created.title, "SharedTitle");
        assert!(library.book_file_service().parse_existing_hash(&epub_hash).is_ok());

        let books_dir = library.root_dir().join("books");
        let covers_dir = books_dir.join("covers");
        let epub_book_path = books_dir.join(format!("{epub_hash}.book"));
        assert!(epub_book_path.exists());
        let cover_files_with_hash = |hash: &str| -> usize {
            std::fs::read_dir(&covers_dir)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry
                        .path()
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        == Some(hash)
                })
                .count()
        };
        assert_eq!(cover_files_with_hash(&epub_hash), 1);

        // Once validated and persisted, the stored PDF file and cover are preserved even if create_book fails.
        let conflict_new = import_reader_into_local(
            &library,
            "SharedTitle.pdf",
            Cursor::new(pdf.as_slice()),
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(conflict_new, ErrorCode::BookTitleConflict);
        assert!(library.book_file_service().parse_existing_hash(&pdf_hash).is_ok());
        assert!(books_dir.join(format!("{pdf_hash}.book")).exists());
        assert_eq!(cover_files_with_hash(&pdf_hash), 1);

        // Importing an already-stored file with a conflicting title also preserves the existing file.
        let conflict_existing = import_reader_into_local(
            &library,
            "SharedTitle.epub",
            Cursor::new(epub.as_slice()),
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(conflict_existing, ErrorCode::BookTitleConflict);
        assert!(library.book_file_service().parse_existing_hash(&epub_hash).is_ok());
        assert!(epub_book_path.exists());
        assert_eq!(cover_files_with_hash(&epub_hash), 1);
    }

    #[tokio::test]
    async fn stage_book_accepts_reordered_epub_and_preserves_slash_in_embedded_title() {
        fn build_reordered_epub_with_slash_title() -> Vec<u8> {
            fn crc32(data: &[u8]) -> u32 {
                let mut crc = 0xFFFF_FFFFu32;
                for &byte in data {
                    crc ^= u32::from(byte);
                    for _ in 0..8 {
                        let mask = (crc & 1).wrapping_neg();
                        crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                    }
                }
                !crc
            }

            let container = br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
            let opf = br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">urn:uuid:77777777-7777-7777-7777-777777777777</dc:identifier>
    <dc:title>Social Psychology, 10/e</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1" linear="yes"/></spine>
</package>"#;
            let ch1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Large leading chapter payload exceeding sixty-four bytes so mimetype appears well past the initial header slice.</p></body></html>"#;

            let entries: [(&str, &[u8]); 4] = [
                ("OEBPS/ch1.xhtml", ch1),
                ("META-INF/container.xml", container),
                ("OEBPS/package.opf", opf),
                ("mimetype", b"application/epub+zip"),
            ];

            let mut out = Vec::new();
            let mut cd = Vec::new();
            for &(name, data) in &entries {
                let offset = out.len() as u32;
                let crc = crc32(data);
                let size = data.len() as u32;
                let name_len = name.len() as u16;
                out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
                out.extend_from_slice(&20u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&crc.to_le_bytes());
                out.extend_from_slice(&size.to_le_bytes());
                out.extend_from_slice(&size.to_le_bytes());
                out.extend_from_slice(&name_len.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(name.as_bytes());
                out.extend_from_slice(data);

                cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
                cd.extend_from_slice(&20u16.to_le_bytes());
                cd.extend_from_slice(&20u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&crc.to_le_bytes());
                cd.extend_from_slice(&size.to_le_bytes());
                cd.extend_from_slice(&size.to_le_bytes());
                cd.extend_from_slice(&name_len.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u32.to_le_bytes());
                cd.extend_from_slice(&offset.to_le_bytes());
                cd.extend_from_slice(name.as_bytes());
            }
            let cd_offset = out.len() as u32;
            let cd_size = cd.len() as u32;
            let count = entries.len() as u16;
            out.extend_from_slice(&cd);
            out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }

        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let epub = build_reordered_epub_with_slash_title();

        let mut staged = stage_book(dir.path(), Cursor::new(&epub), None, &cancel, None)
            .await
            .expect("reordered EPUB with mimetype beyond 64B must stage");

        let resolved_title = resolve_staged_book_title("100001", &mut staged)
            .await
            .expect("resolve title");
        assert_eq!(resolved_title, "Social Psychology, 10/e");
    }
}
