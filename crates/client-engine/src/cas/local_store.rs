//! Cross-workspace immutable local CAS container store and lock-free witness registry
//! (`§1.4.5`, `Rule G-3(4)`, `Rule G-4(1)-(3)`).

use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicU64, Ordering}},
};

use dashmap::DashMap;
use rbook::ebook::metadata::TitleKind;
use book_container::{
    CasDir, CasLayout, CasRegistryInsert, CommittedCasToken, ContainerIoError,
    ContainerPayloadReader, StagedCasFile, Unfsynced, VerifiedContainerHeader,
    compute_header_bound_hash,
};
use domain::{
    BookAuthor, BookDescription, BookIdentifier, BookLanguage, BookMetadataSnapshot,
    BookPublishedDate, BookPublisher, BookSubtitle, BookTitle, BookType, ContentHash, DomainError,
    FileSize, MAX_BOOK_AUTHORS, PageCount,
};
use sync_kernel::CasLookup;

use crate::ClientEngineError;

static COVER_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// `§1.4.5`: Lock-free in-memory CAS witness registry (`DashMap`).
#[derive(Debug, Default)]
pub struct LocalCasRegistry {
    entries: DashMap<ContentHash, (BookType, FileSize)>,
}

impl LocalCasRegistry {
    pub fn new() -> Self {
        Self { entries: DashMap::new() }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Registers an already-on-disk container verified via O(1) 42B header check during lazy open or scan.
    pub fn register_verified_on_disk(&self, header: &VerifiedContainerHeader) {
        self.entries.insert(header.content_hash(), (header.book_type(), header.payload_size()));
    }
}

impl CasLookup for LocalCasRegistry {
    fn lookup(&self, hash: ContentHash) -> Option<(BookType, FileSize)> {
        self.entries.get(&hash).map(|entry| *entry.value())
    }
}

impl CasRegistryInsert for LocalCasRegistry {
    fn register_committed(&self, token: &CommittedCasToken) {
        self.entries.insert(token.content_hash(), (token.book_type(), token.payload_size()));
    }
}

/// Extracted EPUB import metadata and optional cover image payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedEpubImportInfo {
    pub title: Option<BookTitle>,
    pub page_count: PageCount,
    pub metadata: BookMetadataSnapshot,
    pub cover_bytes: Option<(Vec<u8>, &'static str)>,
}

/// Cross-workspace shared immutable `.book` container pool (`CasLayout::Flat`, NEVER deletes containers).
#[derive(Debug)]
pub struct LocalCasStore {
    cas_dir: CasDir,
    registry: Arc<LocalCasRegistry>,
    committed_tokens: DashMap<ContentHash, CommittedCasToken>,
}

impl LocalCasStore {
    pub fn open_or_create(root_dir: impl AsRef<Path>) -> Result<Self, ClientEngineError> {
        let cas_dir = CasDir::open_or_create(root_dir, CasLayout::Flat)?;
        Ok(Self {
            cas_dir,
            registry: Arc::new(LocalCasRegistry::new()),
            committed_tokens: DashMap::new(),
        })
    }

    pub fn registry(&self) -> &LocalCasRegistry {
        &self.registry
    }

    pub fn registry_arc(&self) -> Arc<LocalCasRegistry> {
        Arc::clone(&self.registry)
    }

    pub fn books_dir(&self) -> &Path {
        self.cas_dir.books_dir()
    }

    pub fn staging_dir(&self) -> &Path {
        self.cas_dir.staging_dir()
    }

    pub fn covers_dir(&self) -> &Path {
        self.cas_dir.covers_dir()
    }

    pub fn container_path(&self, hash: ContentHash) -> PathBuf {
        self.cas_dir.container_path(hash)
    }

    pub fn cover_cache_path(&self, hash: ContentHash) -> PathBuf {
        self.cas_dir.covers_dir().join(hash.to_hex())
    }

    /// Creates an anonymous temporary file inside `<root>/staging`.
    pub fn create_staging_tempfile(&self) -> Result<File, ClientEngineError> {
        self.cas_dir
            .create_staging_tempfile()
            .map_err(ClientEngineError::from)
    }

    /// `Rule G-4(1)`: Stages raw book payload, computes header-bound hash, executes 4-step fsync, registers token.
    pub fn import_payload_fsync(
        &self,
        book_type: BookType,
        payload_size: FileSize,
        payload: &mut impl Read,
    ) -> Result<CommittedCasToken, ClientEngineError> {
        let staged = StagedCasFile::<Unfsynced>::stage_from_payload(
            &self.cas_dir,
            book_type,
            payload_size,
            payload,
        )?;
        let token = staged.fsync_data()?.promote_noreplace_and_sync_dir(&self.cas_dir)?;
        self.registry.register_committed(&token);
        self.committed_tokens.insert(token.content_hash(), token);
        Ok(token)
    }

    /// `Rule G-4(1)`: Verifies incoming 42B container stream, executes 4-step fsync, registers token.
    pub fn ingest_container_stream_fsync(
        &self,
        expected_hash: ContentHash,
        stream: &mut impl Read,
    ) -> Result<CommittedCasToken, ClientEngineError> {
        let staged = StagedCasFile::<Unfsynced>::stage_from_container_stream(
            &self.cas_dir,
            expected_hash,
            stream,
        )?;
        let token = staged.fsync_data()?.promote_noreplace_and_sync_dir(&self.cas_dir)?;
        self.registry.register_committed(&token);
        self.committed_tokens.insert(token.content_hash(), token);
        Ok(token)
    }

    pub(crate) fn cached_committed_token(&self, hash: ContentHash) -> Option<CommittedCasToken> {
        self.committed_tokens.get(&hash).map(|entry| *entry.value())
    }

    /// In-place verification of an already-present `.book` container without copying bytes to a staging file:
    /// `fsync`s the formal container, verifies the 42B header + total length + full header-bound `BLAKE3`
    /// digest, and populates [`LocalCasRegistry`]. Returns `Ok(None)` when the file does not exist.
    pub(crate) fn verify_existing_container_in_place(
        &self,
        expected_hash: ContentHash,
        expected_type: BookType,
        expected_size: FileSize,
    ) -> Result<Option<VerifiedContainerHeader>, ClientEngineError> {
        let path = self.cas_dir.container_path(expected_hash);
        let file = match open_for_fsync(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_err("open_existing_cas")(source)),
        };
        file.sync_all().map_err(io_err("fsync_existing_cas"))?;
        let (header, mut reader) = ContainerPayloadReader::from_file(file)?;
        if header.content_hash() != expected_hash {
            return Err(ClientEngineError::Container(ContainerIoError::HashMismatch));
        }
        if header.book_type() != expected_type || header.payload_size() != expected_size {
            return Err(ClientEngineError::Transport {
                detail: "local CAS header metadata mismatch".to_owned(),
            });
        }
        let computed = compute_header_bound_hash(header.book_type(), header.payload_size(), &mut reader)?;
        if computed != expected_hash {
            return Err(ClientEngineError::Container(ContainerIoError::HashMismatch));
        }
        self.registry.register_verified_on_disk(&header);
        Ok(Some(header))
    }

    /// `§1.4.4` + `Rule G-3(4)`: Lazy open with O(1) 42B header check, lazy registry populate, and `[42..42+size)` reader.
    pub fn open_payload_reader_lazy(
        &self,
        hash: ContentHash,
    ) -> Result<(VerifiedContainerHeader, ContainerPayloadReader<File>), ClientEngineError> {
        let (header, reader) = ContainerPayloadReader::open(&self.cas_dir.container_path(hash))?;
        if header.content_hash() != hash {
            return Err(ClientEngineError::Container(ContainerIoError::HashMismatch));
        }
        self.registry.register_verified_on_disk(&header);
        Ok((header, reader))
    }

    /// Extracts EPUB metadata/cover strictly via bounded `[42..42+size)` `ContainerPayloadReader` + `rbook::Epub`.
    pub fn extract_epub_import_info(
        &self,
        hash: ContentHash,
    ) -> Result<ExtractedEpubImportInfo, ClientEngineError> {
        let (header, reader) = self.open_payload_reader_lazy(hash)?;
        if header.book_type() != BookType::Epub {
            return Err(ClientEngineError::CasCorruptBook);
        }
        let epub = rbook::Epub::options()
            .strict(false)
            .read(reader)
            .map_err(|_| ClientEngineError::CasCorruptBook)?;

        let meta = epub.metadata();
        let title = meta.title().and_then(|e| parse_single_line("title", e.value(), BookTitle::parse));
        let subtitle = meta.titles().filter(|e| e.kind() == TitleKind::Subtitle)
            .find_map(|e| parse_single_line("subtitle", e.value(), BookSubtitle::parse));
        let authors = meta.creators()
            .filter_map(|c| parse_single_line("authors", c.value(), BookAuthor::parse))
            .take(MAX_BOOK_AUTHORS)
            .collect();
        let publisher = meta.publishers().find_map(|e| parse_single_line("publisher", e.value(), BookPublisher::parse));
        let published_date = extract_published_date(&meta);
        let language = meta.languages().find_map(|e| parse_single_line("language", e.value(), BookLanguage::parse));
        let description = meta.descriptions().find_map(|e| {
            let trimmed = e.value().trim();
            (!trimmed.is_empty()).then(|| optional_metadata_field("description", BookDescription::parse(trimmed.to_owned()))).flatten()
        });
        let identifier = meta.identifier().and_then(|e| parse_single_line("identifier", e.value(), BookIdentifier::parse))
            .or_else(|| meta.identifiers().find_map(|e| parse_single_line("identifier", e.value(), BookIdentifier::parse)));

        let raw_pages = match u32::try_from(epub.spine().len()) {
            Ok(count) if count >= 1 => count,
            Ok(_) => 1,
            Err(_) => u32::MAX,
        };
        let cover_bytes = extract_cover_image(&epub)?;

        Ok(ExtractedEpubImportInfo {
            title,
            page_count: PageCount::new(raw_pages),
            metadata: BookMetadataSnapshot {
                subtitle,
                authors,
                publisher,
                published_date,
                language,
                description,
                identifier,
            },
            cover_bytes,
        })
    }

    pub fn write_cover_cache_atomic(
        &self,
        hash: ContentHash,
        bytes: &[u8],
    ) -> Result<PathBuf, ClientEngineError> {
        let cover_cache_dir = self.cas_dir.covers_dir();
        let target = self.cover_cache_path(hash);
        let (temp_path, mut temp_file) = create_unique_cover_temp(cover_cache_dir, hash)?;
        let mut guard = TempCoverGuard { path: &temp_path, active: true };
        temp_file.write_all(bytes).map_err(io_err("write_cover_cache_temp"))?;
        temp_file.sync_all().map_err(io_err("fsync_cover_cache_temp"))?;
        drop(temp_file);
        fs::rename(&temp_path, &target).map_err(io_err("rename_cover_cache"))?;
        guard.active = false;
        sync_cover_dir(cover_cache_dir)?;
        Ok(target)
    }
}

struct TempCoverGuard<'a> {
    path: &'a Path,
    active: bool,
}

impl Drop for TempCoverGuard<'_> {
    fn drop(&mut self) {
        if self.active && let Err(err) = fs::remove_file(self.path) {
            tracing::warn!(path = %self.path.display(), error = %err, "failed to remove temp cover");
        }
    }
}

fn io_err(stage: &'static str) -> impl FnOnce(std::io::Error) -> ClientEngineError {
    move |source| ClientEngineError::Io { stage, source }
}

#[cfg(windows)]
fn open_for_fsync(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).open(path)
}

#[cfg(not(windows))]
fn open_for_fsync(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

fn create_unique_cover_temp(
    cover_cache_dir: &Path,
    hash: ContentHash,
) -> Result<(PathBuf, File), ClientEngineError> {
    let hex = hash.to_hex();
    let pid = std::process::id();
    for _ in 0..16 {
        let seq = COVER_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_path = cover_cache_dir.join(format!(".{hex}.{pid}.{seq}.tmp"));
        match OpenOptions::new().write(true).create_new(true).open(&temp_path) {
            Ok(file) => return Ok((temp_path, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(io_err("create_cover_cache_temp")(source)),
        }
    }
    Err(io_err("create_cover_cache_temp")(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "exhausted unique temporary cover cache filename attempts",
    )))
}

#[cfg(unix)]
fn sync_cover_dir(dir: &Path) -> Result<(), ClientEngineError> {
    File::open(dir).and_then(|f| f.sync_all()).map_err(io_err("sync_cover_cache_dir"))
}

#[cfg(not(unix))]
fn sync_cover_dir(_dir: &Path) -> Result<(), ClientEngineError> {
    Ok(())
}

fn optional_metadata_field<T>(field: &'static str, parsed: Result<T, DomainError>) -> Option<T> {
    match parsed {
        Ok(value) => Some(value),
        Err(err) => {
            tracing::debug!(field, error = %err, "skipping invalid optional EPUB metadata field");
            None
        }
    }
}

fn parse_single_line<T>(
    field: &'static str,
    raw: &str,
    parser: fn(String) -> Result<T, DomainError>,
) -> Option<T> {
    let mut normalized = String::new();
    for part in raw.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(part);
    }
    if normalized.is_empty() {
        return None;
    }
    optional_metadata_field(field, parser(normalized))
}

fn extract_published_date(meta: &rbook::epub::metadata::EpubMetadata<'_>) -> Option<BookPublishedDate> {
    meta.published_entry()
        .and_then(|e| optional_metadata_field("published_date", BookPublishedDate::parse(e.value().trim())))
        .or_else(|| {
            meta.published().and_then(|dt| {
                optional_metadata_field("published_date", BookPublishedDate::parse(&dt.date().to_string()))
            })
        })
}

fn extract_cover_image(
    epub: &rbook::Epub,
) -> Result<Option<(Vec<u8>, &'static str)>, ClientEngineError> {
    let Some(entry) = epub.manifest().cover_image() else {
        return Ok(None);
    };
    let bytes = match entry.read_bytes() {
        Ok(bytes) => bytes,
        Err(err) => {
            tracing::debug!(error = %err, "ignoring unreadable optional EPUB cover entry");
            return Ok(None);
        }
    };
    if bytes.is_empty() {
        return Ok(None);
    }
    let mime = canonical_cover_mime(entry.media_type()).or_else(|| sniff_image_mime(&bytes));
    Ok(mime.map(|static_mime| (bytes, static_mime)))
}

fn canonical_cover_mime(raw: &str) -> Option<&'static str> {
    match raw.split(';').next()?.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/png" => Some("image/png"),
        "image/webp" => Some("image/webp"),
        "image/gif" => Some("image/gif"),
        "image/avif" => Some("image/avif"),
        "image/svg+xml" => Some("image/svg+xml"),
        "image/bmp" => Some("image/bmp"),
        _ => None,
    }
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}
