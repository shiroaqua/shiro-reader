//! Structured I/O and format verification errors for `.book` container operations.

use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use thiserror::Error;

/// Structured errors returned by `.book` container header verification, bounded reads, and CAS staging.
#[derive(Debug, Error)]
pub enum ContainerIoError {
    #[error("container header truncated: expected at least {expected} bytes, got {actual}")]
    HeaderTruncated { expected: usize, actual: usize },
    #[error("unsupported container header version: {found:#04x}")]
    UnsupportedVersion { found: u8 },
    #[error("unsupported container book type byte: {found:#04x}")]
    UnsupportedBookType { found: u8 },
    #[error("container length mismatch: header declares {declared}, file len is {actual}")]
    LengthMismatch { declared: u64, actual: u64 },
    #[error("container header-bound hash mismatch")]
    HashMismatch,
    #[error("seek or read offset out of bounded container payload range")]
    OutOfBoundsSeek,
    #[error("container payload size exceeds SQLite signed integer limit: {0}")]
    PayloadSizeOutOfRange(u64),
    #[error("filesystem I/O failed during {stage}: {source}")]
    Io {
        stage: &'static str,
        #[source]
        source: std::io::Error,
    },
}

impl CatalogMappedError for ContainerIoError {
    fn error_code(&self) -> ErrorCode {
        match self {
            Self::HeaderTruncated { .. }
            | Self::UnsupportedVersion { .. }
            | Self::UnsupportedBookType { .. }
            | Self::LengthMismatch { .. }
            | Self::HashMismatch
            | Self::PayloadSizeOutOfRange(_) => ErrorCode::CasCorruptBook,
            Self::OutOfBoundsSeek => ErrorCode::BookFileRangeNotSatisfiable,
            Self::Io { source, .. } => {
                if source.kind() == std::io::ErrorKind::NotFound {
                    ErrorCode::BookFileNotFound
                } else {
                    ErrorCode::CommonInternalServerError
                }
            }
        }
    }
}
