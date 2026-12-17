//! Structured protocol and Tier P-1 configuration validation errors.

use std::time::Duration;

use domain::UserId;
use error_catalog::{CatalogMappedError, ErrorCode};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("positive duration parameter must be strictly greater than zero")]
    ZeroPositiveDuration,
    #[error("invalid duration range: min ({min:?}) > max ({max:?})")]
    InvalidDurationRange { min: Duration, max: Duration },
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
