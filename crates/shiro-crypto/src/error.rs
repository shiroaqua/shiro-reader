//! Structured cryptographic errors mapped to `shiro-error-catalog`.

use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use thiserror::Error;

/// Structured errors returned by cryptographic primitives in `shiro-crypto`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CryptoError {
    /// JWT key material does not meet the minimum required byte length.
    #[error("JWT key length is too short: expected at least {min} bytes, got {actual}")]
    InvalidKeyLength { min: usize, actual: usize },
    /// Stored password hash is not a valid Argon2id PHC string.
    #[error("invalid Argon2id PHC password hash format")]
    InvalidPasswordHashFormat,
    /// Password hashing failed inside the Argon2id backend.
    #[error("password hashing failed: {reason}")]
    PasswordHashFailed { reason: String },
    /// Supplied password did not match the stored Argon2id hash.
    #[error("password verification failed")]
    PasswordVerificationFailed,
    /// Access JWT signing failed.
    #[error("JWT signing failed: {reason}")]
    JwtSignFailed { reason: String },
    /// Access JWT is malformed or signature verification failed.
    #[error("JWT token is invalid or signature verification failed")]
    JwtInvalid,
    /// Access JWT has passed its expiration timestamp.
    #[error("JWT token has expired")]
    JwtExpired,
}

impl CatalogMappedError for CryptoError {
    fn error_code(&self) -> ErrorCode {
        match self {
            Self::InvalidKeyLength { .. } => ErrorCode::ConfigInvalid,
            Self::InvalidPasswordHashFormat => ErrorCode::PersistedDataCorrupted,
            Self::PasswordHashFailed { .. } => ErrorCode::CommonInternalServerError,
            Self::PasswordVerificationFailed => ErrorCode::CommonInternalServerError,
            Self::JwtSignFailed { .. } => ErrorCode::CommonInternalServerError,
            Self::JwtInvalid => ErrorCode::CommonInternalServerError,
            Self::JwtExpired => ErrorCode::CommonInternalServerError,
        }
    }
}
