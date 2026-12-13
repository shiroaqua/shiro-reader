//! Self-hosted single-binary sync, CAS, and telemetry server (`L6: apps/server`).
//!
//! This crate hosts the server application layer built strictly on top of the `L0`–`L4` shared
//! workspace crates (`shiro-error-catalog`, `shiro-domain`, `shiro-crypto`,
//! `shiro-book-container`, `shiro-protocol`, `shiro-sync-kernel`, `shiro-sqlite-models`, and
//! `shiro-telemetry`).

pub mod actor;
pub mod cas;
pub mod config;
pub mod db;
pub mod error;
pub mod http;
pub mod ws;

use std::path::Path;

pub use actor::{
    ActorLifecycleState, ActorManagerActor, ActorManagerHandle, CatchUpPlan, SubscribeSessionInput,
    UserLibraryActor, UserLibraryHandle,
};
pub use cas::{
    BoundedSink, CasIngestionGate, CasIngestionOutcome, CasIngestionReport, CasRegistry,
    EpubParserPool, EpubValidationResult, PDFIUM_WORKER_SUBCOMMAND, PdfSandboxIpcRequest,
    PdfSandboxIpcResponse, PdfSandboxTaskKind, PdfValidationResult, PdfiumProcessPool,
    PdfiumSupervisor, ServerCasStore, run_pdfium_worker_process,
};
pub use config::{EpubIngestionLimits, PdfSandboxLimits, ServerRuntimeConfig};
pub use db::{IdentityAuthActor, IdentityAuthHandle};
pub use error::ServerError;
pub use http::{ServerAppState, build_router};

/// Loads and validates [`ServerRuntimeConfig`] from an optional config file path and process
/// environment overrides at startup.
pub fn load_server_config(config_path: Option<&Path>) -> Result<ServerRuntimeConfig, ServerError> {
    let _ = config_path;
    todo!()
}

/// Launches the self-hosted `shiro-server` runtime using the boundary-validated
/// [`ServerRuntimeConfig`], wiring identity auth, CAS formal pool scanning, EPUB/PDFium ingestion
/// pools, per-user library actors, Axum HTTP/WebSocket serving, and graceful shutdown draining
/// with WAL checkpointing.
pub async fn run_server(config: ServerRuntimeConfig) -> Result<(), ServerError> {
    db::projection_db::verify_projection_skeleton_refs();
    let _ = (
        config.bind_addr,
        config,
        IdentityAuthActor::open_and_channel,
        ServerCasStore::open_and_scan_formal_pool,
        EpubParserPool::new,
        PdfiumSupervisor::new,
        CasIngestionGate::new,
        UserLibraryActor::open_and_wake,
        ActorManagerActor::new,
        build_router,
        tokio::net::TcpListener::bind::<std::net::SocketAddr>,
    );
    todo!()
}
