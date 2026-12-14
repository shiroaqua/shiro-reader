#![cfg(test)]

use std::collections::BTreeSet;
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_sqlite_models::{DbError, PersistedScalarError};

fn persisted_scalar_variant_tag(err: &PersistedScalarError) -> &'static str {
    match err {
        PersistedScalarError::InvalidContentHashLen { .. } => "InvalidContentHashLen",
        PersistedScalarError::InvalidChainHashLen { .. } => "InvalidChainHashLen",
        PersistedScalarError::InvalidHlcLen { .. } => "InvalidHlcLen",
        PersistedScalarError::InvalidBookType { .. } => "InvalidBookType",
        PersistedScalarError::InvalidDepKind { .. } => "InvalidDepKind",
        PersistedScalarError::InvalidOutboxStatusTag { .. } => "InvalidOutboxStatusTag",
        PersistedScalarError::InvalidTombstoneKind { .. } => "InvalidTombstoneKind",
        PersistedScalarError::IntegerOutOfBounds { .. } => "IntegerOutOfBounds",
        PersistedScalarError::InvalidJsonPayload { .. } => "InvalidJsonPayload",
        PersistedScalarError::InvalidCanonicalEnvelope { .. } => "InvalidCanonicalEnvelope",
        PersistedScalarError::InvalidDomainValue { .. } => "InvalidDomainValue",
    }
}

#[test]
fn persisted_scalar_error_all_eleven_variants_map_to_persisted_data_corrupted() {
    let json_err = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
    let samples = vec![
        PersistedScalarError::InvalidContentHashLen { expected: 32, actual: 16 },
        PersistedScalarError::InvalidChainHashLen { expected: 32, actual: 16 },
        PersistedScalarError::InvalidHlcLen { expected: 26, actual: 25 },
        PersistedScalarError::InvalidBookType { found: "MOBI".to_owned() },
        PersistedScalarError::InvalidDepKind { found: "soft".to_owned() },
        PersistedScalarError::InvalidOutboxStatusTag { found: "ghost".to_owned() },
        PersistedScalarError::InvalidTombstoneKind { found: "ghost".to_owned() },
        PersistedScalarError::IntegerOutOfBounds { column: "file_size", value: -1 },
        PersistedScalarError::InvalidJsonPayload { column: "authors", source: json_err },
        PersistedScalarError::InvalidCanonicalEnvelope { reason: "corrupt payload".to_owned() },
        PersistedScalarError::InvalidDomainValue { column: "authors", reason: "empty author".to_owned() },
    ];

    let mut seen = BTreeSet::new();
    for err in samples {
        let tag = persisted_scalar_variant_tag(&err);
        assert!(seen.insert(tag), "duplicate PersistedScalarError sample: {tag}");
        assert!(!err.to_string().is_empty());
        assert_eq!(
            err.error_code(),
            ErrorCode::PersistedDataCorrupted,
            "PersistedScalarError::{tag} MUST map to ErrorCode::PersistedDataCorrupted"
        );
        let wrapped = DbError::PersistedScalar(err);
        assert_eq!(
            wrapped.error_code(),
            ErrorCode::PersistedDataCorrupted,
            "DbError::PersistedScalar({tag}) MUST delegate to ErrorCode::PersistedDataCorrupted"
        );
    }
    assert_eq!(seen.len(), 11, "all 11 PersistedScalarError variants must be exercised");
}

#[test]
fn db_error_variants_map_to_deterministic_registered_non_unknown_catalog_codes() {
    let busy = DbError::WalCheckpointBusy {
        busy: 1,
        log_frames: 12,
        checkpointed_frames: 4,
    };
    assert_eq!(busy.error_code(), ErrorCode::WalCheckpointBusy);
    assert_eq!(busy.error_code(), ErrorCode::WalCheckpointBusy);

    let persisted = DbError::PersistedScalar(PersistedScalarError::IntegerOutOfBounds {
        column: "page_count",
        value: -7,
    });
    assert_eq!(persisted.error_code(), ErrorCode::PersistedDataCorrupted);

    let infra_errors: [(&str, DbError); 4] = [
        ("ReadOnlyViolation", DbError::ReadOnlyViolation),
        (
            "MigrationFailed",
            DbError::MigrationFailed {
                name: "client_0001_initial",
                reason: "ddl failure".to_owned(),
            },
        ),
        ("DriverChannelClosed", DbError::DriverChannelClosed),
        (
            "Toasty",
            DbError::Toasty(toasty::Error::read_only_transaction("simulated ro violation")),
        ),
    ];

    for (label, err) in infra_errors {
        assert!(!err.to_string().is_empty());
        let code = err.error_code();
        assert!(
            ErrorCode::ALL.contains(&code),
            "DbError::{label} returned unregistered ErrorCode {code:?}"
        );
        assert_ne!(
            code,
            ErrorCode::Unknown,
            "DbError::{label} MUST NOT fall back to ErrorCode::Unknown"
        );
        assert_eq!(
            err.error_code(),
            code,
            "DbError::{label} error_code() MUST be deterministic"
        );
        assert!(!code.key().is_empty());
    }
}
