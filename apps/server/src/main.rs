//! Single-binary entrypoint for `shiro-server` (`§1.5.4`, `Rule G-10(3)`).
//!
//! Dispatches between the main Tokio/Axum server mode and the isolated `pdfium-worker` subprocess
//! mode before constructing any async runtime so the main server process never loads or invokes
//! `libpdfium`.

use std::{path::PathBuf, process::ExitCode};

use shiro_server::{
    PDFIUM_WORKER_SUBCOMMAND, ServerError, load_server_config, run_pdfium_worker_process,
    run_server,
};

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

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

fn run_main() -> Result<(), ServerError> {
    match parse_cli_mode(std::env::args())? {
        ServerCliMode::PdfiumWorker => run_pdfium_worker_process(),
        ServerCliMode::Serve { config_path } => {
            init_tracing();
            let cfg = load_server_config(config_path.as_deref())?;
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|source| ServerError::Io {
                    stage: "tokio_runtime_build",
                    source,
                })?;
            rt.block_on(run_server(cfg))
        }
    }
}

fn main() -> ExitCode {
    match run_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(error = %err, "shiro-server exited with error");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ServerCliMode, parse_cli_mode};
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
}
