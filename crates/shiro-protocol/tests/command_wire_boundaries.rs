use serde_json::json;
use shiro_domain::{
    BookAuthor, BookDescription, BookId, BookIdentifier, BookLanguage, BookPublishedDate,
    BookPublisher, BookSubtitle, BookTitle, BookType, CommandId, ContentHash, DeviceId, FileSize,
    GroupId, GroupName, PageCount, RecordId, SessionId, TagId, TagName, Timestamp, UserId,
};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{
    BookMetadataFieldPatch, CasHeadMetadata, CommandEnvelope, HEADER_SHIRO_BOOK_TYPE,
    HEADER_SHIRO_PAYLOAD_SIZE, Hlc, InteractionEventKind, LibraryCommand, LocalSeq,
    LocalTelemetryEvent, LocalTelemetryHeader, LocalTelemetryRecord, MonotonicMillis,
    ProtocolError, ProtocolVersion, TelemetryPayload, TelemetryRecord, TelemetryStreamKind,
    TzOffsetMinutes, constants::RESERVED_TEMP_NAME_PREFIX,
};
use uuid::Uuid;

#[cfg(test)]
fn envelope_json(command: serde_json::Value) -> String {
    serde_json::to_string(&json!({
        "command_id": Uuid::from_u128(1).to_string(),
        "precondition_cmd_ids": [],
        "occurred_at": 1_700_000_000_000i64,
        "hlc": Hlc::new(1_700_000_000_000, 0, DeviceId::from_u128(1)),
        "command": command,
    }))
    .expect("serialize command envelope json")
}

#[cfg(test)]
fn named_command_payloads(id_str: &str, hex_hash: &str, name: &str) -> [serde_json::Value; 6] {
    [
        json!({
            "kind": "add_book",
            "payload": {
                "book_id": id_str, "file_hash": hex_hash, "book_type": "PDF",
                "file_size": 1024, "page_count": 10, "title": name, "group_id": null
            }
        }),
        json!({ "kind": "set_book_title", "payload": { "book_id": id_str, "title": name } }),
        json!({
            "kind": "create_group",
            "payload": { "group_id": id_str, "name": name, "parent_id": null }
        }),
        json!({ "kind": "rename_group", "payload": { "group_id": id_str, "name": name } }),
        json!({
            "kind": "create_tag",
            "payload": {
                "tag_id": id_str, "name": name, "parent_id": null,
                "color": "#112233", "value_rule": { "kind": "flag_only" }
            }
        }),
        json!({ "kind": "rename_tag", "payload": { "tag_id": id_str, "name": name } }),
    ]
}

#[cfg(test)]
fn all_metadata_patches() -> Vec<BookMetadataFieldPatch> {
    vec![
        BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("Sub".into()).unwrap())),
        BookMetadataFieldPatch::Subtitle(None),
        BookMetadataFieldPatch::Authors(vec![BookAuthor::parse("Author".into()).unwrap()]),
        BookMetadataFieldPatch::Authors(Vec::new()),
        BookMetadataFieldPatch::Publisher(Some(BookPublisher::parse("Pub".into()).unwrap())),
        BookMetadataFieldPatch::Publisher(None),
        BookMetadataFieldPatch::PublishedDate(Some(BookPublishedDate::Year(2025))),
        BookMetadataFieldPatch::PublishedDate(None),
        BookMetadataFieldPatch::Language(Some(BookLanguage::parse("en-US".into()).unwrap())),
        BookMetadataFieldPatch::Language(None),
        BookMetadataFieldPatch::Description(Some(BookDescription::parse("Desc".into()).unwrap())),
        BookMetadataFieldPatch::Description(None),
        BookMetadataFieldPatch::Identifier(Some(BookIdentifier::parse("ISBN-1".into()).unwrap())),
        BookMetadataFieldPatch::Identifier(None),
    ]
}

#[test]
fn command_wire_boundary_rejects_reserved_prefix_and_whitespace_bypass() {
    let id_uuid = Uuid::from_u128(10);
    let id_str = id_uuid.to_string();
    let mut asym_bytes: [u8; 32] = std::array::from_fn(|i| i as u8);
    asym_bytes[0] = 0xab;
    asym_bytes[1] = 0xcd;
    asym_bytes[2] = 0xef;
    let asym_hash = ContentHash::from_bytes(asym_bytes);
    let hex_hash = asym_hash.to_hex();
    assert_eq!(hex_hash, "abcdef030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
    assert_eq!(asym_hash.shard_prefix(), "ab");

    // Baseline: all 6 named commands MUST deserialize cleanly with valid names,
    // ensuring rejections below come strictly from RESERVED_TEMP_NAME_PREFIX rules.
    let [add_book, set_title, create_group, rename_group, create_tag, rename_tag] =
        named_command_payloads(&id_str, &hex_hash, "Valid Name").map(|cmd| {
            serde_json::from_str::<CommandEnvelope>(&envelope_json(cmd))
                .expect("valid command must parse")
        });
    let expected_title = BookTitle::parse("Valid Name".into()).unwrap();
    let expected_group = GroupName::parse("Valid Name".into()).unwrap();
    let expected_tag = TagName::parse("Valid Name".into()).unwrap();
    assert!(matches!(
        add_book.command,
        LibraryCommand::AddBook { book_id, page_count, title, .. }
            if book_id == BookId::from_uuid(id_uuid)
                && page_count == PageCount::new(10)
                && title == expected_title
    ));
    assert!(matches!(
        set_title.command,
        LibraryCommand::SetBookTitle { title, .. } if title == expected_title
    ));
    assert!(matches!(
        create_group.command,
        LibraryCommand::CreateGroup { group_id, name, .. }
            if group_id == GroupId::from_uuid(id_uuid) && name == expected_group
    ));
    assert!(matches!(
        rename_group.command,
        LibraryCommand::RenameGroup { name, .. } if name == expected_group
    ));
    assert!(matches!(
        create_tag.command,
        LibraryCommand::CreateTag { tag_id, name, .. }
            if tag_id == TagId::from_uuid(id_uuid) && name == expected_tag
    ));
    assert!(matches!(
        rename_tag.command,
        LibraryCommand::RenameTag { name, .. } if name == expected_tag
    ));

    let bad_names = [
        RESERVED_TEMP_NAME_PREFIX.to_owned(),
        format!("{RESERVED_TEMP_NAME_PREFIX}inject"),
        format!("  {RESERVED_TEMP_NAME_PREFIX}padded  "),
        format!("\t{RESERVED_TEMP_NAME_PREFIX}tab\n"),
        format!("\u{00A0}{RESERVED_TEMP_NAME_PREFIX}nbsp"),
        format!("\u{3000}{RESERVED_TEMP_NAME_PREFIX}ideo"),
        format!("\u{00A0}{RESERVED_TEMP_NAME_PREFIX}unicode_both\u{3000}"),
    ];

    for bad_name in bad_names {
        for cmd in named_command_payloads(&id_str, &hex_hash, &bad_name) {
            let raw = envelope_json(cmd);
            assert!(
                serde_json::from_str::<CommandEnvelope>(&raw).is_err(),
                "reserved prefix payload must be rejected: {raw}"
            );
        }
    }

    // Rule D-1(2): UpdateTagRule MUST NOT exist in wire protocol
    let illegal_update_rule = envelope_json(json!({
        "kind": "update_tag_rule",
        "payload": { "tag_id": id_str, "value_rule": { "kind": "free_text" } }
    }));
    assert!(serde_json::from_str::<CommandEnvelope>(&illegal_update_rule).is_err());
}

#[test]
fn metadata_7_patches_wire_json_roundtrip() {
    for (idx, patch) in all_metadata_patches().into_iter().enumerate() {
        let env = CommandEnvelope {
            command_id: CommandId::from_uuid(Uuid::from_u128(idx as u128 + 1)),
            precondition_cmd_ids: Vec::new(),
            occurred_at: Timestamp::from_millis(100),
            hlc: Hlc::new(100, 0, DeviceId::from_u128(1)),
            command: LibraryCommand::SetBookMetadata {
                book_id: BookId::from_uuid(Uuid::from_u128(2)),
                patch,
            },
        };
        let encoded = serde_json::to_string(&env).unwrap();
        let decoded: CommandEnvelope = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, env);
    }
}

#[test]
fn command_envelope_canonical_bytes_are_deterministic() {
    let mut seen_bytes = Vec::new();
    for patch in all_metadata_patches() {
        let env = CommandEnvelope {
            command_id: CommandId::from_uuid(Uuid::from_u128(1)),
            precondition_cmd_ids: Vec::new(),
            occurred_at: Timestamp::from_millis(100),
            hlc: Hlc::new(100, 0, DeviceId::from_u128(1)),
            command: LibraryCommand::SetBookMetadata {
                book_id: BookId::from_uuid(Uuid::from_u128(2)),
                patch,
            },
        };
        let b1 = env.canonical_bytes().unwrap();
        let b2 = env.canonical_bytes().unwrap();
        assert!(!b1.is_empty());
        assert_eq!(b1, b2);
        assert!(
            !seen_bytes.contains(&b1),
            "distinct patches must yield distinct canonical bytes"
        );
        seen_bytes.push(b1);
    }

    // Rule G-5(1): canonical_bytes MUST commit all 4 envelope header fields + command.
    let p1 = CommandId::from_uuid(Uuid::from_u128(1001));
    let p2 = CommandId::from_uuid(Uuid::from_u128(1002));
    let base_env = CommandEnvelope {
        command_id: CommandId::from_uuid(Uuid::from_u128(100)),
        precondition_cmd_ids: vec![p1, p2],
        occurred_at: Timestamp::from_millis(5_000),
        hlc: Hlc::new(5_000, 3, DeviceId::from_u128(7)),
        command: LibraryCommand::ArchiveBook {
            book_id: BookId::from_uuid(Uuid::from_u128(200)),
            archived: true,
        },
    };
    let base_bytes = base_env.canonical_bytes().unwrap();
    assert_eq!(serde_json::from_slice::<CommandEnvelope>(&base_bytes).unwrap(), base_env);

    let mutated_envelopes = [
        CommandEnvelope { command_id: CommandId::from_uuid(Uuid::from_u128(101)), ..base_env.clone() },
        CommandEnvelope { precondition_cmd_ids: Vec::new(), ..base_env.clone() },
        CommandEnvelope { precondition_cmd_ids: vec![p1], ..base_env.clone() },
        CommandEnvelope { precondition_cmd_ids: vec![p2, p1], ..base_env.clone() },
        CommandEnvelope { occurred_at: Timestamp::from_millis(5_001), ..base_env.clone() },
        CommandEnvelope { hlc: Hlc::new(5_001, 3, DeviceId::from_u128(7)), ..base_env.clone() },
        CommandEnvelope { hlc: Hlc::new(5_000, 4, DeviceId::from_u128(7)), ..base_env.clone() },
        CommandEnvelope { hlc: Hlc::new(5_000, 3, DeviceId::from_u128(8)), ..base_env.clone() },
        CommandEnvelope {
            command: LibraryCommand::ArchiveBook {
                book_id: BookId::from_uuid(Uuid::from_u128(200)),
                archived: false,
            },
            ..base_env.clone()
        },
    ];
    for mutated in mutated_envelopes {
        let m_bytes = mutated.canonical_bytes().unwrap();
        assert_eq!(m_bytes, mutated.canonical_bytes().unwrap());
        assert_ne!(m_bytes, base_bytes, "header or command mutation must alter canonical_bytes");
        assert_eq!(serde_json::from_slice::<CommandEnvelope>(&m_bytes).unwrap(), mutated);
    }
}

#[test]
fn cas_head_metadata_enforces_triple_header_and_overflow_guard() {
    assert_eq!(HEADER_SHIRO_BOOK_TYPE, "x-shiro-book-type");
    assert_eq!(HEADER_SHIRO_PAYLOAD_SIZE, "x-shiro-payload-size");

    let size = FileSize::try_new(2048).unwrap();
    let head_ok = CasHeadMetadata {
        content_length: 2048 + 42,
        book_type: BookType::Epub,
        payload_size: size,
    };
    assert!(head_ok.matches_expected(BookType::Epub, size));
    assert!(!head_ok.matches_expected(BookType::Pdf, size));

    let pdf_ok = CasHeadMetadata { book_type: BookType::Pdf, ..head_ok };
    assert!(pdf_ok.matches_expected(BookType::Pdf, size));
    assert!(!pdf_ok.matches_expected(BookType::Epub, size));

    let missing_42 = CasHeadMetadata { content_length: 2048, ..head_ok };
    assert!(!missing_42.matches_expected(BookType::Epub, size));

    let short_by_one = CasHeadMetadata { content_length: 2048 + 41, ..head_ok };
    assert!(!short_by_one.matches_expected(BookType::Epub, size));

    let long_by_one = CasHeadMetadata { content_length: 2048 + 43, ..head_ok };
    assert!(!long_by_one.matches_expected(BookType::Epub, size));

    let wrong_payload = CasHeadMetadata {
        payload_size: FileSize::try_new(2047).unwrap(),
        ..head_ok
    };
    assert!(!wrong_payload.matches_expected(BookType::Epub, size));

    // Signed i64::MAX upper bound (content_length = i64::MAX + 42 crosses signed i64::MAX)
    // and FileSize(0) lower bound.
    let max_u64 = i64::MAX as u64;
    let max_size = FileSize::try_new(max_u64).unwrap();
    let max_total = max_u64 + 42;
    let max_ok = CasHeadMetadata {
        content_length: max_total,
        book_type: BookType::Pdf,
        payload_size: max_size,
    };
    assert!(max_ok.matches_expected(BookType::Pdf, max_size));
    assert!(!max_ok.matches_expected(BookType::Epub, max_size));
    for bad_len in [0u64, max_u64, max_total - 1, max_total + 1, u64::MAX] {
        let bad = CasHeadMetadata { content_length: bad_len, ..max_ok };
        assert!(!bad.matches_expected(BookType::Pdf, max_size), "bad_len={bad_len}");
    }

    let zero_size = FileSize::try_new(0).unwrap();
    let zero_ok = CasHeadMetadata {
        content_length: 42,
        book_type: BookType::Epub,
        payload_size: zero_size,
    };
    assert!(zero_ok.matches_expected(BookType::Epub, zero_size));
    for bad_len in [0u64, 41, 43] {
        let bad = CasHeadMetadata { content_length: bad_len, ..zero_ok };
        assert!(!bad.matches_expected(BookType::Epub, zero_size), "bad_len={bad_len}");
    }
}

#[test]
fn telemetry_cross_user_guard_and_tz_bounds() {
    assert_eq!(ProtocolVersion::CURRENT, ProtocolVersion::new(1));

    assert_eq!(TzOffsetMinutes::try_new(-840).unwrap().as_i16(), -840);
    assert_eq!(TzOffsetMinutes::try_new(0).unwrap().as_i16(), 0);
    assert_eq!(TzOffsetMinutes::try_new(840).unwrap().as_i16(), 840);
    assert!(matches!(TzOffsetMinutes::try_new(-841), Err(ProtocolError::InvalidTzOffset(-841))));
    assert!(matches!(TzOffsetMinutes::try_new(841), Err(ProtocolError::InvalidTzOffset(841))));
    assert!(serde_json::from_str::<TzOffsetMinutes>("-840").is_ok());
    assert!(serde_json::from_str::<TzOffsetMinutes>("840").is_ok());
    assert!(serde_json::from_str::<TzOffsetMinutes>("-841").is_err());
    assert!(serde_json::from_str::<TzOffsetMinutes>("841").is_err());

    let u1 = UserId::from_uuid(Uuid::from_u128(101));
    let u2 = UserId::from_uuid(Uuid::from_u128(202));
    let header = LocalTelemetryHeader {
        record_id: RecordId::from_uuid(Uuid::from_u128(1)),
        device_id: DeviceId::from_u128(2),
        session_id: SessionId::from_uuid(Uuid::from_u128(3)),
        book_id: BookId::from_uuid(Uuid::from_u128(4)),
        wall_time_ms: Timestamp::from_millis(5_000),
        tz_offset_min: TzOffsetMinutes::try_new(480).unwrap(),
        monotonic_ms: MonotonicMillis::new(10),
    };
    let payload = TelemetryPayload::InteractionEvent { kind: InteractionEventKind::FocusGained };

    assert_eq!(LocalTelemetryEvent::new_unbound(header, payload.clone()).recorded_user_id, None);
    assert_eq!(LocalTelemetryEvent::new_bound(u1, header, payload.clone()).recorded_user_id, Some(u1));

    let mk = |recorded_user_id| LocalTelemetryRecord {
        local_seq: LocalSeq::new(1),
        recorded_user_id,
        header,
        payload: payload.clone(),
    };

    let from_unbound = mk(None).into_wire_record(u1).unwrap();
    assert_eq!(from_unbound.header.user_id, u1);
    assert_eq!(from_unbound.stream_kind(), TelemetryStreamKind::Interaction);

    let from_same = mk(Some(u1)).into_wire_record(u1).unwrap();
    assert_eq!(from_same, from_unbound);

    let rt: TelemetryRecord =
        serde_json::from_str(&serde_json::to_string(&from_same).unwrap()).unwrap();
    assert_eq!(rt, from_same);

    assert!(matches!(
        mk(Some(u2)).into_wire_record(u1),
        Err(ProtocolError::TelemetryUserMismatch { recorded, bound }) if recorded == u2 && bound == u1
    ));
}

#[test]
fn protocol_error_all_6_variants_map_to_registered_non_unknown_catalog_codes() {
    let u1 = UserId::from_uuid(Uuid::from_u128(101));
    let u2 = UserId::from_uuid(Uuid::from_u128(202));
    let json_err = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
    let variants = [
        ProtocolError::HlcOverflow,
        ProtocolError::InvalidHlcBytes { actual: 25 },
        ProtocolError::InvalidTzOffset(841),
        ProtocolError::InvalidUuid("not-a-uuid".to_owned()),
        ProtocolError::EnvelopeEncode(json_err),
        ProtocolError::TelemetryUserMismatch { recorded: u2, bound: u1 },
    ];
    for err in &variants {
        assert!(!err.to_string().is_empty());
        let code = err.error_code();
        assert!(ErrorCode::ALL.contains(&code), "unregistered code {code:?} for {err:?}");
        assert_ne!(code, ErrorCode::Unknown, "ProtocolError::{err:?} must not map to Unknown");
        match err {
            ProtocolError::TelemetryUserMismatch { .. } => {
                assert_eq!(code, ErrorCode::PersistedDataCorrupted);
            }
            ProtocolError::InvalidHlcBytes { .. } => {
                assert!(matches!(
                    code,
                    ErrorCode::PersistedDataCorrupted | ErrorCode::TimelineDiverged
                ));
            }
            ProtocolError::HlcOverflow
            | ProtocolError::InvalidTzOffset(_)
            | ProtocolError::InvalidUuid(_)
            | ProtocolError::EnvelopeEncode(_) => {}
        }
    }
}
