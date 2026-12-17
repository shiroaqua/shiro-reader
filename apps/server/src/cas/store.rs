//! Global cross-user immutable sharded CAS store (`ServerCasStore`) and in-memory
//! `DashMap`-backed witness index (`CasRegistry`) for `shiro-server`.
//!
//! Aligns with `§1.2.3`, `§1.5.3`, `Rule G-4(1)-(3)`, `Rule D-8(4)`, and `Appendix B.1`.

use std::{
    fs::{self, DirEntry, File, OpenOptions},
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicU64, Ordering}},
};

use dashmap::DashMap;
use book_container::{
    BOOK_CONTAINER_HEADER_LEN, CasDir, CasLayout, CasRegistryInsert, CommittedCasToken,
    ContainerIoError, ContainerPayloadReader, StagedCasFile, Unfsynced, VerifiedContainerHeader,
    parse_container_header,
};
use domain::{BookType, ContentHash, FileSize};
use protocol::CasHeadMetadata;
use sync_kernel::CasLookup;

use crate::ServerError;

const COVER_FORMATS: [(&str, &str); 4] = [
    ("image/webp", "webp"),
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
];

static COVER_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Global in-memory server CAS witness index backed by a lock-free sharded [`DashMap`]
/// (`§1.5.3`).
///
/// Implements [`CasLookup`] for zero-disk-I/O static generic gating inside `UserLibraryActor`
/// (`AddBook` adjudication) and [`CasRegistryInsert`] restricted exclusively to unforgeable
/// [`CommittedCasToken`] witnesses produced by the 4-step `fsync` barrier.
#[derive(Debug, Default)]
pub struct CasRegistry {
    entries: DashMap<ContentHash, (BookType, FileSize)>,
}

impl CasRegistry {
    /// Creates an empty in-memory server CAS witness index.
    #[must_use]
    pub fn new() -> Self {
        Self { entries: DashMap::new() }
    }

    pub(crate) fn register_committed_was_existing(&self, token: &CommittedCasToken) -> bool {
        self.entries
            .insert(token.content_hash(), (token.book_type(), token.payload_size()))
            .is_some()
    }

    /// Returns the number of committed `.book` containers currently indexed in memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no committed `.book` containers are currently indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Registers a verified formal `.book` container discovered during startup formal-pool scan.
    ///
    /// Must only be invoked by [`ServerCasStore::open_and_scan_formal_pool`] after verifying the
    /// 42-byte header (`Version == 0x01`, valid [`BookType`], and `42 + payload_size == stat.len()`).
    pub(crate) fn register_scanned_formal_container(&self, header: &VerifiedContainerHeader) {
        self.entries.insert(header.content_hash(), (header.book_type(), header.payload_size()));
    }
}

impl CasLookup for CasRegistry {
    fn lookup(&self, hash: ContentHash) -> Option<(BookType, FileSize)> {
        self.entries.get(&hash).map(|entry| *entry.value())
    }
}

impl CasRegistryInsert for CasRegistry {
    fn register_committed(&self, token: &CommittedCasToken) {
        self.entries.insert(token.content_hash(), (token.book_type(), token.payload_size()));
    }
}

/// Global cross-user immutable sharded CAS store (`CasLayout::Sharded`, `Appendix B.1`).
///
/// Physical layout under the caller-supplied root directory:
/// - Formal pool: `<root>/books/<xx>/<blake3>.book` (managed by [`CasDir`])
/// - Staging directory: `<root>/staging/` (strictly ignored during startup scans)
/// - Derived covers directory: `<root>/covers/` (static cover cache served via `GET /cas/covers/{hash}`)
///
/// Per `Rule G-4(3)`, committed `.book` containers are immutable and permanent: this store
/// intentionally exposes zero deletion operations for formal CAS container files.
#[derive(Debug)]
pub struct ServerCasStore {
    cas_dir: CasDir,
    registry: Arc<CasRegistry>,
}

impl ServerCasStore {
    /// Opens the fixed `<root>/{books,staging,covers}` hierarchy and scans ONLY the formal
    /// `<root>/books/<xx>/<hash>.book` pool (strictly ignoring `staging/` and `covers/`),
    /// validating each 42-byte container header (`Version == 0x01`, valid [`BookType`], and
    /// `42 + payload_size == stat.len()`) to populate the resident [`CasRegistry`].
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if the CAS directories cannot be initialized or scanned, or if
    /// container metadata inspection fails.
    pub fn open_and_scan_formal_pool(root_dir: impl AsRef<Path>) -> Result<Self, ServerError> {
        let cas_dir = CasDir::open_or_create(root_dir, CasLayout::Sharded)?;

        let registry = Arc::new(CasRegistry::new());
        for entry_res in fs::read_dir(cas_dir.books_dir()).map_err(io_err("scan_cas_books"))? {
            let entry = match entry_res {
                Ok(entry) => entry,
                Err(err) => {
                    tracing::warn!(error = %err, "skipping unreadable CAS books entry");
                    continue;
                }
            };
            let shard_path = entry.path();
            let is_dir = match entry.file_type() {
                Ok(ft) => ft.is_dir(),
                Err(err) => {
                    tracing::warn!(path = %shard_path.display(), error = %err, "skipping CAS books entry");
                    continue;
                }
            };
            let name_os = entry.file_name();
            match name_os.to_str() {
                Some(shard) if is_dir && is_valid_shard_dir_name(shard) => {
                    scan_shard_dir(&shard_path, shard, &registry);
                }
                _ => tracing::warn!(path = %shard_path.display(), "skipping non-shard CAS books entry"),
            }
        }

        Ok(Self { cas_dir, registry })
    }

    /// Returns a shared reference to the resident in-memory [`CasRegistry`].
    #[must_use]
    pub fn registry(&self) -> &CasRegistry {
        &self.registry
    }

    /// Clones an [`Arc`] handle to the resident in-memory [`CasRegistry`] for actors and handlers.
    #[must_use]
    pub fn registry_arc(&self) -> Arc<CasRegistry> {
        Arc::clone(&self.registry)
    }

    /// Returns the `<root>/books` formal container directory path.
    #[must_use]
    pub fn books_dir(&self) -> &Path {
        self.cas_dir.books_dir()
    }

    /// Returns the isolated `<root>/staging` directory path.
    #[must_use]
    pub fn staging_dir(&self) -> &Path {
        self.cas_dir.staging_dir()
    }

    /// Returns the `<root>/covers` derived cover directory path.
    #[must_use]
    pub fn covers_dir(&self) -> &Path {
        self.cas_dir.covers_dir()
    }

    /// Computes the deterministic sharded path `<root>/books/<xx>/<hash>.book` for `hash`.
    #[must_use]
    pub fn container_path(&self, hash: ContentHash) -> PathBuf {
        self.cas_dir.container_path(hash)
    }

    /// `Rule D-8(4)`: Builds zero-disk-I/O RFC 9110 `HEAD` metadata directly from [`CasRegistry`]
    /// with `content_length = payload_size.checked_add(42)` (no overflow, no unwrap).
    #[must_use]
    pub fn head_metadata(&self, hash: ContentHash) -> Option<CasHeadMetadata> {
        let (book_type, payload_size) = self.registry.lookup(hash)?;
        let content_length = payload_size.as_u64().checked_add(BOOK_CONTAINER_HEADER_LEN as u64)?;
        Some(CasHeadMetadata { content_length, book_type, payload_size })
    }

    /// Stages a raw payload stream into `<root>/staging` as an unfsynced `.book` candidate.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if staging fails or the payload length mismatches `payload_size`.
    pub fn stage_from_payload(
        &self,
        book_type: BookType,
        payload_size: FileSize,
        payload: &mut impl Read,
    ) -> Result<StagedCasFile<Unfsynced>, ServerError> {
        StagedCasFile::stage_from_payload(&self.cas_dir, book_type, payload_size, payload)
            .map_err(ServerError::from)
    }

    /// Stages and verifies an already-encapsulated `.book` container stream into
    /// `<root>/staging` against `expected_hash`.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if the container header, length, or hash verification fails.
    pub fn stage_from_container_stream(
        &self,
        expected_hash: ContentHash,
        stream: &mut impl Read,
    ) -> Result<StagedCasFile<Unfsynced>, ServerError> {
        StagedCasFile::stage_from_container_stream(&self.cas_dir, expected_hash, stream)
            .map_err(ServerError::from)
    }

    /// `Rule G-4(1)`: Executes the 4-step power-loss-safe `fsync` promotion barrier
    /// (`StagedCasFile<Unfsynced>::fsync_data` -> `promote_noreplace_and_sync_dir(&self.cas_dir)`,
    /// including `AlreadyExists` verification + target/dir `fsync`), registers the resulting
    /// [`CommittedCasToken`] in [`CasRegistry`], and returns the witness token.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if syncing the staged file, atomic non-overwriting promotion,
    /// `AlreadyExists` target verification, or parent directory `fsync` fails.
    pub fn promote_staged_fsync(
        &self,
        staged: StagedCasFile<Unfsynced>,
    ) -> Result<CommittedCasToken, ServerError> {
        let (token, _already_existed) = self.promote_staged_fsync_checked(staged)?;
        Ok(token)
    }

    pub(crate) fn promote_staged_fsync_checked(
        &self,
        staged: StagedCasFile<Unfsynced>,
    ) -> Result<(CommittedCasToken, bool), ServerError> {
        let fsynced = staged.fsync_data()?;
        let token = fsynced.promote_noreplace_and_sync_dir(&self.cas_dir)?;
        let already_existed = self.registry.register_committed_was_existing(&token);
        Ok((token, already_existed))
    }

    /// Opens a formal `.book` container read-only and validates its 42-byte header for HTTP
    /// `GET` / `Range` streaming.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if the container does not exist, cannot be opened read-only, or
    /// fails 42-byte header / length verification.
    pub fn open_container_readonly(
        &self,
        hash: ContentHash,
    ) -> Result<(VerifiedContainerHeader, File), ServerError> {
        let path = self.cas_dir.container_path(hash);
        let mut file = File::open(&path).map_err(|source| {
            if source.kind() == ErrorKind::NotFound {
                ServerError::NotFound { resource: "cas_container" }
            } else {
                io_err("open_cas_container")(source)
            }
        })?;
        let file_len = file.metadata().map_err(io_err("stat_cas_container"))?.len();
        let header_buf = read_header_bytes(&mut file, file_len)?;
        let header = parse_container_header(&header_buf, file_len)?;
        if header.content_hash() != hash {
            return Err(ServerError::Container(ContainerIoError::HashMismatch));
        }
        file.seek(SeekFrom::Start(0)).map_err(io_err("rewind_cas_container"))?;
        Ok((header, file))
    }

    /// Atomically persists a derived static cover artifact under `covers_dir` for `hash`.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if writing, syncing, or atomically renaming the derived cover fails.
    pub fn write_derived_cover_atomic(
        &self,
        hash: ContentHash,
        cover_bytes: &[u8],
        mime_type: &'static str,
    ) -> Result<PathBuf, ServerError> {
        let ext = extension_for_cover_mime(mime_type)?;
        let covers_dir = self.cas_dir.covers_dir();
        let hex = hash.to_hex();
        let target_path = covers_dir.join(format!("{hex}.{ext}"));
        let (temp_path, mut temp_file) = create_temp_cover_file(covers_dir, &hex)?;

        let write_res = temp_file
            .write_all(cover_bytes)
            .map_err(io_err("write_derived_cover"))
            .and_then(|()| temp_file.sync_all().map_err(io_err("fsync_derived_cover")));
        drop(temp_file);
        if let Err(err) = write_res {
            cleanup_temp_cover(&temp_path);
            return Err(err);
        }
        if let Err(source) = fs::rename(&temp_path, &target_path) {
            cleanup_temp_cover(&temp_path);
            return Err(io_err("rename_derived_cover")(source));
        }
        sync_covers_dir(covers_dir)?;
        Ok(target_path)
    }

    /// Reads a previously derived static cover and its MIME type from `covers_dir`, returning
    /// `Ok(None)` when no cover has been derived for `hash`.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if reading the cover file fails for reasons other than absence.
    pub fn read_derived_cover(
        &self,
        hash: ContentHash,
    ) -> Result<Option<(bytes::Bytes, &'static str)>, ServerError> {
        let hex = hash.to_hex();
        let covers_dir = self.cas_dir.covers_dir();
        for (mime_type, ext) in COVER_FORMATS {
            let path = covers_dir.join(format!("{hex}.{ext}"));
            match fs::read(&path) {
                Ok(buf) => return Ok(Some((bytes::Bytes::from(buf), mime_type))),
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(source) => return Err(io_err("read_derived_cover")(source)),
            }
        }
        Ok(None)
    }
}

fn io_err(stage: &'static str) -> impl FnOnce(std::io::Error) -> ServerError {
    move |source| ServerError::Io { stage, source }
}

fn is_valid_shard_dir_name(name: &str) -> bool {
    matches!(
        name.as_bytes(),
        [a, b] if matches!(a, b'0'..=b'9' | b'a'..=b'f') && matches!(b, b'0'..=b'9' | b'a'..=b'f')
    )
}

fn scan_shard_dir(shard_path: &Path, shard_name: &str, registry: &CasRegistry) {
    let entries = match fs::read_dir(shard_path) {
        Ok(entries) => entries,
        Err(err) => {
            tracing::warn!(path = %shard_path.display(), error = %err, "skipping unreadable CAS shard");
            return;
        }
    };
    for entry_res in entries {
        let entry = match entry_res {
            Ok(entry) => entry,
            Err(err) => {
                tracing::warn!(path = %shard_path.display(), error = %err, "skipping unreadable CAS entry");
                continue;
            }
        };
        match verify_formal_container_entry(&entry, shard_name) {
            Ok(header) => registry.register_scanned_formal_container(&header),
            Err(reason) => tracing::warn!(path = %entry.path().display(), %reason, "skipping formal CAS entry"),
        }
    }
}

fn verify_formal_container_entry(entry: &DirEntry, shard_name: &str) -> Result<VerifiedContainerHeader, String> {
    if !entry.file_type().map_err(|err| format!("unreadable file type: {err}"))?.is_file() {
        return Err("non-file entry in CAS shard".to_owned());
    }
    let name_os = entry.file_name();
    let hex_stem = name_os
        .to_str()
        .and_then(|name| name.strip_suffix(".book"))
        .ok_or_else(|| "non-.book filename in CAS shard".to_owned())?;
    let filename_hash = ContentHash::parse_hex(hex_stem).map_err(|err| format!("invalid hash filename: {err}"))?;
    if filename_hash.to_hex() != hex_stem || filename_hash.shard_prefix() != shard_name {
        return Err("non-canonical filename or wrong shard directory".to_owned());
    }
    let file = File::open(entry.path()).map_err(|err| format!("open failed: {err}"))?;
    let (header, reader) = ContainerPayloadReader::from_file(file)
        .map_err(|err| format!("invalid container header/size: {err}"))?;
    drop(reader);
    if header.content_hash() != filename_hash {
        return Err("header/filename content hash mismatch".to_owned());
    }
    Ok(header)
}

fn read_header_bytes(file: &mut File, file_len: u64) -> Result<[u8; BOOK_CONTAINER_HEADER_LEN], ServerError> {
    if file_len < BOOK_CONTAINER_HEADER_LEN as u64 {
        let actual = match usize::try_from(file_len) {
            Ok(len) => len,
            Err(_) => usize::MAX,
        };
        return Err(ServerError::Container(ContainerIoError::HeaderTruncated {
            expected: BOOK_CONTAINER_HEADER_LEN,
            actual,
        }));
    }
    let mut header_buf = [0u8; BOOK_CONTAINER_HEADER_LEN];
    file.read_exact(&mut header_buf).map_err(|source| {
        if source.kind() == ErrorKind::UnexpectedEof {
            ServerError::Container(ContainerIoError::HeaderTruncated {
                expected: BOOK_CONTAINER_HEADER_LEN,
                actual: 0,
            })
        } else {
            io_err("read_cas_container_header")(source)
        }
    })?;
    Ok(header_buf)
}

fn extension_for_cover_mime(mime_type: &str) -> Result<&'static str, ServerError> {
    match mime_type {
        "image/jpeg" | "image/jpg" => Ok("jpg"),
        "image/png" => Ok("png"),
        "image/webp" => Ok("webp"),
        "image/gif" => Ok("gif"),
        _ => Err(ServerError::BadRequest {
            detail: format!("unsupported derived cover MIME type: {mime_type}"),
        }),
    }
}

fn create_temp_cover_file(covers_dir: &Path, hex: &str) -> Result<(PathBuf, File), ServerError> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = COVER_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = covers_dir.join(format!(".{hex}.{pid}.{seq}.tmp"));
        match OpenOptions::new().write(true).create_new(true).open(&temp_path) {
            Ok(file) => return Ok((temp_path, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(source) => return Err(io_err("create_temp_derived_cover")(source)),
        }
    }
    Err(io_err("create_temp_derived_cover")(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "exhausted temporary derived cover filenames",
    )))
}

fn cleanup_temp_cover(temp_path: &Path) {
    if let Err(err) = fs::remove_file(temp_path)
        && err.kind() != ErrorKind::NotFound
    {
        tracing::warn!(path = %temp_path.display(), error = %err, "failed to remove temp cover");
    }
}

#[cfg(unix)]
fn sync_covers_dir(dir: &Path) -> Result<(), ServerError> {
    File::open(dir).and_then(|file| file.sync_all()).map_err(io_err("sync_derived_covers_dir"))
}

#[cfg(not(unix))]
fn sync_covers_dir(_dir: &Path) -> Result<(), ServerError> {
    Ok(())
}
