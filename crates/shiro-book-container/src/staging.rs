//! Power-safe 4-step non-overwriting `fsync` CAS staging typestate (`Rule G-4(1)` / `VETO-2.6`).

use std::{
    io::Read,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use shiro_domain::{BookType, ContentHash, FileSize};

use crate::{ContainerIoError, VerifiedContainerHeader};

/// Physical directory layout for committed CAS `.book` containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasLayout {
    /// Client-side flat layout: `<local_cas>/<blake3>.book`.
    Flat,
    /// Server-side 2-hex-char prefix sharded layout: `<root>/cas/<xx>/<blake3>.book`.
    Sharded,
}

/// Validated handle to a committed CAS root directory (isolated from staging directories).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasDir {
    root: PathBuf,
    layout: CasLayout,
}

impl CasDir {
    /// Opens or creates the CAS root directory with the requested physical layout.
    pub fn open_or_create(root: PathBuf, layout: CasLayout) -> Result<Self, ContainerIoError> {
        let _ = (root, layout);
        todo!()
    }

    /// Returns the root path of this CAS directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the physical layout of this CAS directory.
    pub const fn layout(&self) -> CasLayout {
        self.layout
    }

    /// Computes the target `.book` container path for `hash` under this layout.
    pub fn container_path(&self, hash: ContentHash) -> PathBuf {
        let _ = hash;
        todo!()
    }
}

/// Typestate marker for a staged `.book` container file prior to `fsync_data`.
#[derive(Debug)]
pub struct Unfsynced;

/// Typestate marker for a staged `.book` container file whose data has been `fsync`ed.
#[derive(Debug)]
pub struct DataFsynced;

/// Linear typestate handle enforcing the 4-step power-safe CAS write barrier (`Rule G-4(1)`).
#[derive(Debug)]
pub struct StagedCasFile<State> {
    temp_path: PathBuf,
    header: VerifiedContainerHeader,
    _state: PhantomData<State>,
}

/// Unforgeable proof token emitted only after completing the 4-step `fsync` promotion barrier.
///
/// Fields and construction are strictly private so callers can only obtain a token via
/// [`StagedCasFile::<DataFsynced>::promote_noreplace_and_sync_dir`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommittedCasToken {
    content_hash: ContentHash,
    book_type: BookType,
    payload_size: FileSize,
}

impl CommittedCasToken {
    /// Returns the committed header-bound `BLAKE3` content hash.
    pub const fn content_hash(&self) -> ContentHash {
        self.content_hash
    }

    /// Returns the committed book format discriminant.
    pub const fn book_type(&self) -> BookType {
        self.book_type
    }

    /// Returns the committed payload length in bytes.
    pub const fn payload_size(&self) -> FileSize {
        self.payload_size
    }
}

impl<State> StagedCasFile<State> {
    /// Returns the verified 42-byte header for the staged container.
    pub const fn header(&self) -> &VerifiedContainerHeader {
        &self.header
    }

    /// Returns the temporary staging file path.
    pub fn temp_path(&self) -> &Path {
        &self.temp_path
    }
}

impl StagedCasFile<Unfsynced> {
    /// Streams raw payload bytes into an isolated staging file, computes the header-bound
    /// `BLAKE3` hash, and writes the 42-byte `.book` header.
    pub fn stage_from_payload(
        staging_dir: &Path,
        book_type: BookType,
        payload_size: FileSize,
        payload: &mut impl Read,
    ) -> Result<Self, ContainerIoError> {
        let _ = (
            staging_dir,
            book_type,
            payload_size,
            payload,
            tempfile::Builder::new,
        );
        todo!()
    }

    /// Verifies and writes an already-encapsulated 42-byte `.book` container stream into
    /// an isolated staging file against `expected_hash`.
    pub fn stage_from_container_stream(
        staging_dir: &Path,
        expected_hash: ContentHash,
        stream: &mut impl Read,
    ) -> Result<Self, ContainerIoError> {
        let _ = (staging_dir, expected_hash, stream);
        todo!()
    }

    /// Step 1: flushes staged container data to stable storage (`file.sync_all()`).
    pub fn fsync_data(self) -> Result<StagedCasFile<DataFsynced>, ContainerIoError> {
        let _ = (self.temp_path, self.header, self._state);
        todo!()
    }
}

impl StagedCasFile<DataFsynced> {
    /// Steps 2–4: atomically promotes the staged file without overwriting existing entries,
    /// verifies and syncs the existing target on `AlreadyExists`, and `fsync`s the parent directory.
    pub fn promote_noreplace_and_sync_dir(
        self,
        cas_dir: &CasDir,
    ) -> Result<CommittedCasToken, ContainerIoError> {
        let _ = (self.temp_path, self.header, self._state, cas_dir);
        todo!()
    }
}

/// Zero-I/O in-memory CAS registry insertion contract accepting only committed proof tokens.
pub trait CasRegistryInsert {
    /// Registers a container proven durable by [`CommittedCasToken`].
    fn register_committed(&self, token: &CommittedCasToken);
}
