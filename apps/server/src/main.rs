//! Single-binary entrypoint for `shiro-server` (`§1.5.4`, `Rule G-10(3)`).
//!
//! Dispatches between the main Tokio/Axum server mode and the isolated `pdfium-worker` subprocess
//! mode before constructing any async runtime so the main server process never loads or invokes
//! `libpdfium`.

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

use shiro_server::{
    PDFIUM_WORKER_SUBCOMMAND, ServerError, ServerRuntimeConfig, load_server_config,
    run_pdfium_worker_process, run_server,
};
use tracing_appender::{
    non_blocking::WorkerGuard,
    rolling::{RollingFileAppender, Rotation},
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Debug, Clone, PartialEq, Eq)]
enum ServerCliMode {
    Serve { config_path: Option<PathBuf> },
    PdfiumWorker,
}

fn parse_cli_mode(args: impl IntoIterator<Item = String>) -> Result<ServerCliMode, ServerError> {
    let mut iter = args.into_iter().skip(1);
    match iter.next().as_deref() {
        Some(PDFIUM_WORKER_SUBCOMMAND) => {
            if let Some(extra) = iter.next() {
                return Err(ServerError::BadRequest {
                    detail: format!(
                        "unexpected argument after {PDFIUM_WORKER_SUBCOMMAND}: {extra}"
                    ),
                });
            }
            Ok(ServerCliMode::PdfiumWorker)
        }
        Some("--config") => {
            let path = iter.next().ok_or_else(|| ServerError::BadRequest {
                detail: "missing path after --config".to_owned(),
            })?;
            if let Some(extra) = iter.next() {
                return Err(ServerError::BadRequest {
                    detail: format!("unexpected trailing CLI argument: {extra}"),
                });
            }
            Ok(ServerCliMode::Serve {
                config_path: Some(PathBuf::from(path)),
            })
        }
        None => Ok(ServerCliMode::Serve { config_path: None }),
        Some(unexpected) => Err(ServerError::BadRequest {
            detail: format!("unexpected CLI argument: {unexpected}"),
        }),
    }
}

fn build_server_subscriber(
    filter: tracing_subscriber::EnvFilter,
    logs_dir: Option<&Path>,
) -> Result<(impl tracing::Subscriber + Send + Sync, Option<WorkerGuard>), ServerError> {
    let (file_layer, guard) = match logs_dir {
        Some(dir) => {
            std::fs::create_dir_all(dir).map_err(|source| ServerError::Io {
                stage: "create_logs_dir",
                source,
            })?;
            let appender = RollingFileAppender::builder()
                .rotation(Rotation::DAILY)
                .filename_prefix("shiro-server")
                .filename_suffix("log")
                .build(dir)
                .map_err(|err| ServerError::Io {
                    stage: "init_log_file_appender",
                    source: std::io::Error::other(err.to_string()),
                })?;
            let (non_blocking, guard) = tracing_appender::non_blocking(appender);
            let layer = tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(non_blocking);
            (Some(layer), Some(guard))
        }
        None => (None, None),
    };
    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(file_layer);
    Ok((subscriber, guard))
}

fn init_tracing(cfg: &ServerRuntimeConfig) -> Result<Option<WorkerGuard>, ServerError> {
    let filter = tracing_subscriber::EnvFilter::try_new(&cfg.logging.filter)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let logs_dir = cfg.logging.log_to_file.then(|| cfg.logs_dir());
    let (subscriber, guard) = build_server_subscriber(filter, logs_dir.as_deref())?;
    let _ = subscriber.try_init();
    Ok(guard)
}

fn run_main() -> ExitCode {
    let mode = match parse_cli_mode(std::env::args()) {
        Ok(mode) => mode,
        Err(err) => {
            eprintln!("shiro-server exited with error: {err}");
            return ExitCode::FAILURE;
        }
    };
    match mode {
        ServerCliMode::PdfiumWorker => {
            if let Err(err) = run_pdfium_worker_process() {
                eprintln!("shiro-server exited with error: {err}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        ServerCliMode::Serve { config_path } => {
            let cfg = match load_server_config(config_path.as_deref()) {
                Ok(cfg) => cfg,
                Err(err) => {
                    eprintln!("shiro-server exited with error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let _log_guard = match init_tracing(&cfg) {
                Ok(guard) => guard,
                Err(err) => {
                    eprintln!("shiro-server exited with error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if cfg.logging.log_to_file {
                tracing::info!(
                    logs_dir = %cfg.logs_dir().display(),
                    "shiro-server file logging enabled"
                );
            }
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(source) => {
                    let err = ServerError::Io {
                        stage: "tokio_runtime_build",
                        source,
                    };
                    tracing::error!(error = %err, "shiro-server exited with error");
                    return ExitCode::FAILURE;
                }
            };
            if let Err(err) = rt.block_on(run_server(cfg)) {
                tracing::error!(error = %err, "shiro-server exited with error");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
    }
}

fn main() -> ExitCode {
    run_main()
}

#[cfg(test)]
mod tests {
    use super::{ServerCliMode, build_server_subscriber, parse_cli_mode};
    use std::path::PathBuf;

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_default_serve_mode() {
        assert_eq!(
            parse_cli_mode(owned(&["shiro-server"])).ok(),
            Some(ServerCliMode::Serve { config_path: None })
        );
    }

    #[test]
    fn parses_config_serve_mode() {
        assert_eq!(
            parse_cli_mode(owned(&["shiro-server", "--config", "/etc/shiro.toml"])).ok(),
            Some(ServerCliMode::Serve {
                config_path: Some(PathBuf::from("/etc/shiro.toml")),
            })
        );
    }

    #[test]
    fn parses_pdfium_worker_mode() {
        assert_eq!(
            parse_cli_mode(owned(&["shiro-server", "pdfium-worker"])).ok(),
            Some(ServerCliMode::PdfiumWorker)
        );
    }

    #[test]
    fn rejects_invalid_cli_arguments() {
        assert!(parse_cli_mode(owned(&["shiro-server", "--config"])).is_err());
        assert!(parse_cli_mode(owned(&["shiro-server", "--unknown"])).is_err());
        assert!(parse_cli_mode(owned(&["shiro-server", "pdfium-worker", "--extra"])).is_err());
        assert!(
            parse_cli_mode(owned(&["shiro-server", "--config", "/etc/shiro.toml", "--extra"]))
                .is_err()
        );
    }

    #[test]
    fn server_file_logging_writes_daily_ansi_free_log_file() {
        let tmp = tempfile::tempdir().unwrap();
        let (subscriber, guard) =
            build_server_subscriber(tracing_subscriber::EnvFilter::new("info"), Some(tmp.path()))
                .unwrap();
        assert!(guard.is_some());

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("server-file-log-check");
        });
        drop(guard);

        let log_files: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("shiro-server.") && n.ends_with(".log"))
            })
            .collect();
        assert_eq!(log_files.len(), 1);

        let contents = std::fs::read_to_string(&log_files[0]).unwrap();
        assert!(contents.contains("server-file-log-check"));
        assert!(!contents.contains("\x1b["));
    }

    #[test]
    fn server_console_only_logging_does_not_create_logs_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let (_subscriber, guard) =
            build_server_subscriber(tracing_subscriber::EnvFilter::new("info"), None).unwrap();
        assert!(guard.is_none());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }
}
