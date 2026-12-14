mod common;

use common::{
    InMemoryCas, KernelWorld, book_id, bookmark_id, env, epub_highlight_locator, fsize, gname,
    group_id, hash, highlight_appearance, hlc, pdf_bookmark_locator, span_id, tag_id, tcolor,
    title, tname, ts, tval,
};
use shiro_domain::{
    ArchiveState, BookType, CompiledTagRegex, EntityRef, PageCount, SpanQuote, TagValueRule,
};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{AttrKey, CommandEnvelope, LibraryCommand, RichGroupTombstone};
use shiro_sync_kernel::{AdjudicationOutcome, RejectionReason};

fn assert_hard_reject_zero_side_effect(
    w: &mut KernelWorld,
    cas: &InMemoryCas,
    command_env: &CommandEnvelope,
    expected: RejectionReason,
) {
    let before = w.clone();
    let outcome = w.apply_and_fold(cas, command_env);
    assert_eq!(outcome, AdjudicationOutcome::HardRejection(expected));
    assert_eq!(*w, before, "State ③ HardRejection MUST produce 100% zero side effects");
}

fn seed_non_rejected(w: &mut KernelWorld, cas: &InMemoryCas, command_env: &CommandEnvelope) {
    let outcome = w.apply_and_fold(cas, command_env);
    assert!(
        !matches!(outcome, AdjudicationOutcome::HardRejection(_)),
        "seed command must not be hard-rejected: {outcome:?}"
    );
}

#[test]
fn all_9_rejection_reasons_map_exhaustively_to_l0_error_codes() {
    let cases = [
        (RejectionReason::ReservedNamePrefix, ErrorCode::ReservedNamePrefix),
        (RejectionReason::AssetNotInCas { hash: hash(1) }, ErrorCode::AssetNotInCas),
        (RejectionReason::AlreadyExists { entity: EntityRef::Book(book_id(1)) }, ErrorCode::EntityAlreadyExists),
        (RejectionReason::EntityNotFound { entity: EntityRef::Group(group_id(1)) }, ErrorCode::EntityNotFound),
        (RejectionReason::CycleDetected, ErrorCode::CycleDetected),
        (RejectionReason::BookPurged { book_id: book_id(1) }, ErrorCode::BookPurged),
        (RejectionReason::TagDeleted { tag_id: tag_id(1) }, ErrorCode::TagDeleted),
        (RejectionReason::TagRuleViolation { tag_id: tag_id(1) }, ErrorCode::TagRuleViolation),
        (RejectionReason::InvalidCommandPayload { code: ErrorCode::PersistedDataCorrupted }, ErrorCode::PersistedDataCorrupted),
    ];

    let mut covered_variants = 0u32;
    for (reason, expected_code) in cases {
        assert_eq!(reason.catalog_code(), expected_code);
        let bit = match reason {
            RejectionReason::ReservedNamePrefix => 1 << 0,
            RejectionReason::AssetNotInCas { .. } => 1 << 1,
            RejectionReason::AlreadyExists { .. } => 1 << 2,
            RejectionReason::EntityNotFound { .. } => 1 << 3,
            RejectionReason::CycleDetected => 1 << 4,
            RejectionReason::BookPurged { .. } => 1 << 5,
            RejectionReason::TagDeleted { .. } => 1 << 6,
            RejectionReason::TagRuleViolation { .. } => 1 << 7,
            RejectionReason::InvalidCommandPayload { .. } => 1 << 8,
        };
        covered_variants |= bit;
    }
    assert_eq!(covered_variants, (1 << 9) - 1);

    // InvalidCommandPayload must forward its embedded ErrorCode verbatim.
    assert_eq!(
        RejectionReason::InvalidCommandPayload { code: ErrorCode::ClockDriftPaused }.catalog_code(),
        ErrorCode::ClockDriftPaused,
    );
}

#[test]
fn state3_prechecks_intercept_before_resurrection_name_split_tombstone_idempotent_and_stale_hlc() {
    let b_live = book_id(1);
    let b_purged = book_id(2);
    let b_new = book_id(3);
    let b_unknown = book_id(99);
    let g_live = group_id(9);
    let g_tomb = group_id(10);
    let g_tomb_parent = group_id(11);
    let g_unknown = group_id(98);
    let t_regex = tag_id(20);
    let t_dead = tag_id(21);
    let t_unknown = tag_id(97);
    let h_ok = hash(1);
    let h_missing = hash(99);

    let cas = InMemoryCas::default().with_entry(h_ok, BookType::Epub, fsize(1000));
    let mut w = KernelWorld::default();

    // Seed live book, purged book, live group, rich group tombstones, live regex tag, deleted tag, high watermarks
    seed_non_rejected(&mut w, &cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
        book_id: b_live, file_hash: h_ok, book_type: BookType::Epub, file_size: fsize(1000),
        page_count: PageCount::new(5), title: title("Collide"), group_id: None,
    }));
    seed_non_rejected(&mut w, &cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
        book_id: b_purged, file_hash: h_ok, book_type: BookType::Epub, file_size: fsize(1000),
        page_count: PageCount::new(5), title: title("SoonDead"), group_id: None,
    }));
    seed_non_rejected(&mut w, &cas, &env(3, 20, hlc(20, 0, 1), LibraryCommand::DeleteBook {
        book_id: b_purged,
    }));
    seed_non_rejected(&mut w, &cas, &env(30, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
        group_id: g_live, name: gname("LiveGrp"), parent_id: None,
    }));
    w.tombstones.rich_groups.insert(g_tomb_parent, RichGroupTombstone {
        group_id: g_tomb_parent, deleted_hlc: hlc(24, 0, 1), last_name: gname("ZombieParent"),
        last_parent_id: None, last_created_at: ts(4), last_updated_at: ts(5),
        last_archive_state: ArchiveState::Active,
    });
    w.attr_hlc.insert(AttrKey::GroupName(g_tomb_parent), hlc(4, 0, 1));
    w.attr_hlc.insert(AttrKey::GroupParent(g_tomb_parent), hlc(4, 0, 1));
    w.tombstones.rich_groups.insert(g_tomb, RichGroupTombstone {
        group_id: g_tomb, deleted_hlc: hlc(25, 0, 1), last_name: gname("ZombieGrp"),
        last_parent_id: None, last_created_at: ts(5), last_updated_at: ts(6),
        last_archive_state: ArchiveState::Active,
    });
    w.attr_hlc.insert(AttrKey::GroupParent(g_tomb), hlc(25, 0, 1));
    seed_non_rejected(&mut w, &cas, &env(4, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_regex, name: tname("Score"), parent_id: None, color: tcolor("#112233"),
        value_rule: TagValueRule::RegexConstrained(CompiledTagRegex::compile(r"^[1-5]$".into()).unwrap()),
    }));
    seed_non_rejected(&mut w, &cas, &env(5, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_dead, name: tname("DeadTag"), parent_id: None, color: tcolor("#334455"),
        value_rule: TagValueRule::FlagOnly,
    }));
    seed_non_rejected(&mut w, &cas, &env(6, 20, hlc(20, 0, 1), LibraryCommand::DeleteTag {
        tag_id: t_dead,
    }));
    w.attr_hlc.insert(AttrKey::BookGroup(b_live), hlc(500, 0, 1));
    w.attr_hlc.insert(AttrKey::TagParent(t_regex), hlc(500, 0, 1));
    w.attr_hlc.insert(AttrKey::BookTagVal { book_id: b_live, tag_id: t_regex }, hlc(500, 0, 1));
    w.attr_hlc.insert(AttrKey::BookTagVal { book_id: b_live, tag_id: t_dead }, hlc(500, 0, 1));
    w.attr_hlc.insert(AttrKey::BookTagVal { book_id: b_purged, tag_id: t_regex }, hlc(500, 0, 1));

    // Trap 1: AddBook missing/mismatched CAS + RichGroupTombstone / colliding title -> AssetNotInCas
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(10, 30, hlc(30, 0, 1), LibraryCommand::AddBook {
            book_id: b_new, file_hash: h_missing, book_type: BookType::Epub, file_size: fsize(1000),
            page_count: PageCount::new(1), title: title("Collide"), group_id: Some(g_tomb),
        }),
        RejectionReason::AssetNotInCas { hash: h_missing },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(23, 30, hlc(30, 0, 1), LibraryCommand::AddBook {
            book_id: b_new, file_hash: h_missing, book_type: BookType::Epub, file_size: fsize(1000),
            page_count: PageCount::new(1), title: title("Collide"), group_id: None,
        }),
        RejectionReason::AssetNotInCas { hash: h_missing },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(24, 30, hlc(30, 0, 1), LibraryCommand::AddBook {
            book_id: b_new, file_hash: h_ok, book_type: BookType::Epub, file_size: fsize(2000),
            page_count: PageCount::new(1), title: title("Collide"), group_id: Some(g_tomb),
        }),
        RejectionReason::AssetNotInCas { hash: h_ok },
    );

    // Trap 2: AddBook hitting Tombstone::Book + RichGroupTombstone -> AlreadyExists, zero resurrection
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(11, 31, hlc(31, 0, 1), LibraryCommand::AddBook {
            book_id: b_purged, file_hash: h_ok, book_type: BookType::Epub, file_size: fsize(1000),
            page_count: PageCount::new(1), title: title("Retry"), group_id: Some(g_tomb),
        }),
        RejectionReason::AlreadyExists { entity: EntityRef::Book(b_purged) },
    );

    // Trap 3: MoveBook unknown B targeting RichGroupTombstone -> EntityNotFound, zero resurrection
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(12, 32, hlc(32, 0, 1), LibraryCommand::MoveBook { book_id: b_unknown, group_id: Some(g_tomb) }),
        RejectionReason::EntityNotFound { entity: EntityRef::Book(b_unknown) },
    );

    // Trap 4: MoveBook with STALE HLC targeting unknown G -> EntityNotFound BEFORE Stale-HLC absorption
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(13, 33, hlc(1, 0, 1), LibraryCommand::MoveBook { book_id: b_live, group_id: Some(g_unknown) }),
        RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) },
    );

    // Trap 5: AttachBookTag with STALE HLC (1 < 500) -> BookPurged / TagDeleted / TagRuleViolation BEFORE Stale-HLC
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(14, 34, hlc(1, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b_purged, tag_id: t_regex, value: Some(tval("5")),
        }),
        RejectionReason::BookPurged { book_id: b_purged },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(15, 35, hlc(1, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b_live, tag_id: t_dead, value: None,
        }),
        RejectionReason::TagDeleted { tag_id: t_dead },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(16, 36, hlc(1, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b_live, tag_id: t_regex, value: Some(tval("999")),
        }),
        RejectionReason::TagRuleViolation { tag_id: t_regex },
    );

    // Trap 6: MoveGroup/MoveTag self-loop on tombstone with STALE HLC -> CycleDetected FIRST
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(17, 37, hlc(1, 0, 1), LibraryCommand::MoveGroup { group_id: g_tomb, parent_id: Some(g_tomb) }),
        RejectionReason::CycleDetected,
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(18, 38, hlc(1, 0, 1), LibraryCommand::MoveTag { tag_id: t_dead, parent_id: Some(t_dead) }),
        RejectionReason::CycleDetected,
    );

    // Trap 7: MoveBook(b_purged_in_tombstone, Some(g_unknown)) -> EntityNotFound(Group) BEFORE DeleteWinsAbsorbed!
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(19, 39, hlc(39, 0, 1), LibraryCommand::MoveBook { book_id: b_purged, group_id: Some(g_unknown) }),
        RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) },
    );

    // Trap 8: AddBook(b_live, matching_triple, Some(g_unknown)) -> EntityNotFound(Group) BEFORE IdempotentNoop!
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(20, 40, hlc(40, 0, 1), LibraryCommand::AddBook {
            book_id: b_live, file_hash: h_ok, book_type: BookType::Epub, file_size: fsize(1000),
            page_count: PageCount::new(5), title: title("Collide"), group_id: Some(g_unknown),
        }),
        RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) },
    );

    // Trap 9: DetachBookTag with one tombstoned side and one unknown side -> EntityNotFound BEFORE DeleteWinsAbsorbed!
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(21, 41, hlc(41, 0, 1), LibraryCommand::DetachBookTag { book_id: b_purged, tag_id: t_unknown }),
        RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_unknown) },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(22, 42, hlc(42, 0, 1), LibraryCommand::DetachBookTag { book_id: b_unknown, tag_id: t_dead }),
        RejectionReason::EntityNotFound { entity: EntityRef::Book(b_unknown) },
    );

    // Trap 10: AddBook CasLookup BEFORE IdempotentNoop & Tombstone AlreadyExists + single-field triple diff
    let empty_cas = InMemoryCas::default();
    assert_hard_reject_zero_side_effect(
        &mut w, &empty_cas,
        &env(31, 43, hlc(43, 0, 1), LibraryCommand::AddBook {
            book_id: b_live, file_hash: h_ok, book_type: BookType::Epub, file_size: fsize(1000),
            page_count: PageCount::new(5), title: title("Collide"), group_id: None,
        }),
        RejectionReason::AssetNotInCas { hash: h_ok },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(32, 44, hlc(44, 0, 1), LibraryCommand::AddBook {
            book_id: b_purged, file_hash: h_missing, book_type: BookType::Epub, file_size: fsize(1000),
            page_count: PageCount::new(5), title: title("DeadMissingCas"), group_id: None,
        }),
        RejectionReason::AssetNotInCas { hash: h_missing },
    );
    let cas_diff_type = InMemoryCas::default().with_entry(h_ok, BookType::Pdf, fsize(1000));
    assert_hard_reject_zero_side_effect(
        &mut w, &cas_diff_type,
        &env(33, 45, hlc(45, 0, 1), LibraryCommand::AddBook {
            book_id: b_live, file_hash: h_ok, book_type: BookType::Pdf, file_size: fsize(1000),
            page_count: PageCount::new(5), title: title("Collide"), group_id: None,
        }),
        RejectionReason::AlreadyExists { entity: EntityRef::Book(b_live) },
    );
    let cas_diff_size = InMemoryCas::default().with_entry(h_ok, BookType::Epub, fsize(2000));
    assert_hard_reject_zero_side_effect(
        &mut w, &cas_diff_size,
        &env(34, 46, hlc(46, 0, 1), LibraryCommand::AddBook {
            book_id: b_live, file_hash: h_ok, book_type: BookType::Epub, file_size: fsize(2000),
            page_count: PageCount::new(5), title: title("Collide"), group_id: None,
        }),
        RejectionReason::AlreadyExists { entity: EntityRef::Book(b_live) },
    );

    // Trap 11: CreateGroup/CreateTag unknown parent BEFORE IdempotentNoop; CreateGroup hitting own RichGroupTombstone
    // MUST NOT resurrect tombstoned parent_id
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(35, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: g_live, name: gname("LiveGrp"), parent_id: Some(g_unknown),
        }),
        RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(36, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_regex, name: tname("Score"), parent_id: Some(t_unknown),
            color: tcolor("#112233"),
            value_rule: TagValueRule::RegexConstrained(CompiledTagRegex::compile(r"^[1-5]$".into()).unwrap()),
        }),
        RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_unknown) },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(37, 47, hlc(47, 0, 1), LibraryCommand::CreateGroup {
            group_id: g_tomb, name: gname("CollideOwnTomb"), parent_id: Some(g_tomb_parent),
        }),
        RejectionReason::AlreadyExists { entity: EntityRef::Group(g_tomb) },
    );
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb_parent));
    assert!(!w.snapshot.groups.contains_key(&g_tomb_parent));

    // Trap 12: Self-loop CycleDetected BEFORE EntityNotFound on unknown node; MoveTag stale HLC + unknown parent
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(38, 48, hlc(48, 0, 1), LibraryCommand::MoveGroup { group_id: g_unknown, parent_id: Some(g_unknown) }),
        RejectionReason::CycleDetected,
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(39, 49, hlc(49, 0, 1), LibraryCommand::MoveTag { tag_id: t_unknown, parent_id: Some(t_unknown) }),
        RejectionReason::CycleDetected,
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(40, 50, hlc(1, 0, 1), LibraryCommand::MoveTag { tag_id: t_regex, parent_id: Some(t_unknown) }),
        RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_unknown) },
    );

    // Trap 13: AttachBookTag unknown side BEFORE BookPurged / TagDeleted tombstone error codes
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(41, 51, hlc(51, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b_purged, tag_id: t_unknown, value: None,
        }),
        RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_unknown) },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(42, 52, hlc(52, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b_unknown, tag_id: t_dead, value: None,
        }),
        RejectionReason::EntityNotFound { entity: EntityRef::Book(b_unknown) },
    );

    // Trap 14: Stale-HLC offline AddBookmark / AddBookSpan targeting purged book -> State ③ BookPurged
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(43, 53, hlc(1, 0, 1), LibraryCommand::AddBookmark {
            bookmark_id: bookmark_id(77), book_id: b_purged, locator: pdf_bookmark_locator(1),
            progression: None, label: None,
        }),
        RejectionReason::BookPurged { book_id: b_purged },
    );
    assert_hard_reject_zero_side_effect(
        &mut w, &cas,
        &env(44, 54, hlc(1, 0, 1), LibraryCommand::AddBookSpan {
            span_id: span_id(77), book_id: b_purged,
            locator: epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:5)"),
            progression: None, quote: SpanQuote::parse("offline".into()).unwrap(),
            appearance: highlight_appearance("#FFEE0080"),
        }),
        RejectionReason::BookPurged { book_id: b_purged },
    );
}
