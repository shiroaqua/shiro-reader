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

use std::{
    fs, io::Write, net::SocketAddr, num::{NonZeroU32, NonZeroUsize}, path::{Path, PathBuf},
    sync::Arc, time::Duration,
};
use serde::Deserialize;
use shiro_crypto::{Argon2Params, JwtSigningKey, JwtVerifyingKey};
use shiro_protocol::{NonZeroDuration, RawRuntimeConfig, ValidatedRuntimeConfig};
use shiro_sqlite_models::{MAX_COLS_PER_MODEL, SqliteDriverConfig};
use uuid::Uuid;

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

#[derive(Debug, Deserialize, Default)]
struct ServerFileConfig {
    bind_addr: Option<SocketAddr>, data_root: Option<PathBuf>, runtime: Option<RawRuntimeConfig>,
    access_token_ttl_secs: Option<u64>, refresh_token_ttl_secs: Option<u64>,
    epub_max_entry_bytes: Option<usize>, epub_max_total_bytes: Option<usize>, epub_max_concurrent_parses: Option<usize>,
    pdf_max_workers: Option<usize>, pdf_idle_scale_down_secs: Option<u64>,
    actor_mailbox_capacity: Option<usize>,
}

fn bad_cfg(detail: impl Into<String>) -> ServerError { ServerError::BadRequest { detail: detail.into() } }
fn io_err(stage: &'static str) -> impl FnOnce(std::io::Error) -> ServerError { move |source| ServerError::Io { stage, source } }
fn nz_usize(v: usize, f: &str) -> Result<NonZeroUsize, ServerError> { NonZeroUsize::new(v).ok_or_else(|| bad_cfg(format!("{f} must be > 0"))) }
fn nz_u32(v: u32, f: &str) -> Result<NonZeroU32, ServerError> { NonZeroU32::new(v).ok_or_else(|| bad_cfg(format!("{f} must be > 0"))) }
fn nz_secs(v: u64, f: &str) -> Result<NonZeroDuration, ServerError> { NonZeroDuration::try_new(Duration::from_secs(v)).map_err(|e| bad_cfg(format!("{f}: {e}"))) }

fn load_or_create_jwt_key(data_root: &Path) -> Result<(JwtSigningKey, JwtVerifyingKey), ServerError> {
    fs::create_dir_all(data_root).map_err(io_err("create_data_root"))?;
    let key_path = data_root.join("jwt_hs256.key");
    let raw = match fs::read(&key_path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut key = Vec::with_capacity(32);
            key.extend_from_slice(&Uuid::new_v4().into_bytes());
            key.extend_from_slice(&Uuid::new_v4().into_bytes());
            let tmp = data_root.join(format!(".jwt_hs256.key.{}.tmp", Uuid::new_v4()));
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
            let write_res = opts.open(&tmp).and_then(|mut f| { f.write_all(&key)?; f.sync_all() });
            let link_res = write_res.as_ref().ok().map(|()| fs::hard_link(&tmp, &key_path));
            if let Err(e) = fs::remove_file(&tmp)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(error = %e, "failed to clean temporary JWT key");
            }
            write_res.map_err(io_err("write_jwt_key_tmp"))?;
            match link_res.ok_or_else(|| bad_cfg("missing jwt key publish result"))? {
                Ok(()) => {
                    #[cfg(unix)]
                    fs::File::open(data_root).and_then(|d| d.sync_all()).map_err(io_err("sync_data_root_dir"))?;
                    key
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => fs::read(&key_path).map_err(io_err("read_jwt_key"))?,
                Err(source) => return Err(ServerError::Io { stage: "publish_jwt_key", source }),
            }
        }
        Err(source) => return Err(ServerError::Io { stage: "read_jwt_key", source }),
    };
    if raw.len() != 32 { return Err(bad_cfg(format!("jwt_hs256.key must be 32 bytes, found {}", raw.len()))); }
    Ok((JwtSigningKey::try_from_bytes(&raw)?, JwtVerifyingKey::try_from_bytes(&raw)?))
}

/// Loads and validates [`ServerRuntimeConfig`] from an optional config file path and process
/// environment overrides at startup.
pub fn load_server_config(config_path: Option<&Path>) -> Result<ServerRuntimeConfig, ServerError> {
    let file_cfg = match config_path {
        Some(path) => {
            let bytes = fs::read(path).map_err(io_err("read_server_config"))?;
            serde_json::from_slice::<ServerFileConfig>(&bytes).map_err(|e| bad_cfg(format!("invalid server config JSON: {e}")))?
        }
        None => ServerFileConfig::default(),
    };
    let bind_addr = match std::env::var("SHIRO_SERVER_BIND_ADDR") {
        Ok(raw) if !raw.trim().is_empty() => raw.parse::<SocketAddr>().map_err(|e| bad_cfg(format!("invalid SHIRO_SERVER_BIND_ADDR '{raw}': {e}")))?,
        Ok(_) | Err(std::env::VarError::NotPresent) => file_cfg.bind_addr.unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 8080))),
        Err(std::env::VarError::NotUnicode(_)) => return Err(bad_cfg("SHIRO_SERVER_BIND_ADDR is not valid UTF-8")),
    };
    let data_root = match std::env::var_os("SHIRO_SERVER_DATA_ROOT") {
        Some(raw) if !raw.is_empty() => PathBuf::from(raw),
        _ => file_cfg.data_root.unwrap_or_else(|| PathBuf::from("./shiro-server-data")),
    };
    let runtime = match file_cfg.runtime {
        Some(raw) => ServerRuntimeConfig::validate_runtime_raw(raw)?,
        None => ValidatedRuntimeConfig::recommended_defaults(MAX_COLS_PER_MODEL)?,
    };
    let (jwt_signing_key, jwt_verifying_key) = load_or_create_jwt_key(&data_root)?;
    let epub_max_entry_bytes = nz_usize(
        file_cfg.epub_max_entry_bytes.unwrap_or(64 * 1024 * 1024),
        "epub_max_entry_bytes",
    )?;
    let epub_max_total_bytes = nz_usize(
        file_cfg.epub_max_total_bytes.unwrap_or(512 * 1024 * 1024),
        "epub_max_total_bytes",
    )?;
    if epub_max_entry_bytes > epub_max_total_bytes {
        return Err(bad_cfg("epub_max_entry_bytes must be <= epub_max_total_bytes"));
    }
    Ok(ServerRuntimeConfig {
        bind_addr, data_root, runtime, jwt_signing_key, jwt_verifying_key,
        sqlite_driver: SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_millis(5_000))?,
            read_pool_max_connections: nz_usize(8, "sqlite_read_pool_max_connections")?,
        },
        argon2: Argon2Params {
            memory_kib: nz_u32(65_536, "argon2_memory_kib")?,
            iterations: nz_u32(3, "argon2_iterations")?,
            parallelism: nz_u32(1, "argon2_parallelism")?,
        },
        access_token_ttl: nz_secs(file_cfg.access_token_ttl_secs.unwrap_or(900), "access_token_ttl_secs")?,
        refresh_token_ttl: nz_secs(file_cfg.refresh_token_ttl_secs.unwrap_or(30 * 86_400), "refresh_token_ttl_secs")?,
        epub_limits: EpubIngestionLimits {
            max_entry_bytes: epub_max_entry_bytes,
            max_total_bytes: epub_max_total_bytes,
            max_concurrent_parses: nz_usize(file_cfg.epub_max_concurrent_parses.unwrap_or(4), "epub_max_concurrent_parses")?,
        },
        pdf_limits: PdfSandboxLimits {
            max_workers: nz_usize(file_cfg.pdf_max_workers.unwrap_or(2), "pdf_max_workers")?,
            idle_scale_down: nz_secs(file_cfg.pdf_idle_scale_down_secs.unwrap_or(60), "pdf_idle_scale_down_secs")?,
        },
        actor_mailbox_capacity: nz_usize(file_cfg.actor_mailbox_capacity.unwrap_or(256), "actor_mailbox_capacity")?,
    })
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
    db::projection_db::verify_projection_skeleton_refs();
    for (stage, dir) in [
        ("create_data_root", config.data_root().to_path_buf()), ("create_cas_root_dir", config.cas_root_dir()),
        ("create_cas_staging_dir", config.cas_staging_dir()), ("create_cas_covers_dir", config.cas_covers_dir()),
    ] { fs::create_dir_all(&dir).map_err(io_err(stage))?; }
    let worker_exe = std::env::current_exe().map_err(io_err("resolve_current_exe"))?;
    let cfg = Arc::new(config);
    let (id_actor, id_handle) = IdentityAuthActor::open_and_channel(Arc::clone(&cfg)).await?;
    let id_task = tokio::spawn(id_actor.run());
    let server_id = id_handle.ensure_server_id().await?;
    let cas_store = Arc::new(ServerCasStore::open_and_scan_formal_pool(cfg.cas_root_dir(), cfg.cas_staging_dir(), cfg.cas_covers_dir())?);
    let (pdf_sup, pdf_pool) = PdfiumSupervisor::new(cfg.runtime.clone(), cfg.pdf_limits, worker_exe, cfg.actor_mailbox_capacity);
    let pdf_task = tokio::spawn(pdf_sup.run());
    let ingestion_gate = Arc::new(CasIngestionGate::new(Arc::clone(&cas_store), EpubParserPool::new(cfg.epub_limits), pdf_pool.clone()));
    let (mgr_actor, mgr_handle) = ActorManagerActor::new(Arc::clone(&cfg), cas_store.registry_arc());
    let mgr_task = tokio::spawn(mgr_actor.run());

    let (sweep_stop_tx, mut sweep_stop_rx) = tokio::sync::oneshot::channel::<()>();
    let sweep_mgr = mgr_handle.clone();
    let sweep_interval = cfg.runtime.actor_idle_hibernation_timeout().get();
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
        match tokio::net::TcpListener::bind(cfg.bind_addr).await {
            Ok(listener) => {
                if let Ok(addr) = listener.local_addr() { tracing::info!(%addr, server_id = %server_id.as_uuid(), "shiro-server listening"); }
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
