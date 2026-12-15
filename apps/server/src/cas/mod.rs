//! Server-side Content-Addressable Storage (CAS) store, resident witness registry, EPUB ingestion
//! validation pool, process-isolated PDFium sandbox worker pool, and dual-track ingestion gate.

pub mod epub_pool;
pub mod ingestion_gate;
pub(crate) mod pdfium_ipc;
pub mod pdfium_pool;
pub mod pdfium_worker;
pub mod store;

pub use epub_pool::{BoundedSink, EpubParserPool, EpubValidationResult};
pub use ingestion_gate::{CasIngestionGate, CasIngestionOutcome, CasIngestionReport};
pub use pdfium_pool::{PdfValidationResult, PdfiumProcessPool, PdfiumSupervisor};
pub use pdfium_worker::{
    PDFIUM_WORKER_SUBCOMMAND, PdfSandboxIpcRequest, PdfSandboxIpcResponse, PdfSandboxTaskKind,
    run_pdfium_worker_process,
};
pub use store::{CasRegistry, ServerCasStore};
