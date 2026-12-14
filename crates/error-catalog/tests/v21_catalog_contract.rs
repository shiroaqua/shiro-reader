use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use shiro_error_catalog::{AppLocale, CatalogMappedError, ErrorCode, PairedClientError};

const V21_NEW_CODES: &[(ErrorCode, u32, &str)] = &[
    (ErrorCode::ReservedNamePrefix, 4001, "sync.adjudication.reserved_name_prefix"),
    (ErrorCode::AssetNotInCas, 4002, "sync.adjudication.asset_not_in_cas"),
    (ErrorCode::EntityAlreadyExists, 4003, "sync.adjudication.entity_already_exists"),
    (ErrorCode::EntityNotFound, 4004, "sync.adjudication.entity_not_found"),
    (ErrorCode::CycleDetected, 4005, "sync.adjudication.cycle_detected"),
    (ErrorCode::BookPurged, 4006, "sync.adjudication.book_purged"),
    (ErrorCode::TagDeleted, 4007, "sync.adjudication.tag_deleted"),
    (ErrorCode::TagRuleViolation, 4008, "sync.adjudication.tag_rule_violation"),
    (ErrorCode::ClockDriftPaused, 4101, "sync.protocol.clock_drift_paused"),
    (ErrorCode::TimelineDiverged, 4102, "sync.protocol.timeline_diverged"),
    (ErrorCode::SubscribeBudgetExceeded, 4103, "sync.protocol.subscribe_budget_exceeded"),
    (ErrorCode::DeviceFenced, 4104, "sync.protocol.device_fenced"),
    (ErrorCode::CasCorruptBook, 4105, "cas.corrupt_book"),
    (ErrorCode::CasPolicyRejected, 4106, "cas.policy_rejected"),
    (ErrorCode::SandboxTimeout, 4107, "cas.sandbox_timeout"),
    (ErrorCode::WalCheckpointBusy, 4108, "storage.wal_checkpoint_busy"),
    (ErrorCode::PersistedDataCorrupted, 4109, "storage.persisted_data_corrupted"),
];

#[test]
fn all_114_codes_and_keys_are_unique_bilingual_and_roundtrip_via_serde_json() {
    assert_eq!(ErrorCode::ALL.len(), 114);

    let mut codes = BTreeSet::new();
    let mut keys = BTreeSet::new();

    for &variant in ErrorCode::ALL {
        let entry = variant.entry();
        assert_eq!(entry.code, variant.code());
        assert_eq!(entry.key, variant.key());

        assert!(
            codes.insert(variant.code()),
            "duplicate numeric code: {}",
            variant.code()
        );
        assert!(
            keys.insert(variant.key()),
            "duplicate dotted key: {}",
            variant.key()
        );

        assert_eq!(ErrorCode::from_code(variant.code()), Some(variant));
        assert_eq!(ErrorCode::from_key(variant.key()), Some(variant));

        // Dotted-key format contract: lowercase dotted segments without whitespace.
        assert!(
            variant.key().contains('.'),
            "key must be dot-separated: {}",
            variant.key()
        );
        assert!(
            variant.key().split('.').all(|seg| {
                !seg.is_empty()
                    && seg
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            }),
            "non-canonical dotted key format: {}",
            variant.key()
        );

        // Non-empty bilingual localized messages (zh + en).
        let zh = variant.localize(AppLocale::Zh);
        let en = variant.localize(AppLocale::En);
        assert_eq!(zh, entry.zh);
        assert_eq!(en, entry.en);
        assert!(
            !zh.trim().is_empty(),
            "empty zh message for {}",
            variant.key()
        );
        assert!(
            !en.trim().is_empty(),
            "empty en message for {}",
            variant.key()
        );

        // Wire-protocol serde contract: exact dotted key string roundtrip.
        let json = serde_json::to_string(&variant).expect("ErrorCode must serialize");
        assert_eq!(
            json,
            serde_json::to_string(variant.key()).expect("str json")
        );
        let decoded: ErrorCode =
            serde_json::from_str(&json).expect("ErrorCode must deserialize from its dotted key");
        assert_eq!(decoded, variant);
    }
}

#[test]
fn v21_17_new_error_codes_match_exact_numeric_and_dotted_keys() {
    assert_eq!(V21_NEW_CODES.len(), 17);

    let mut expected_range_codes = BTreeSet::new();
    for &(variant, num, key) in V21_NEW_CODES {
        assert_eq!(variant.code(), num);
        assert_eq!(variant.key(), key);
        assert_eq!(ErrorCode::from_code(num), Some(variant));
        assert_eq!(ErrorCode::from_key(key), Some(variant));
        assert!(expected_range_codes.insert(num));

        let encoded = serde_json::to_string(&variant).expect("v21 ErrorCode must serialize");
        assert_eq!(encoded, format!("\"{key}\""));
        let decoded: ErrorCode =
            serde_json::from_str(&encoded).expect("v21 ErrorCode must deserialize");
        assert_eq!(decoded, variant);
    }

    // Ensure the reserved v21 block (4001..=4199) contains exactly these 17 canonical codes.
    let actual_range_codes: BTreeSet<u32> = ErrorCode::ALL
        .iter()
        .map(|code| code.code())
        .filter(|&num| (4001..=4199).contains(&num))
        .collect();
    assert_eq!(actual_range_codes, expected_range_codes);

    for unassigned in [4000_u32, 4009, 4100, 4110, 4199] {
        assert_eq!(ErrorCode::from_code(unassigned), None);
    }
}

#[test]
fn unknown_and_non_canonical_keys_are_hard_rejected_by_serde() {
    let invalid_keys = [
        "",
        " ",
        "sync.adjudication.asset_header_mismatch",
        "sync.protocol.unknown_code",
        "SYNC.ADJUDICATION.ASSET_NOT_IN_CAS",
        "sync.adjudication.AssetNotInCas",
        "AssetNotInCas",
        "4002",
        "4001",
        "sync.protocol.timeline_diverged ",
        " sync.protocol.timeline_diverged",
        "cas.corrupt_book\n",
        "common.unknown",
    ];

    for bad in invalid_keys {
        assert_eq!(ErrorCode::from_key(bad), None);
        let raw = serde_json::to_string(bad).expect("json string");
        let res: Result<ErrorCode, _> = serde_json::from_str(&raw);
        assert!(
            res.is_err(),
            "key {bad:?} must not silently fall back to ErrorCode::Unknown"
        );
    }

    for invalid_json in [
        "4002",
        "4001",
        "9999",
        "null",
        "true",
        "false",
        "{}",
        "[]",
        r#"{"code":"cas.corrupt_book"}"#,
    ] {
        let res: Result<ErrorCode, _> = serde_json::from_str(invalid_json);
        assert!(
            res.is_err(),
            "non-string JSON token {invalid_json} must be rejected"
        );
    }

    // Unknown itself is only reachable via its explicit canonical key.
    assert_eq!(ErrorCode::Unknown.code(), 9999);
    assert_eq!(ErrorCode::Unknown.key(), "common.unknown_error");
    assert_eq!(
        serde_json::from_str::<ErrorCode>("\"common.unknown_error\"")
            .expect("canonical unknown key must deserialize"),
        ErrorCode::Unknown
    );
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WireEnvelope {
    code: ErrorCode,
    detail: String,
}

#[derive(Debug)]
struct SampleMappedError(ErrorCode);

impl fmt::Display for SampleMappedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.key())
    }
}

impl std::error::Error for SampleMappedError {}

impl CatalogMappedError for SampleMappedError {
    fn error_code(&self) -> ErrorCode {
        self.0
    }
}

#[test]
fn wire_envelope_paired_error_and_catalog_mapped_trait_share_single_key_source() {
    let envelope = WireEnvelope {
        code: ErrorCode::TimelineDiverged,
        detail: "prefix anchor mismatch".to_owned(),
    };
    let json = serde_json::to_string(&envelope).expect("envelope must serialize");
    assert!(json.contains("\"code\":\"sync.protocol.timeline_diverged\""));
    let decoded: WireEnvelope = serde_json::from_str(&json).expect("envelope must deserialize");
    assert_eq!(decoded, envelope);

    let bad_envelope =
        r#"{"code":"sync.adjudication.asset_header_mismatch","detail":"non-canonical"}"#;
    assert!(serde_json::from_str::<WireEnvelope>(bad_envelope).is_err());

    let mapped = SampleMappedError(ErrorCode::AssetNotInCas);
    assert_eq!(mapped.error_code(), ErrorCode::AssetNotInCas);

    for locale in [AppLocale::Zh, AppLocale::En] {
        let paired = PairedClientError::new(
            ErrorCode::PersistedDataCorrupted,
            locale,
            "op-v21-test",
            Some("book-1".to_owned()),
        );
        assert_eq!(paired.command.code, 4109);
        assert_eq!(paired.command.key, "storage.persisted_data_corrupted");
        assert_eq!(paired.event.code, paired.command.code);
        assert_eq!(paired.event.key, paired.command.key);
        assert_eq!(paired.event.error_id, paired.command.error_id);
        assert_eq!(
            paired.event.message,
            ErrorCode::PersistedDataCorrupted.localize(locale)
        );
    }
}
