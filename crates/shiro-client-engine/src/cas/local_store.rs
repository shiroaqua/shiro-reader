//! Cross-workspace immutable local CAS container store and lock-free witness registry
//! (`§1.4.5`, `Rule G-3(4)`, `Rule G-4(1)-(3)`, `VETO-2.1`, `VETO-2.6`, `VETO-4.5`).

use std::{fs::File, io::Read, path::PathBuf, sync::Arc};

use dashmap::DashMap;
use shiro_book_container::{
    CasDir, CasLayout, CasRegistryInsert, CommittedCasToken, ContainerPayloadReader,
    StagedCasFile, Unfsynced, VerifiedContainerHeader,
};
use shiro_domain::{BookMetadataSnapshot, BookTitle, BookType, ContentHash, FileSize, PageCount};
use shiro_sync_kernel::CasLookup;

use crate::ClientEngineError;

/// `§1.4.5` + `VETO-2.1` / `VETO-2.6`: Lock-free in-memory CAS witness registry (`DashMap`).
#[derive(Debug, Default)]
pub struct LocalCasRegistry {
    entries: DashMap<ContentHash, (BookType, FileSize)>,
}

impl LocalCasRegistry {
    pub fn new() -> Self {
        Self {
            entries: DashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Registers an already-on-disk container verified via O(1) 42B header check during lazy open or scan.
    pub fn register_verified_on_disk(&self, header: &VerifiedContainerHeader) {
        let _ = (&self.entries, header);
        todo!()
    }
}

impl CasLookup for LocalCasRegistry {
    fn lookup(&self, hash: ContentHash) -> Option<(BookType, FileSize)> {
        let _ = (&self.entries, hash);
        todo!()
    }
}

impl CasRegistryInsert for LocalCasRegistry {
    fn register_committed(&self, token: &CommittedCasToken) {
        let _ = (&self.entries, token);
        todo!()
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
    staging_dir: PathBuf,
    cover_cache_dir: PathBuf,
    registry: Arc<LocalCasRegistry>,
}

impl LocalCasStore {
    pub fn open_or_create(
        cas_root: PathBuf,
        staging_dir: PathBuf,
        cover_cache_dir: PathBuf,
    ) -> Result<Self, ClientEngineError> {
        let _ = (cas_root, staging_dir, cover_cache_dir, CasLayout::Flat);
        todo!()
    }

    pub fn registry(&self) -> &LocalCasRegistry {
        &self.registry
    }

    pub fn registry_arc(&self) -> Arc<LocalCasRegistry> {
        Arc::clone(&self.registry)
    }

    pub fn container_path(&self, hash: ContentHash) -> PathBuf {
        self.cas_dir.container_path(hash)
    }

    pub fn cover_cache_path(&self, hash: ContentHash) -> PathBuf {
        let _ = (&self.cover_cache_dir, hash);
        todo!()
    }

    /// `Rule G-4(1)`: Stages raw book payload, computes header-bound hash, executes 4-step fsync, registers token.
    pub fn import_payload_fsync(
        &self,
        book_type: BookType,
        payload_size: FileSize,
        payload: &mut impl Read,
    ) -> Result<CommittedCasToken, ClientEngineError> {
        let _ = (
            &self.cas_dir,
            &self.staging_dir,
            book_type,
            payload_size,
            payload,
            StagedCasFile::<Unfsynced>::fsync_data,
        );
        todo!()
    }

    /// `Rule G-4(1)`: Verifies incoming 42B container stream, executes 4-step fsync, registers token.
    pub fn ingest_container_stream_fsync(
        &self,
        expected_hash: ContentHash,
        stream: &mut impl Read,
    ) -> Result<CommittedCasToken, ClientEngineError> {
        let _ = (
            &self.cas_dir,
            &self.staging_dir,
            expected_hash,
            stream,
            std::marker::PhantomData::<StagedCasFile<Unfsynced>>,
        );
        todo!()
    }

    /// `§1.4.4` + `Rule G-3(4)`: Lazy open with O(1) 42B header check, lazy registry populate, and `[42..42+size)` reader.
    pub fn open_payload_reader_lazy(
        &self,
        hash: ContentHash,
    ) -> Result<(VerifiedContainerHeader, ContainerPayloadReader<File>), ClientEngineError> {
        let _ = (&self.cas_dir, &self.registry, hash);
        todo!()
    }

    /// Extracts EPUB metadata/cover strictly via bounded `[42..42+size)` `ContainerPayloadReader` + `rbook::Epub`.
    pub fn extract_epub_import_info(
        &self,
        hash: ContentHash,
    ) -> Result<ExtractedEpubImportInfo, ClientEngineError> {
        let _ = (self, hash, std::marker::PhantomData::<rbook::Epub>);
        todo!()
    }

    pub fn write_cover_cache_atomic(
        &self,
        hash: ContentHash,
        bytes: &[u8],
    ) -> Result<PathBuf, ClientEngineError> {
        let _ = (&self.cover_cache_dir, hash, bytes);
        todo!()
    }
}
