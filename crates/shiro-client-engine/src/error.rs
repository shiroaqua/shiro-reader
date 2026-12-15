//! Structured error types for `shiro-client-engine` (`VETO-5.1`).

use shiro_book_container::ContainerIoError;
use shiro_domain::{DomainError, ServerId};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{ConfigError, ProtocolError};
use shiro_sqlite_models::DbError;
use shiro_telemetry::TelemetryStoreError;
use thiserror::Error;

/// Unified structured error enum for headless client engine operations.
#[derive(Debug, Error)]
pub enum ClientEngineError {
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error(transparent)]
    Container(#[from] ContainerIoError),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Telemetry(#[from] TelemetryStoreError),
    #[error("pre-write facade rejected local command with code {code:?}: {detail}")]
    PreWriteRejected { code: ErrorCode, detail: String },
    #[error("workspace is not bound to any remote server")]
    WorkspaceNotBound,
    #[error("remote server_id mismatch: expected {expected:?}, got {actual:?}")]
    ServerIdMismatch {
        expected: ServerId,
        actual: ServerId,
    },
    #[error("CAS asset permanently rejected by server policy (HTTP 403)")]
    CasPolicyRejected,
    #[error("CAS asset permanently rejected as corrupt book (HTTP 422)")]
    CasCorruptBook,
    #[error("HTTP/WS transport failure: {detail}")]
    Transport { detail: String },
    #[error("remote server returned protocol error {code:?}")]
    RemoteProtocol { code: ErrorCode },
    #[error("workspace filesystem I/O failed during {stage}: {source}")]
    Io {
        stage: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("internal actor channel closed: {actor}")]
    ActorChannelClosed { actor: &'static str },
}

impl CatalogMappedError for ClientEngineError {
    fn error_code(&self) -> ErrorCode {
        match self {
            Self::Domain(err) => err.error_code(),
            Self::Container(err) => err.error_code(),
            Self::Protocol(err) => err.error_code(),
            Self::Config(err) => err.error_code(),
            Self::Db(err) => err.error_code(),
            Self::Telemetry(err) => err.error_code(),
            Self::PreWriteRejected { code, .. } | Self::RemoteProtocol { code } => *code,
            Self::WorkspaceNotBound => ErrorCode::RuntimeNotReady,
            Self::ServerIdMismatch { .. } => ErrorCode::TimelineDiverged,
            Self::CasPolicyRejected => ErrorCode::CasPolicyRejected,
            Self::CasCorruptBook => ErrorCode::CasCorruptBook,
            Self::Transport { .. }
            | Self::Io { .. }
            | Self::ActorChannelClosed { .. } => ErrorCode::CommonInternalServerError,
        }
    }
}
