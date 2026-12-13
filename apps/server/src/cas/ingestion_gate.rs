//! Dual-track Content-Addressable Storage (CAS) ingestion gate orchestration (`§1.2.3`, `§1.5.4`,
//! `Rule G-4(1)`, `workspace_contracts.md §4.8`).
//!
//! Enforces strict disk-before-database admission for staged `.book` containers:
//! 1. Verifies the 42-byte container header and header-bound content hash in the independent
//!    staging directory (mismatch returns `400 Bad Request`).
//! 2. Statically dispatches dual-track validation by `BookType`:
//!    - `BookType::Epub` -> [`EpubParserPool`] (`strict(false)` full-spine CRC validation with
//!      bounded decompression sink against ZIP bombs);
//!    - `BookType::Pdf` -> [`PdfiumProcessPool`] (process-isolated OS subprocess sandbox).
//! 3. Any policy rejection (`403` `ServerError::CasPolicyRejected`) or structural/CRC corruption
//!    (`422` `ServerError::CasCorruptBook`) removes the staged file immediately without promoting
//!    into the CAS pool or registering in `CasRegistry`.
//! 4. Valid containers pass through [`ServerCasStore::promote_staged_fsync`] (4-step crash-safe
//!    `fsync` barrier), register via `&CommittedCasToken` into `CasRegistry`, persist the derived
//!    static cover, and return [`CasIngestionOutcome::NewlyCommitted`] (`201 Created`) or
//!    [`CasIngestionOutcome::AlreadyExisted`] (`200 OK`).

use std::sync::Arc;

use shiro_book_container::{StagedCasFile, Unfsynced, VerifiedContainerHeader};
use shiro_domain::{ContentHash, PageCount};
use shiro_protocol::CasUploadResponseDto;

use crate::{
    ServerError,
    cas::{EpubParserPool, PdfiumProcessPool, ServerCasStore},
};

/// `§1.5.4` + `workspace_contracts.md §4.8`: Dual-track CAS ingestion gate validation report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasIngestionReport {
    /// Verified 42-byte `.book` container header.
    pub header: VerifiedContainerHeader,
    /// Validated page count extracted by the EPUB or PDF ingestion track.
    pub page_count: PageCount,
    /// Optional derived static cover bytes paired with their static MIME type.
    pub cover_bytes: Option<(Vec<u8>, &'static str)>,
}

/// Admission disposition for `PUT /cas/blobs/{hash}` (`201 Created` vs idempotent `200 OK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasIngestionOutcome {
    /// The staged container was newly promoted into the CAS pool (`201 Created`).
    NewlyCommitted(CasUploadResponseDto),
    /// An identical verified container already existed in the CAS pool (`200 OK`).
    AlreadyExisted(CasUploadResponseDto),
}

impl CasIngestionOutcome {
    /// Returns the HTTP response DTO carried by either admission disposition.
    #[must_use]
    pub const fn response(&self) -> CasUploadResponseDto {
        match *self {
            Self::NewlyCommitted(dto) | Self::AlreadyExisted(dto) => dto,
        }
    }

    /// Returns `true` when the container was newly promoted into the CAS pool (`201 Created`).
    #[must_use]
    pub const fn is_newly_committed(&self) -> bool {
        matches!(self, Self::NewlyCommitted(_))
    }
}

/// Concrete dual-track CAS ingestion orchestrator (`EPUB BoundedSink` + `PdfiumProcessPool`).
#[derive(Debug, Clone)]
pub struct CasIngestionGate {
    store: Arc<ServerCasStore>,
    epub_pool: EpubParserPool,
    pdf_pool: PdfiumProcessPool,
}

impl CasIngestionGate {
    /// Constructs a new dual-track [`CasIngestionGate`] backed by the shared [`ServerCasStore`]
    /// and the dedicated EPUB and PDFium validation pools.
    #[must_use]
    pub fn new(
        store: Arc<ServerCasStore>,
        epub_pool: EpubParserPool,
        pdf_pool: PdfiumProcessPool,
    ) -> Self {
        Self {
            store,
            epub_pool,
            pdf_pool,
        }
    }

    /// Returns a reference to the backing [`ServerCasStore`].
    #[must_use]
    pub fn store(&self) -> &Arc<ServerCasStore> {
        &self.store
    }

    /// Returns a reference to the bounded EPUB validation pool.
    #[must_use]
    pub fn epub_pool(&self) -> &EpubParserPool {
        &self.epub_pool
    }

    /// Returns a reference to the isolated PDFium subprocess worker pool.
    #[must_use]
    pub fn pdf_pool(&self) -> &PdfiumProcessPool {
        &self.pdf_pool
    }

    /// Validates a staged container via the EPUB or PDF track (`403`/`422` on rejection), runs the
    /// 4-step crash-safe `fsync` promotion barrier, registers the resulting `CommittedCasToken`
    /// into `CasRegistry`, and persists the derived cover.
    pub async fn validate_and_admit_staged(
        &self,
        expected_hash: ContentHash,
        staged: StagedCasFile<Unfsynced>,
    ) -> Result<(CasIngestionOutcome, CasIngestionReport), ServerError> {
        let _ = (
            &self.store,
            &self.epub_pool,
            &self.pdf_pool,
            expected_hash,
            staged,
        );
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;
    use std::future::Future;
    use std::sync::Arc;

    use shiro_book_container::{StagedCasFile, Unfsynced, VerifiedContainerHeader};
    use shiro_domain::{ContentHash, PageCount};
    use shiro_protocol::CasUploadResponseDto;

    use crate::{
        ServerError,
        cas::{EpubParserPool, PdfiumProcessPool, ServerCasStore},
    };

    use super::{CasIngestionGate, CasIngestionOutcome, CasIngestionReport};

    fn assert_send_sync_clone_debug<T: Send + Sync + Clone + Debug>() {}
    fn assert_copy_eq<T: Copy + Eq>() {}
    fn assert_eq_trait<T: Eq>() {}
    fn assert_future_send<F: Future<Output = Result<(CasIngestionOutcome, CasIngestionReport), ServerError>> + Send>(
        _: F,
    ) {
    }

    fn verify_report_fields(
        report: CasIngestionReport,
    ) -> (
        VerifiedContainerHeader,
        PageCount,
        Option<(Vec<u8>, &'static str)>,
    ) {
        (report.header, report.page_count, report.cover_bytes)
    }

    fn verify_outcome_variants(dto: CasUploadResponseDto) -> (bool, bool, CasUploadResponseDto) {
        let created = CasIngestionOutcome::NewlyCommitted(dto);
        let existed = CasIngestionOutcome::AlreadyExisted(dto);
        (
            created.is_newly_committed(),
            existed.is_newly_committed(),
            created.response(),
        )
    }

    fn verify_gate_api(
        store: Arc<ServerCasStore>,
        epub_pool: EpubParserPool,
        pdf_pool: PdfiumProcessPool,
        expected_hash: ContentHash,
        staged: StagedCasFile<Unfsynced>,
    ) {
        let gate = CasIngestionGate::new(store, epub_pool, pdf_pool);
        let _store: &Arc<ServerCasStore> = gate.store();
        let _epub: &EpubParserPool = gate.epub_pool();
        let _pdf: &PdfiumProcessPool = gate.pdf_pool();
        assert_future_send(gate.validate_and_admit_staged(expected_hash, staged));
    }

    #[test]
    fn cas_ingestion_types_satisfy_contract_traits_and_signatures() {
        assert_send_sync_clone_debug::<CasIngestionGate>();
        assert_send_sync_clone_debug::<CasIngestionReport>();
        assert_send_sync_clone_debug::<CasIngestionOutcome>();
        assert_eq_trait::<CasIngestionReport>();
        assert_copy_eq::<CasIngestionOutcome>();

        let _ = (verify_report_fields, verify_outcome_variants, verify_gate_api);
    }
}
