#![cfg(test)]

use std::{collections::BTreeSet, io};
use shiro_domain::{DeviceId, UserId};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::ProtocolError;
use shiro_telemetry::{KS_RAW_STREAMS, TelemetryStoreError};
use uuid::Uuid;

fn uuid_n(n: u128) -> Uuid {
    Uuid::from_u128(0x0192_0000_0000_7000_8000_0000_0000_0000u128 | n)
}

fn variant_tag(err: &TelemetryStoreError) -> &'static str {
    match err {
        TelemetryStoreError::Fjall(_) => "Fjall",
        TelemetryStoreError::Json(_) => "Json",
        TelemetryStoreError::LocalSeqOverflow => "LocalSeqOverflow",
        TelemetryStoreError::CorruptedEntry { .. } => "CorruptedEntry",
        TelemetryStoreError::UserOwnershipMismatch { .. } => "UserOwnershipMismatch",
        TelemetryStoreError::DeviceOwnershipMismatch { .. } => "DeviceOwnershipMismatch",
        TelemetryStoreError::InvalidProjectedWatermark => "InvalidProjectedWatermark",
        TelemetryStoreError::Protocol(_) => "Protocol",
    }
}

#[test]
fn telemetry_store_error_all_eight_variants_map_to_expected_non_unknown_catalog_codes() {
    let u1 = UserId::from_uuid(uuid_n(1));
    let u2 = UserId::from_uuid(uuid_n(2));
    let d1 = DeviceId::from_uuid(uuid_n(11));
    let d2 = DeviceId::from_uuid(uuid_n(12));
    let json_err = serde_json::from_str::<serde_json::Value>("{").unwrap_err();

    let samples = vec![
        TelemetryStoreError::Fjall(fjall::Error::Io(io::Error::other("simulated disk fault"))),
        TelemetryStoreError::Json(json_err),
        TelemetryStoreError::LocalSeqOverflow,
        TelemetryStoreError::CorruptedEntry {
            keyspace: KS_RAW_STREAMS,
            reason: "corrupted entry payload".to_owned(),
        },
        TelemetryStoreError::UserOwnershipMismatch { expected: u1, actual: u2 },
        TelemetryStoreError::DeviceOwnershipMismatch { expected: d1, actual: d2 },
        TelemetryStoreError::InvalidProjectedWatermark,
        TelemetryStoreError::Protocol(ProtocolError::TelemetryUserMismatch {
            recorded: u2,
            bound: u1,
        }),
    ];

    let mut seen = BTreeSet::new();
    for err in &samples {
        let tag = variant_tag(err);
        assert!(seen.insert(tag), "duplicate TelemetryStoreError sample: {tag}");
        assert!(!err.to_string().is_empty());

        let code = err.error_code();
        assert!(
            ErrorCode::ALL.contains(&code),
            "TelemetryStoreError::{tag} returned unregistered ErrorCode {code:?}"
        );
        assert_ne!(
            code,
            ErrorCode::Unknown,
            "TelemetryStoreError::{tag} MUST NOT map to ErrorCode::Unknown"
        );
        assert_eq!(err.error_code(), code, "TelemetryStoreError::{tag} error_code must be deterministic");
        assert!(!code.key().is_empty());

        match err {
            TelemetryStoreError::CorruptedEntry { .. }
            | TelemetryStoreError::UserOwnershipMismatch { .. }
            | TelemetryStoreError::DeviceOwnershipMismatch { .. }
            | TelemetryStoreError::InvalidProjectedWatermark => {
                assert_eq!(
                    code,
                    ErrorCode::PersistedDataCorrupted,
                    "TelemetryStoreError::{tag} MUST map to ErrorCode::PersistedDataCorrupted"
                );
            }
            TelemetryStoreError::Protocol(inner) => {
                assert_eq!(code, inner.error_code());
                assert_eq!(code, ErrorCode::PersistedDataCorrupted);
            }
            TelemetryStoreError::Fjall(_)
            | TelemetryStoreError::Json(_)
            | TelemetryStoreError::LocalSeqOverflow => {}
        }
    }
    assert_eq!(seen.len(), 8, "all 8 TelemetryStoreError variants must be covered");

    // Verify Protocol delegation across a second distinct ProtocolError variant.
    let overflow_inner = ProtocolError::HlcOverflow;
    let overflow_expected = overflow_inner.error_code();
    assert_ne!(overflow_expected, ErrorCode::Unknown);
    assert_eq!(
        TelemetryStoreError::Protocol(overflow_inner).error_code(),
        overflow_expected
    );
}
