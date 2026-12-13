//! Structured `thiserror` error hierarchy for `shiro-server` with Axum HTTP (`IntoResponse`) and
//! Control Plane WebSocket (`ServerWsFrame`) mapping contracts.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use shiro_book_container::ContainerIoError;
use shiro_crypto::CryptoError;
use shiro_domain::DomainError;
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{ConfigError, HttpErrorResponseDto, ProtocolError, ServerWsFrame};
use shiro_sqlite_models::DbError;
use shiro_telemetry::TelemetryStoreError;
use thiserror::Error;

/// Top-level structured error enum for `shiro-server`.
#[derive(Debug, Error)]
pub enum ServerError {
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Container(#[from] ContainerIoError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Telemetry(#[from] TelemetryStoreError),
    #[error("unauthorized: {detail}")]
    Unauthorized { detail: &'static str },
    #[error("bad request: {detail}")]
    BadRequest { detail: String },
    #[error("resource not found: {resource}")]
    NotFound { resource: &'static str },
    #[error("HTTP byte range not satisfiable")]
    RangeNotSatisfiable,
    #[error("CAS asset rejected by ingestion safety policy (403): {detail}")]
    CasPolicyRejected { detail: String },
    #[error("CAS asset failed structural/CRC validation (422): {detail}")]
    CasCorruptBook { detail: String },
    #[error("PDF sandbox task exceeded timeout (504)")]
    SandboxTimeout,
    #[error("PDF sandbox failure: {detail}")]
    SandboxFailure { detail: String },
    #[error("protocol hard rejection: {code:?}")]
    ProtocolRejection { code: ErrorCode },
    #[error("internal actor mailbox closed: {actor}")]
    ActorChannelClosed { actor: &'static str },
    #[error("server I/O error during {stage}: {source}")]
    Io {
        stage: &'static str,
        #[source]
        source: std::io::Error,
    },
}

impl ServerError {
    /// Maps this server error to its deterministic HTTP status code (`Unauthorized` -> 401,
    /// `BadRequest` -> 400, `CasPolicyRejected` -> 403, `NotFound` -> 404,
    /// `RangeNotSatisfiable` -> 416, `CasCorruptBook` -> 422, `SandboxTimeout` -> 504).
    #[must_use]
    pub fn http_status(&self) -> StatusCode {
        let _ = self;
        todo!()
    }

    /// Encodes this server error into a Control Plane [`ServerWsFrame`] protocol error frame.
    #[must_use]
    pub fn to_ws_protocol_error(&self, fatal: bool) -> ServerWsFrame {
        let _ = (self, fatal);
        todo!()
    }
}

impl CatalogMappedError for ServerError {
    fn error_code(&self) -> ErrorCode {
        let _ = self;
        todo!()
    }
}

impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        let status = self.http_status();
        let body = HttpErrorResponseDto {
            code: self.error_code(),
            message: self.to_string(),
        };
        (status, Json(body)).into_response()
    }
}
