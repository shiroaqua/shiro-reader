//! Self-hosted single-binary sync, CAS, and telemetry server (`L6: apps/server`).
//!
//! This crate hosts the server application layer built strictly on top of the `L0`–`L4` shared
//! workspace crates (`error-catalog`, `domain`, `crypto`,
//! `book-container`, `protocol`, `sync-kernel`, `sqlite-models`, and
//! `telemetry`).

pub mod actor;
pub mod cas;
pub mod config;
pub mod db;
pub mod error;
pub mod http;
pub mod ws;

use std::{fs, sync::Arc};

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
pub use config::{
    DEFAULT_SERVER_CONFIG_FILE_NAME, DEFAULT_SERVER_ROOT_DIR, EpubIngestionLimits,
    PdfSandboxLimits, ServerLoggingConfig, ServerRuntimeConfig,
};
pub use db::{IdentityAuthActor, IdentityAuthHandle};
pub use error::ServerError;
pub use http::{ServerAppState, build_router};

fn io_err(stage: &'static str) -> impl FnOnce(std::io::Error) -> ServerError {
    move |source| ServerError::Io { stage, source }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %err, "failed to install Ctrl+C handler");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => { let _ = sig.recv().await; }
            Err(err) => { tracing::warn!(error = %err, "failed to install SIGTERM handler"); std::future::pending::<()>().await; }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => tracing::info!("received Ctrl+C; draining shiro-server"),
        () = terminate => tracing::info!("received SIGTERM; draining shiro-server"),
    }
}

/// Launches the self-hosted `shiro-server` runtime using the boundary-validated
/// [`ServerRuntimeConfig`], wiring identity auth, CAS formal pool scanning, EPUB/PDFium ingestion
/// pools, per-user library actors, Axum HTTP/WebSocket serving, and graceful shutdown draining
/// with WAL checkpointing.
pub async fn run_server(config: ServerRuntimeConfig) -> Result<(), ServerError> {
    fs::create_dir_all(config.root_dir()).map_err(io_err("create_root_dir"))?;
    let worker_exe = std::env::current_exe().map_err(io_err("resolve_current_exe"))?;
    let cfg = Arc::new(config);
    let (id_actor, id_handle) = IdentityAuthActor::open_and_channel(Arc::clone(&cfg)).await?;
    let id_task = tokio::spawn(id_actor.run());
    let server_id = id_handle.ensure_server_id().await?;
    id_handle.ensure_default_user().await?;
    let cas_store = Arc::new(ServerCasStore::open_and_scan_formal_pool(cfg.root_dir())?);
    let (pdf_sup, pdf_pool) = PdfiumSupervisor::new(
        cfg.pdf_limits,
        cfg.sandbox_task_timeout,
        cfg.sandbox_rotation_quota,
        worker_exe,
        cfg.actor_mailbox_capacity,
    );
    let pdf_task = tokio::spawn(pdf_sup.run());
    let ingestion_gate = Arc::new(CasIngestionGate::new(Arc::clone(&cas_store), EpubParserPool::new(cfg.epub_limits), pdf_pool.clone()));
    let (mgr_actor, mgr_handle) = ActorManagerActor::new(Arc::clone(&cfg), cas_store.registry_arc());
    let mgr_task = tokio::spawn(mgr_actor.run());

    let (sweep_stop_tx, mut sweep_stop_rx) = tokio::sync::oneshot::channel::<()>();
    let sweep_mgr = mgr_handle.clone();
    let sweep_interval = cfg.actor_idle_hibernation_timeout.get();
    let sweep_task = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(sweep_interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = &mut sweep_stop_rx => break,
                _ = ticker.tick() => if let Err(err) = sweep_mgr.sweep_idle_hibernation().await {
                    tracing::warn!(%err, "idle hibernation sweep failed");
                    if matches!(err, ServerError::ActorChannelClosed { .. }) {
                        break;
                    }
                }
            }
        }
    });

    let serve_res = {
        let router = build_router(ServerAppState {
            server_id, config: Arc::clone(&cfg), identity_auth: id_handle.clone(),
            actor_manager: mgr_handle.clone(), cas_store, ingestion_gate,
        });
        match tokio::net::TcpListener::bind(cfg.bind).await {
            Ok(listener) => {
                if let Ok(addr) = listener.local_addr() { tracing::info!(%addr, server_id = %server_id.into_inner(), "shiro-server listening"); }
                axum::serve(listener, router).with_graceful_shutdown(shutdown_signal()).await.map_err(io_err("axum_serve"))
            }
            Err(source) => Err(ServerError::Io { stage: "tcp_listener_bind", source }),
        }
    };

    drop(sweep_stop_tx);
    if let Err(err) = sweep_task.await { tracing::warn!(%err, "idle hibernation sweep task join failed"); }
    if let Err(err) = mgr_handle.shutdown_all().await { tracing::warn!(%err, "actor manager shutdown failed"); }
    if let Err(err) = pdf_pool.shutdown().await { tracing::warn!(%err, "pdfium supervisor shutdown failed"); }
    if let Err(err) = id_handle.shutdown().await { tracing::warn!(%err, "identity auth actor shutdown failed"); }
    drop((mgr_handle, pdf_pool, id_handle));
    if let Err(err) = mgr_task.await { tracing::warn!(%err, "actor manager task join failed"); }
    if let Err(err) = pdf_task.await { tracing::warn!(%err, "pdfium supervisor task join failed"); }
    match id_task.await {
        Ok(Ok(_)) => {}
        Ok(Err(err)) => tracing::warn!(%err, "identity auth actor exited with error"),
        Err(err) => tracing::warn!(%err, "identity auth task join failed"),
    }
    serve_res
}
