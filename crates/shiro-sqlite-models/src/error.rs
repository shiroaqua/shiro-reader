//! Structured error types for `shiro-sqlite-models`.

use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use thiserror::Error;

/// Structured corruption errors produced when decoding persisted `Db*` scalars
/// back into constrained domain or protocol types.
#[derive(Debug, Error)]
pub enum PersistedScalarError {
    #[error("corrupted persisted content hash length: expected {expected} bytes, got {actual}")]
    InvalidContentHashLen { expected: usize, actual: usize },
    #[error("corrupted persisted chain hash length: expected {expected} bytes, got {actual}")]
    InvalidChainHashLen { expected: usize, actual: usize },
    #[error("corrupted persisted HLC length: expected {expected} bytes, got {actual}")]
    InvalidHlcLen { expected: usize, actual: usize },
    #[error("corrupted persisted book type label: {found}")]
    InvalidBookType { found: String },
    #[error("corrupted persisted dep kind label: {found}")]
    InvalidDepKind { found: String },
    #[error("corrupted persisted outbox status tag: {found}")]
    InvalidOutboxStatusTag { found: String },
    #[error("corrupted persisted tombstone kind tag: {found}")]
    InvalidTombstoneKind { found: String },
    #[error("corrupted persisted integer out of bounds for {column}: {value}")]
    IntegerOutOfBounds { column: &'static str, value: i64 },
    #[error("corrupted persisted JSON payload in {column}: {source}")]
    InvalidJsonPayload {
        column: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("corrupted persisted canonical envelope: {reason}")]
    InvalidCanonicalEnvelope { reason: String },
    #[error("corrupted persisted domain scalar in {column}: {reason}")]
    InvalidDomainValue { column: &'static str, reason: String },
}

/// Infrastructure and persistence errors for the SQLite / Toasty relational layer.
#[derive(Debug, Error)]
pub enum DbError {
    #[error(transparent)]
    PersistedScalar(#[from] PersistedScalarError),
    #[error("SQLite driver error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Toasty ORM error: {0}")]
    Toasty(#[from] toasty::Error),
    #[error("write operation rejected on read-only SQLite connection")]
    ReadOnlyViolation,
    #[error(
        "WAL checkpoint remained busy: busy={busy}, log_frames={log_frames}, checkpointed_frames={checkpointed_frames}"
    )]
    WalCheckpointBusy {
        busy: i64,
        log_frames: i64,
        checkpointed_frames: i64,
    },
    #[error("Tier 2 SQL migration {name} failed: {reason}")]
    MigrationFailed { name: &'static str, reason: String },
    #[error("SQLite dedicated worker channel closed unexpectedly")]
    DriverChannelClosed,
}

impl CatalogMappedError for PersistedScalarError {
    fn error_code(&self) -> ErrorCode {
        let _ = self;
        todo!()
    }
}

impl CatalogMappedError for DbError {
    fn error_code(&self) -> ErrorCode {
        let _ = self;
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_scalar_error_converts_into_db_error() {
        let scalar_err = PersistedScalarError::InvalidContentHashLen {
            expected: 32,
            actual: 16,
        };
        let db_err: DbError = scalar_err.into();
        assert!(matches!(
            db_err,
            DbError::PersistedScalar(PersistedScalarError::InvalidContentHashLen {
                expected: 32,
                actual: 16
            })
        ));
        assert!(db_err.to_string().contains("expected 32 bytes, got 16"));
    }

    #[test]
    fn db_error_implements_catalog_mapped_error_bound() {
        fn assert_catalog_mapped<E: CatalogMappedError>() {}
        assert_catalog_mapped::<PersistedScalarError>();
        assert_catalog_mapped::<DbError>();
    }
}
