//! Structured protocol and Tier P-1 configuration validation errors.

use std::time::Duration;

use shiro_domain::UserId;
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("positive duration parameter must be strictly greater than zero")]
    ZeroPositiveDuration,
    #[error("invalid duration range: min ({min:?}) > max ({max:?})")]
    InvalidDurationRange { min: Duration, max: Duration },
    #[error("WS inbound idle timeout ({timeout:?}) must be strictly greater than max keepalive upper bound ({required_gt:?})")]
    WsTimeoutTooShort { timeout: Duration, required_gt: Duration },
    #[error("relational batch chunk size must be >= 1")]
    ZeroBatchChunkSize,
    #[error("DB max bind params must be >= 1")]
    ZeroDbMaxBindParams,
    #[error("relational batch chunk size * max_cols_per_model overflowed usize")]
    BatchBindParamsOverflow,
    #[error("batch bind params ({total_params}) exceed DB_MAX_BIND_PARAMS ({db_max})")]
    BatchExceedsBindParams { total_params: usize, db_max: usize },
    #[error("MAX_UNACKED_EVER_SENT must be >= 1")]
    ZeroMaxUnacked,
    #[error("SANDBOX_ROTATION_QUOTA must be >= 1")]
    ZeroSandboxQuota,
}

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("HLC wall_ms overflow during logical carry")]
    HlcOverflow,
    #[error("invalid big-endian HLC bytes length: expected 26, got {actual}")]
    InvalidHlcBytes { actual: usize },
    #[error("invalid timezone offset minutes {0}: expected -840..=840")]
    InvalidTzOffset(i16),
    #[error("invalid UUID string: {0}")]
    InvalidUuid(String),
    #[error("failed to serialize canonical command envelope: {0}")]
    EnvelopeEncode(#[from] serde_json::Error),
    #[error("telemetry record belongs to user {recorded:?}, but bound workspace user is {bound:?}")]
    TelemetryUserMismatch { recorded: UserId, bound: UserId },
}

impl CatalogMappedError for ConfigError {
    fn error_code(&self) -> ErrorCode {
        match self {
            Self::ZeroPositiveDuration
            | Self::InvalidDurationRange { .. }
            | Self::WsTimeoutTooShort { .. }
            | Self::ZeroBatchChunkSize
            | Self::ZeroDbMaxBindParams
            | Self::BatchBindParamsOverflow
            | Self::BatchExceedsBindParams { .. }
            | Self::ZeroMaxUnacked
            | Self::ZeroSandboxQuota => ErrorCode::ConfigInvalid,
        }
    }
}

impl CatalogMappedError for ProtocolError {
    fn error_code(&self) -> ErrorCode {
        match self {
            Self::HlcOverflow => ErrorCode::ClockDriftPaused,
            Self::InvalidHlcBytes { .. }
            | Self::InvalidTzOffset(_)
            | Self::InvalidUuid(_)
            | Self::TelemetryUserMismatch { .. } => ErrorCode::PersistedDataCorrupted,
            Self::EnvelopeEncode(_) => ErrorCode::CommonInternalServerError,
        }
    }
}
