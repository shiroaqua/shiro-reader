#![cfg(test)]

mod common;

use std::io;

use common::server_id;
use shiro_book_container::ContainerIoError;
use shiro_client_engine::{ClientEngineError, DbError, TelemetryStoreError};
use shiro_domain::DomainError;
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{ConfigError, ProtocolError};
use shiro_sqlite_models::PersistedScalarError;

/// Exhaustive compile-time witness ensuring every single `ClientEngineError` variant
/// (all 15 variants) is exercised by this catalog contract suite.
fn variant_tag(err: &ClientEngineError) -> &'static str {
    match err {
        ClientEngineError::Domain(_) => "Domain",
        ClientEngineError::Container(_) => "Container",
        ClientEngineError::Protocol(_) => "Protocol",
        ClientEngineError::Config(_) => "Config",
        ClientEngineError::Db(_) => "Db",
        ClientEngineError::Telemetry(_) => "Telemetry",
        ClientEngineError::PreWriteRejected { .. } => "PreWriteRejected",
        ClientEngineError::WorkspaceNotBound => "WorkspaceNotBound",
        ClientEngineError::ServerIdMismatch { .. } => "ServerIdMismatch",
        ClientEngineError::CasPolicyRejected => "CasPolicyRejected",
        ClientEngineError::CasCorruptBook => "CasCorruptBook",
        ClientEngineError::Transport { .. } => "Transport",
        ClientEngineError::RemoteProtocol { .. } => "RemoteProtocol",
        ClientEngineError::Io { .. } => "Io",
        ClientEngineError::ActorChannelClosed { .. } => "ActorChannelClosed",
    }
}

#[test]
fn client_engine_error_exact_and_passthrough_error_codes() {
    // Direct exact mappings: PreWriteRejected, CasPolicyRejected, CasCorruptBook, RemoteProtocol.
    for expected in [
        ErrorCode::EntityAlreadyExists,
        ErrorCode::EntityNotFound,
        ErrorCode::CycleDetected,
        ErrorCode::ReservedNamePrefix,
        ErrorCode::AssetNotInCas,
        ErrorCode::BookTitleConflict,
        ErrorCode::GroupSiblingNameConflict,
        ErrorCode::TagSiblingNameConflict,
    ] {
        let err = ClientEngineError::PreWriteRejected {
            code: expected,
            detail: format!("rejected: {}", expected.key()),
        };
        assert_eq!(variant_tag(&err), "PreWriteRejected");
        assert_eq!(err.error_code(), expected);
    }

    assert_eq!(
        ClientEngineError::CasPolicyRejected.error_code(),
        ErrorCode::CasPolicyRejected
    );
    assert_eq!(
        ClientEngineError::CasCorruptBook.error_code(),
        ErrorCode::CasCorruptBook
    );

    for expected in [
        ErrorCode::ClockDriftPaused,
        ErrorCode::TimelineDiverged,
        ErrorCode::SubscribeBudgetExceeded,
        ErrorCode::DeviceFenced,
    ] {
        let err = ClientEngineError::RemoteProtocol { code: expected };
        assert_eq!(variant_tag(&err), "RemoteProtocol");
        assert_eq!(err.error_code(), expected);
    }

    // Transparent pass-through variants: Domain, Container, Protocol, Config, Db, Telemetry.
    let domain_inner = DomainError::ReservedNamePrefix;
    let domain_expected = domain_inner.error_code();
    assert_eq!(domain_expected, ErrorCode::ReservedNamePrefix);
    assert_eq!(
        ClientEngineError::Domain(domain_inner).error_code(),
        domain_expected
    );

    let container_inner = ContainerIoError::HashMismatch;
    let container_expected = container_inner.error_code();
    assert_ne!(container_expected, ErrorCode::Unknown);
    assert_eq!(
        ClientEngineError::Container(container_inner).error_code(),
        container_expected
    );

    let protocol_inner = ProtocolError::InvalidHlcBytes { actual: 12 };
    let protocol_expected = protocol_inner.error_code();
    assert_ne!(protocol_expected, ErrorCode::Unknown);
    assert_eq!(
        ClientEngineError::Protocol(protocol_inner).error_code(),
        protocol_expected
    );

    let config_inner = ConfigError::ZeroBatchChunkSize;
    let config_expected = config_inner.error_code();
    assert_ne!(config_expected, ErrorCode::Unknown);
    assert_eq!(
        ClientEngineError::Config(config_inner).error_code(),
        config_expected
    );

    let db_busy = DbError::WalCheckpointBusy {
        busy: 1,
        log_frames: 4,
        checkpointed_frames: 0,
    };
    let db_busy_expected = db_busy.error_code();
    assert_eq!(db_busy_expected, ErrorCode::WalCheckpointBusy);
    assert_eq!(ClientEngineError::Db(db_busy).error_code(), db_busy_expected);

    let db_corrupt = DbError::PersistedScalar(PersistedScalarError::InvalidBookType {
        found: "mobi".to_owned(),
    });
    let db_corrupt_expected = db_corrupt.error_code();
    assert_eq!(db_corrupt_expected, ErrorCode::PersistedDataCorrupted);
    assert_eq!(
        ClientEngineError::Db(db_corrupt).error_code(),
        db_corrupt_expected
    );

    let db_ro = DbError::ReadOnlyViolation;
    let db_ro_expected = db_ro.error_code();
    assert_ne!(db_ro_expected, ErrorCode::Unknown);
    assert_eq!(ClientEngineError::Db(db_ro).error_code(), db_ro_expected);

    let tel_inner = TelemetryStoreError::InvalidProjectedWatermark;
    let tel_expected = tel_inner.error_code();
    assert_eq!(tel_expected, ErrorCode::PersistedDataCorrupted);
    assert_eq!(
        ClientEngineError::Telemetry(tel_inner).error_code(),
        tel_expected
    );
}

#[test]
fn client_engine_error_all_15_variants_map_to_non_unknown_catalog_codes() {
    let samples: Vec<ClientEngineError> = vec![
        ClientEngineError::Domain(DomainError::InvalidBookTitle),
        ClientEngineError::Container(ContainerIoError::OutOfBoundsSeek),
        ClientEngineError::Protocol(ProtocolError::HlcOverflow),
        ClientEngineError::Config(ConfigError::ZeroPositiveDuration),
        ClientEngineError::Db(DbError::DriverChannelClosed),
        ClientEngineError::Telemetry(TelemetryStoreError::CorruptedEntry {
            keyspace: "ks_raw_streams",
            reason: "corrupt json".to_owned(),
        }),
        ClientEngineError::PreWriteRejected {
            code: ErrorCode::BookPurged,
            detail: "book purged".to_owned(),
        },
        ClientEngineError::WorkspaceNotBound,
        ClientEngineError::ServerIdMismatch {
            expected: server_id(1),
            actual: server_id(2),
        },
        ClientEngineError::CasPolicyRejected,
        ClientEngineError::CasCorruptBook,
        ClientEngineError::Transport {
            detail: "connection reset".to_owned(),
        },
        ClientEngineError::RemoteProtocol {
            code: ErrorCode::DeviceFenced,
        },
        ClientEngineError::Io {
            stage: "upgrade_rename",
            source: io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
        },
        ClientEngineError::ActorChannelClosed {
            actor: "library_scheduler",
        },
    ];

    let mut seen_tags = std::collections::BTreeSet::new();
    for err in &samples {
        let tag = variant_tag(err);
        assert!(seen_tags.insert(tag), "duplicate sample for variant {tag}");
        let code = err.error_code();
        assert_ne!(
            code,
            ErrorCode::Unknown,
            "ClientEngineError::{tag} must not fall back to ErrorCode::Unknown"
        );
        assert_eq!(
            code,
            err.error_code(),
            "ClientEngineError::{tag} error_code must be deterministic"
        );
        assert!(!code.key().is_empty());
    }
    assert_eq!(
        seen_tags.len(),
        15,
        "all 15 ClientEngineError variants must be covered"
    );
}
