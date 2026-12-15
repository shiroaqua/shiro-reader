//! Structured `thiserror` error types for `shiro-telemetry` mapped to `shiro-error-catalog`.

use shiro_domain::{DeviceId, UserId};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::ProtocolError;
use thiserror::Error;

/// Structured storage and boundary error for `ClientLsmStore` and `ServerLsmStore`.
#[derive(Debug, Error)]
pub enum TelemetryStoreError {
    #[error("fjall LSM engine error: {0}")]
    Fjall(#[from] fjall::Error),
    #[error("telemetry JSON codec error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("local telemetry sequence overflow")]
    LocalSeqOverflow,
    #[error("corrupted LSM entry in {keyspace}: {reason}")]
    CorruptedEntry { keyspace: &'static str, reason: String },
    #[error("telemetry record user mismatch: expected {expected:?}, got {actual:?}")]
    UserOwnershipMismatch { expected: UserId, actual: UserId },
    #[error("telemetry record device mismatch: expected {expected:?}, got {actual:?}")]
    DeviceOwnershipMismatch { expected: DeviceId, actual: DeviceId },
    #[error("invalid projected watermark combination in projection_meta")]
    InvalidProjectedWatermark,
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
}

impl CatalogMappedError for TelemetryStoreError {
    fn error_code(&self) -> ErrorCode {
        match self {
            Self::Fjall(_) | Self::LocalSeqOverflow => ErrorCode::CommonInternalServerError,
            Self::Json(_)
            | Self::CorruptedEntry { .. }
            | Self::UserOwnershipMismatch { .. }
            | Self::DeviceOwnershipMismatch { .. }
            | Self::InvalidProjectedWatermark => ErrorCode::PersistedDataCorrupted,
            Self::Protocol(err) => err.error_code(),
        }
    }
}
