//! Contract tests for 32-byte `ContentHash` / `ChainHash` lowercase hex codecs,
//! server `<xx>` shard prefixes, strict Serde rejection, and exhaustive `DomainError`
//! to `ErrorCode` catalog mapping (`§1.3.2`, `§1.3.4`, `Rule G-3`, `Rule G-5`, `附录 B.1`).

use shiro_domain::{ChainHash, ContentHash, DomainError};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};

#[test]
fn content_hash_and_chain_hash_asymmetric_hex_shard_prefix_and_serde_roundtrip() {
    let seq_bytes: [u8; 32] = std::array::from_fn(|i| i as u8);
    let expected_seq_hex = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    let mut mixed_bytes = seq_bytes;
    mixed_bytes[0] = 0xab;
    mixed_bytes[1] = 0xcd;
    mixed_bytes[2] = 0xef;
    let expected_mixed_hex = "abcdef030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    for (bytes, expected_hex, expected_shard) in [
        (seq_bytes, expected_seq_hex, "00"),
        (mixed_bytes, expected_mixed_hex, "ab"),
    ] {
        let ch = ContentHash::from_bytes(bytes);
        let ch_hex = ch.to_hex();
        assert_eq!(ch_hex.len(), 64);
        assert_eq!(ch_hex, expected_hex);
        assert_eq!(ch.shard_prefix(), expected_shard);
        assert_eq!(ContentHash::parse_hex(&ch_hex), Ok(ch));

        let ch_json = serde_json::to_string(&ch).expect("serialize ContentHash");
        assert_eq!(ch_json, format!("\"{expected_hex}\""));
        assert_eq!(serde_json::from_str::<ContentHash>(&ch_json).expect("deserialize ContentHash"), ch);

        let chain = ChainHash::from_bytes(bytes);
        let chain_hex = chain.to_hex();
        assert_eq!(chain_hex.len(), 64);
        assert_eq!(chain_hex, expected_hex);
        assert_eq!(ChainHash::parse_hex(&chain_hex), Ok(chain));

        let chain_json = serde_json::to_string(&chain).expect("serialize ChainHash");
        assert_eq!(chain_json, format!("\"{expected_hex}\""));
        assert_eq!(serde_json::from_str::<ChainHash>(&chain_json).expect("deserialize ChainHash"), chain);
    }

    let valid = expected_mixed_hex;
    let mut single_upper = valid.to_owned();
    single_upper.replace_range(0..1, "A");
    let mut non_hex = valid.to_owned();
    non_hex.replace_range(63..64, "g");

    let bad_hex_inputs = [
        String::new(),
        valid[..63].to_owned(),
        format!("{valid}0"),
        valid.to_ascii_uppercase(),
        single_upper,
        non_hex,
        format!(" {valid}"),
        format!("{valid} "),
        format!("\t{valid}\n"),
    ];

    for bad in bad_hex_inputs {
        assert_eq!(ContentHash::parse_hex(&bad), Err(DomainError::InvalidHashFormat), "bad={bad:?}");
        assert_eq!(ChainHash::parse_hex(&bad), Err(DomainError::InvalidHashFormat), "bad={bad:?}");

        let bad_json = serde_json::to_string(&bad).expect("encode bad hex string");
        assert!(serde_json::from_str::<ContentHash>(&bad_json).is_err(), "bad={bad:?}");
        assert!(serde_json::from_str::<ChainHash>(&bad_json).is_err(), "bad={bad:?}");
    }

    for non_str_token in ["123", "null", "true", "[]", "{}"] {
        assert!(serde_json::from_str::<ContentHash>(non_str_token).is_err());
        assert!(serde_json::from_str::<ChainHash>(non_str_token).is_err());
    }
}

fn verify_domain_error_mapping(err: &DomainError) {
    let code = err.error_code();
    assert!(ErrorCode::ALL.contains(&code), "unregistered code {code:?} for {err:?}");
    assert_ne!(code, ErrorCode::Unknown, "DomainError::{err:?} must not fall back to Unknown");
    match err {
        DomainError::ReservedNamePrefix => assert_eq!(code, ErrorCode::ReservedNamePrefix),
        DomainError::InvalidHashFormat => assert_eq!(code, ErrorCode::BookFileInvalidHashFormat),
        DomainError::TagRuleViolation => assert_eq!(code, ErrorCode::TagRuleViolation),
        DomainError::InvalidTagColor => assert_eq!(code, ErrorCode::TagInvalidColor),
        DomainError::InvalidTagRegex(_) => assert_eq!(code, ErrorCode::TagInvalidValueRegex),
        DomainError::InvalidBookTitle => {
            assert!(matches!(code, ErrorCode::BookInvalidTitleFormat | ErrorCode::BookMissingTitle));
        }
        DomainError::InvalidGroupName => {
            assert!(matches!(code, ErrorCode::GroupInvalidNameFormat | ErrorCode::GroupMissingName));
        }
        DomainError::InvalidTagName => {
            assert!(matches!(code, ErrorCode::TagInvalidNameFormat | ErrorCode::TagMissingName));
        }
        DomainError::InvalidTagValue => {
            assert!(matches!(
                code,
                ErrorCode::TagValueRequired
                    | ErrorCode::TagValueNotAllowed
                    | ErrorCode::TagValueRegexMismatch
                    | ErrorCode::TagRuleViolation
            ));
        }
        DomainError::UnsupportedBookTypeByte(_) | DomainError::UnsupportedBookTypeLabel(_) => {
            assert!(matches!(code, ErrorCode::BookFileUnsupported | ErrorCode::ReaderUnsupportedFormat));
        }
        DomainError::FileSizeOutOfRange(_) => {
            assert!(matches!(
                code,
                ErrorCode::BookFileSizeMismatch
                    | ErrorCode::CasPolicyRejected
                    | ErrorCode::PersistedDataCorrupted
                    | ErrorCode::BookFileUnsupported
            ));
        }
        DomainError::InvalidBookMetadata { .. } => {
            assert!(matches!(
                code,
                ErrorCode::BookInvalidSubtitle
                    | ErrorCode::BookInvalidAuthor
                    | ErrorCode::BookInvalidPublisher
                    | ErrorCode::BookInvalidPublishedDate
                    | ErrorCode::BookInvalidLanguage
                    | ErrorCode::BookInvalidDescription
                    | ErrorCode::BookInvalidIdentifier
            ));
        }
        DomainError::InvalidLocator { .. } => {
            assert!(matches!(
                code,
                ErrorCode::BookInvalidReadingUnitOffset
                    | ErrorCode::BookInvalidProgression
                    | ErrorCode::BookInvalidEpubResourcePath
                    | ErrorCode::BookInvalidEpubFragment
                    | ErrorCode::BookInvalidEpubCfi
                    | ErrorCode::BookInvalidPdfDestination
                    | ErrorCode::BookInvalidNormalizedRect
                    | ErrorCode::BookInvalidPdfSelection
                    | ErrorCode::BookLocatorFormatMismatch
            ));
        }
        DomainError::InvalidAnnotation { .. } => {
            assert!(matches!(
                code,
                ErrorCode::BookmarkInvalidLabel
                    | ErrorCode::HighlightInvalidQuote
                    | ErrorCode::HighlightInvalidColorFormat
                    | ErrorCode::HighlightColorTooTransparent
                    | ErrorCode::HighlightInvalidStyle
                    | ErrorCode::HighlightMissingColor
            ));
        }
        DomainError::InvalidId(_)
        | DomainError::InvalidIdentity { .. }
        | DomainError::EmptyCollection => {}
    }
}

#[test]
fn domain_error_all_18_variants_map_to_registered_non_unknown_catalog_codes() {
    let variants = [
        DomainError::ReservedNamePrefix,
        DomainError::InvalidId("not-a-uuid".to_owned()),
        DomainError::InvalidHashFormat,
        DomainError::FileSizeOutOfRange(u64::MAX),
        DomainError::UnsupportedBookTypeByte(0x02),
        DomainError::UnsupportedBookTypeLabel("MOBI".to_owned()),
        DomainError::InvalidBookTitle,
        DomainError::InvalidGroupName,
        DomainError::InvalidTagName,
        DomainError::InvalidTagColor,
        DomainError::InvalidTagRegex("[unclosed".to_owned()),
        DomainError::TagRuleViolation,
        DomainError::InvalidTagValue,
        DomainError::InvalidBookMetadata { field: "subtitle" },
        DomainError::InvalidBookMetadata { field: "authors" },
        DomainError::InvalidBookMetadata { field: "publisher" },
        DomainError::InvalidBookMetadata { field: "published_date" },
        DomainError::InvalidBookMetadata { field: "language" },
        DomainError::InvalidBookMetadata { field: "description" },
        DomainError::InvalidBookMetadata { field: "identifier" },
        DomainError::InvalidLocator { kind: "progression" },
        DomainError::InvalidAnnotation { kind: "quote" },
        DomainError::InvalidIdentity { kind: "username" },
        DomainError::EmptyCollection,
    ];

    for err in &variants {
        assert!(!err.to_string().is_empty());
        verify_domain_error_mapping(err);
    }
}
