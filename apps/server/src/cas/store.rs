//! Global cross-user immutable sharded CAS store (`ServerCasStore`) and in-memory
//! `DashMap`-backed witness index (`CasRegistry`) for `shiro-server`.
//!
//! Aligns with `§1.2.3`, `§1.5.3`, `Rule G-4(1)-(3)`, `Rule D-8(4)`, `Appendix B.1`,
//! and Rust philosophy Iron Laws 2 & 4 (`VETO-2.1`, `VETO-2.6`, `VETO-4.5`).

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
};

use dashmap::DashMap;
use shiro_book_container::{
    BOOK_CONTAINER_HEADER_LEN, CasDir, CasLayout, CasRegistryInsert, CommittedCasToken,
    StagedCasFile, Unfsynced, VerifiedContainerHeader,
};
use shiro_domain::{BookType, ContentHash, FileSize};
use shiro_protocol::CasHeadMetadata;
use shiro_sync_kernel::CasLookup;

use crate::ServerError;

/// Global in-memory server CAS witness index backed by a lock-free sharded [`DashMap`]
/// (`§1.5.3`, `VETO-2.1`, `VETO-2.6`, `VETO-4.5`).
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
        Self {
            entries: DashMap::new(),
        }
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
        let _ = (&self.entries, header);
        todo!()
    }
}

impl CasLookup for CasRegistry {
    fn lookup(&self, hash: ContentHash) -> Option<(BookType, FileSize)> {
        let _ = (&self.entries, hash);
        todo!()
    }
}

impl CasRegistryInsert for CasRegistry {
    fn register_committed(&self, token: &CommittedCasToken) {
        let _ = (&self.entries, token);
        todo!()
    }
}

/// Global cross-user immutable sharded CAS store (`CasLayout::Sharded`, `Appendix B.1`).
///
/// Physical layout:
/// - Formal pool: `<root>/cas/<xx>/<blake3>.book` (managed by [`CasDir`])
/// - Staging directory: isolated outside `<root>/cas/` and strictly ignored during startup scans
/// - Derived covers directory: static cover cache served via `GET /cas/covers/{hash}`
///
/// Per `Rule G-4(3)`, committed `.book` containers are immutable and permanent: this store
/// intentionally exposes zero deletion operations for formal CAS container files.
#[derive(Debug)]
pub struct ServerCasStore {
    cas_dir: CasDir,
    staging_dir: PathBuf,
    covers_dir: PathBuf,
    registry: Arc<CasRegistry>,
}

impl ServerCasStore {
    /// Opens the sharded formal CAS directory and scans ONLY the formal
    /// `<root>/cas/<xx>/<hash>.book` pool (strictly ignoring `staging_dir`), validating each
    /// 42-byte container header (`Version == 0x01`, valid [`BookType`], and
    /// `42 + payload_size == stat.len()`) to populate the resident [`CasRegistry`].
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if the formal pool, staging directory, or covers directory cannot
    /// be initialized or scanned, or if container metadata inspection fails.
    pub fn open_and_scan_formal_pool(
        cas_root: PathBuf,
        staging_dir: PathBuf,
        covers_dir: PathBuf,
    ) -> Result<Self, ServerError> {
        let _ = (
            cas_root,
            staging_dir,
            covers_dir,
            CasLayout::Sharded,
            CasRegistry::register_scanned_formal_container,
        );
        todo!()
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

    /// Returns the isolated CAS staging directory path (physically outside the formal CAS pool).
    #[must_use]
    pub fn staging_dir(&self) -> &Path {
        &self.staging_dir
    }

    /// Computes the deterministic sharded path `<root>/cas/<xx>/<hash>.book` for `hash`.
    #[must_use]
    pub fn container_path(&self, hash: ContentHash) -> PathBuf {
        self.cas_dir.container_path(hash)
    }

    /// `Rule D-8(4)`: Builds zero-disk-I/O RFC 9110 `HEAD` metadata directly from [`CasRegistry`]
    /// with `content_length = payload_size.checked_add(42)` (no overflow, no unwrap).
    #[must_use]
    pub fn head_metadata(&self, hash: ContentHash) -> Option<CasHeadMetadata> {
        let _ = (&self.registry, hash, BOOK_CONTAINER_HEADER_LEN);
        todo!()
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
        let _ = (&self.cas_dir, &self.registry, staged);
        todo!()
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
        let _ = (&self.cas_dir, hash);
        todo!()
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
        let _ = (&self.covers_dir, hash, cover_bytes, mime_type);
        todo!()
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
        let _ = (&self.covers_dir, hash);
        todo!()
    }
}
