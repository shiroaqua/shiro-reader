mod common;

use common::{
    InMemoryCas, KernelWorld, book_id, env, fsize, gname, group_id, hash, hlc, title, ts,
};
use shiro_domain::{
    ArchiveState, BookAuthor, BookDescription, BookIdentifier, BookLanguage, BookPublishedDate,
    BookPublisher, BookSubtitle, BookType, EntityRef, PageCount,
};
use shiro_protocol::{AttrKey, BookMetadataFieldPatch, LibraryCommand, RichGroupTombstone};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind, RejectionReason};

#[test]
fn row1_add_book_tri_state_cas_idempotent_unknown_group_resurrect_split_and_reject() {
    let (b1, b2, b3, b_dead) = (book_id(1), book_id(2), book_id(3), book_id(4));
    let (g_tomb, g_unknown) = (group_id(10), group_id(99));
    let (h1, h_missing) = (hash(1), hash(99));
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(1024));
    let mut w = KernelWorld::default();

    // State ③: missing CAS / wrong book_type / wrong file_size -> AssetNotInCas
    assert_eq!(
        w.apply_and_fold(&cas, &env(1, 100, hlc(100, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h_missing, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AssetNotInCas { hash: h_missing })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(2, 100, hlc(100, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AssetNotInCas { hash: h1 })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(3, 100, hlc(100, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(2048),
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AssetNotInCas { hash: h1 })
    );

    // State ③: unknown group_id before creation -> EntityNotFound
    assert_eq!(
        w.apply_and_fold(&cas, &env(4, 100, hlc(100, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: Some(g_unknown),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) })
    );

    // State ①: OrthogonalMerge
    assert!(matches!(
        w.apply_and_fold(&cas, &env(5, 100, hlc(100, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].created_at, ts(100));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(100));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Active);
    assert_eq!(w.attr_hlc.get(AttrKey::BookCreate(b1)), Some(hlc(100, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b1)), Some(hlc(100, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookGroup(b1)), Some(hlc(100, 0, 1)));

    // State ③: live B + matching triple + UNKNOWN Some(g_unknown) -> EntityNotFound (no IdempotentNoop short-circuit)
    assert_eq!(
        w.apply_and_fold(&cas, &env(6, 150, hlc(150, 0, 2), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: Some(g_unknown),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) })
    );

    // State ②: IdempotentNoop (same live B + matching triple + tombstoned G; MUST NOT resurrect G)
    w.tombstones.rich_groups.insert(g_tomb, RichGroupTombstone {
        group_id: g_tomb, deleted_hlc: hlc(90, 0, 1), last_name: gname("Old"),
        last_parent_id: None, last_created_at: ts(50), last_updated_at: ts(60),
        last_archive_state: ArchiveState::Active,
    });
    w.attr_hlc.insert(AttrKey::GroupName(g_tomb), hlc(50, 0, 1));
    assert_eq!(
        w.apply_and_fold(&cas, &env(7, 200, hlc(200, 0, 2), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: Some(g_tomb),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::IdempotentNoop, effect: None }
    );
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb), "idempotent AddBook must not resurrect G");
    assert!(!w.snapshot.groups.contains_key(&g_tomb));

    // State ③: live B with mismatched triple (different hash, OR same hash with different book_type / file_size) -> AlreadyExists
    let h2 = hash(2);
    let cas2 = cas.with_entry(h2, BookType::Epub, fsize(2048));
    assert_eq!(
        w.apply_and_fold(&cas2, &env(8, 210, hlc(210, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h2, book_type: BookType::Epub, file_size: fsize(2048),
            page_count: PageCount::new(10), title: title("Other"), group_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Book(b1) })
    );
    let cas_same_hash_diff_type = InMemoryCas::default().with_entry(h1, BookType::Pdf, fsize(1024));
    let before_diff_type = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas_same_hash_diff_type, &env(81, 211, hlc(211, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Book(b1) })
    );
    assert_eq!(w, before_diff_type);
    let cas_same_hash_diff_size = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(2048));
    let before_diff_size = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas_same_hash_diff_size, &env(82, 212, hlc(212, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(2048),
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Book(b1) })
    );
    assert_eq!(w, before_diff_size);
    // Live B matching triple against empty CAS -> AssetNotInCas (no IdempotentNoop short-circuit)
    assert_eq!(
        w.apply_and_fold(&InMemoryCas::default(), &env(83, 213, hlc(213, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AssetNotInCas { hash: h1 })
    );
    w.tombstones.books.insert(b_dead, hlc(80, 0, 1));
    assert_eq!(
        w.apply_and_fold(&cas2, &env(9, 215, hlc(215, 0, 1), LibraryCommand::AddBook {
            book_id: b_dead, file_hash: h1, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dead"), group_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Book(b_dead) })
    );

    // State ②: same-group title collision -> NameSplit; new book targeting tombstoned G -> GroupResurrection
    assert!(matches!(
        w.apply_and_fold(&cas2, &env(10, 220, hlc(220, 0, 1), LibraryCommand::AddBook {
            book_id: b2, file_hash: h1, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.books[&b2].title, title("Dune (1)"));
    assert!(matches!(
        w.apply_and_fold(&cas2, &env(11, 230, hlc(230, 0, 1), LibraryCommand::AddBook {
            book_id: b3, file_hash: h1, book_type: BookType::Epub, file_size: fsize(1024),
            page_count: PageCount::new(10), title: title("Revive"), group_id: Some(g_tomb),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::GroupResurrection, effect: Some(_) }
    ));
    assert!(w.snapshot.groups.contains_key(&g_tomb));
    assert!(!w.tombstones.rich_groups.contains_key(&g_tomb));
}

#[test]
fn row2_and_row3_set_book_title_and_7_metadata_fields_tri_state() {
    let (b1, b2, b_missing) = (book_id(10), book_id(11), book_id(99));
    let h1 = hash(7);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Pdf, fsize(512));
    let mut w = KernelWorld::default();

    let _ = w.apply_and_fold(&cas, &env(1, 20, hlc(20, 0, 1), LibraryCommand::AddBook {
        book_id: b1, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(512),
        page_count: PageCount::new(5), title: title("Alpha"), group_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 22, hlc(22, 0, 1), LibraryCommand::AddBook {
        book_id: b2, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(512),
        page_count: PageCount::new(5), title: title("Gamma"), group_id: None,
    }));

    // Row 2: SetBookTitle State ③(EntityNotFound) / ① / ②(Stale) / ②(NameSplit)
    assert_eq!(
        w.apply_and_fold(&cas, &env(3, 25, hlc(25, 0, 1), LibraryCommand::SetBookTitle { book_id: b_missing, title: title("X") })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert!(matches!(
        w.apply_and_fold(&cas, &env(4, 30, hlc(30, 0, 1), LibraryCommand::SetBookTitle { book_id: b1, title: title("Beta") })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b1)), Some(hlc(30, 0, 1)));
    assert_eq!(
        w.apply_and_fold(&cas, &env(5, 35, hlc(25, 0, 1), LibraryCommand::SetBookTitle { book_id: b1, title: title("Stale") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    // Boundary: env.hlc == cur_hlc with different title & larger occurred_at MUST absorb with zero changes
    let before_eq_title = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(51, 99, hlc(30, 0, 1), LibraryCommand::SetBookTitle { book_id: b1, title: title("EqHlc") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_eq_title);
    // Rule G-7(2) self-exclusion: higher HLC SetBookTitle with same current title MUST NOT self-split to "Beta (1)"
    assert!(matches!(
        w.apply_and_fold(&cas, &env(52, 36, hlc(36, 0, 1), LibraryCommand::SetBookTitle { book_id: b1, title: title("Beta") })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].title, title("Beta"));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b1)), Some(hlc(36, 0, 1)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(6, 38, hlc(38, 0, 1), LibraryCommand::SetBookTitle { book_id: b2, title: title("Beta") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.books[&b1].title, title("Beta"));
    assert_eq!(w.snapshot.books[&b2].title, title("Beta (1)"));

    // Row 3: SetBookMetadata unknown B -> State ③ EntityNotFound
    assert_eq!(
        w.apply_and_fold(&cas, &env(7, 39, hlc(39, 0, 1), LibraryCommand::SetBookMetadata {
            book_id: b_missing,
            patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("NoBook".into()).unwrap())),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );

    // Row 3: all 7 BookMetadataFieldPatch variants get distinct increasing HLCs + independent AttrKeys
    let subtitle = BookSubtitle::parse("Sub".into()).unwrap();
    let publisher = BookPublisher::parse("Pub".into()).unwrap();
    let language = BookLanguage::parse("en".into()).unwrap();
    let description = BookDescription::parse("Desc".into()).unwrap();
    let identifier = BookIdentifier::parse("ISBN-9".into()).unwrap();
    let patches = [
        (hlc(41, 0, 1), AttrKey::BookSubtitle(b1), BookMetadataFieldPatch::Subtitle(Some(subtitle.clone()))),
        (
            hlc(42, 0, 1),
            AttrKey::BookAuthors(b1),
            BookMetadataFieldPatch::Authors(vec![
                BookAuthor::parse("A1".into()).unwrap(),
                BookAuthor::parse("A2".into()).unwrap(),
            ]),
        ),
        (hlc(43, 0, 1), AttrKey::BookPublisher(b1), BookMetadataFieldPatch::Publisher(Some(publisher.clone()))),
        (hlc(44, 0, 1), AttrKey::BookPublishedDate(b1), BookMetadataFieldPatch::PublishedDate(Some(BookPublishedDate::Year(2024)))),
        (hlc(45, 0, 1), AttrKey::BookLanguage(b1), BookMetadataFieldPatch::Language(Some(language.clone()))),
        (hlc(46, 0, 1), AttrKey::BookDescription(b1), BookMetadataFieldPatch::Description(Some(description.clone()))),
        (hlc(47, 0, 1), AttrKey::BookIdentifier(b1), BookMetadataFieldPatch::Identifier(Some(identifier.clone()))),
    ];
    for (i, (h, key, patch)) in patches.into_iter().enumerate() {
        assert!(matches!(
            w.apply_and_fold(&cas, &env(10 + i as u128, 41 + i as i64, h, LibraryCommand::SetBookMetadata { book_id: b1, patch })),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        assert_eq!(w.attr_hlc.get(key), Some(h));
        assert_eq!(w.snapshot.books[&b1].updated_at, ts(41 + i as i64));
        assert_eq!(w.snapshot.books[&b1].created_at, ts(20));
    }
    let a3 = BookAuthor::parse("A3".into()).unwrap();
    assert!(matches!(
        w.apply_and_fold(&cas, &env(20, 48, hlc(48, 0, 1), LibraryCommand::SetBookMetadata {
            book_id: b1, patch: BookMetadataFieldPatch::Authors(vec![a3.clone()]),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(48));
    assert_eq!(w.snapshot.books[&b1].created_at, ts(20));
    assert_eq!(w.attr_hlc.get(AttrKey::BookSubtitle(b1)), Some(hlc(41, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookAuthors(b1)), Some(hlc(48, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookPublisher(b1)), Some(hlc(43, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookPublishedDate(b1)), Some(hlc(44, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookLanguage(b1)), Some(hlc(45, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookDescription(b1)), Some(hlc(46, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookIdentifier(b1)), Some(hlc(47, 0, 1)));

    let meta = &w.snapshot.book_metadata[&b1];
    assert_eq!(meta.subtitle.as_ref(), Some(&subtitle));
    assert_eq!(meta.authors, vec![a3]);
    assert_eq!(meta.publisher.as_ref(), Some(&publisher));
    assert_eq!(meta.published_date, Some(BookPublishedDate::Year(2024)));
    assert_eq!(meta.language.as_ref(), Some(&language));
    assert_eq!(meta.description.as_ref(), Some(&description));
    assert_eq!(meta.identifier.as_ref(), Some(&identifier));

    // Every single metadata field rejects BOTH strictly lower HLC and equal HLC (env.hlc == cur_hlc)
    // with a different value and larger occurred_at, leaving all fields & updated_at untouched.
    let stale_checks = [
        (41u64, BookMetadataFieldPatch::Subtitle(None)),
        (48u64, BookMetadataFieldPatch::Authors(Vec::new())),
        (43u64, BookMetadataFieldPatch::Publisher(None)),
        (44u64, BookMetadataFieldPatch::PublishedDate(Some(BookPublishedDate::Year(1999)))),
        (45u64, BookMetadataFieldPatch::Language(Some(BookLanguage::parse("fr".into()).unwrap()))),
        (46u64, BookMetadataFieldPatch::Description(None)),
        (47u64, BookMetadataFieldPatch::Identifier(None)),
    ];
    let before_stale_meta = w.clone();
    for (idx, (cur_wall, patch)) in stale_checks.into_iter().enumerate() {
        let base_seq = 100 + (idx as u128) * 2;
        assert_eq!(
            w.apply_and_fold(&cas, &env(base_seq, 200, hlc(cur_wall - 1, 0, 1), LibraryCommand::SetBookMetadata {
                book_id: b1, patch: patch.clone(),
            })),
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
        );
        assert_eq!(
            w.apply_and_fold(&cas, &env(base_seq + 1, 201, hlc(cur_wall, 0, 1), LibraryCommand::SetBookMetadata {
                book_id: b1, patch,
            })),
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
        );
        assert_eq!(w, before_stale_meta, "stale/equal metadata patch must not mutate any field or timestamp");
    }

    // DeleteBook(b1) -> Row 2 & Row 3 hitting Tombstone::Book(b1) -> State ② DeleteWinsAbsorbed
    let _ = w.apply_and_fold(&cas, &env(22, 60, hlc(60, 0, 1), LibraryCommand::DeleteBook { book_id: b1 }));
    assert_eq!(
        w.apply_and_fold(&cas, &env(23, 70, hlc(70, 0, 1), LibraryCommand::SetBookTitle { book_id: b1, title: title("Ghost") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(24, 71, hlc(71, 0, 1), LibraryCommand::SetBookMetadata {
            book_id: b1, patch: BookMetadataFieldPatch::Publisher(None),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
}

#[test]
fn row2_set_book_title_preempts_archived_and_directory_only_bystanders_via_title_only_mutation() {
    let b_preemptor = book_id(30);
    let b_archived = book_id(31);
    let b_dir_only = book_id(32);
    let b_preemptor2 = book_id(33);
    let b_dir_slot0 = book_id(34);
    let g1 = group_id(30);
    let h1 = hash(11);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(512));
    let mut w = KernelWorld::default();

    // Root scope: b_preemptor (BookCreate/BookTitle = 10) vs archived full BookSnapshot b_archived (BookTitle = 50)
    // and directory-only bystander b_dir_only at slot 1 (BookTitle = 80, absent from snapshot.books).
    assert!(matches!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
            book_id: b_preemptor, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("Initial"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(2, 50, hlc(50, 0, 2), LibraryCommand::AddBook {
            book_id: b_archived, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("Target"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(3, 60, hlc(55, 0, 2), LibraryCommand::ArchiveBook {
            book_id: b_archived, archived: true,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    let archived_before = w.snapshot.books[&b_archived].clone();
    assert_eq!(archived_before.created_at, ts(50));
    assert_eq!(archived_before.updated_at, ts(60));
    assert_eq!(archived_before.archive_state, ArchiveState::Archived { archived_at: ts(60) });

    w.snapshot.book_directory.insert(b_dir_only, (None, title("Target (1)")));
    w.attr_hlc.insert(AttrKey::BookTitle(b_dir_only), hlc(80, 0, 3));

    // SetBookTitle with hlc(30) satisfies BookTitle(b_preemptor)=10 < 30 < 50 < 80 -> cascades both bystanders
    match w.apply_and_fold(&cas, &env(4, 90, hlc(30, 0, 1), LibraryCommand::SetBookTitle {
        book_id: b_preemptor, title: title("Target"),
    })) {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(eff) } => {
            let m = eff.slice_delta.as_ref().expect("slice_delta required");
            assert!(m.rename_books_title_only.contains(&(b_archived, title("Target (1)"))));
            assert!(m.rename_books_title_only.contains(&(b_dir_only, title("Target (2)"))));
            assert!(m.upsert_books.iter().any(|b| b.id == b_preemptor && b.title == title("Target")));
            assert!(
                m.upsert_books.iter().all(|b| b.id != b_archived && b.id != b_dir_only),
                "bystanders must only be emitted in rename_books_title_only, never in upsert_books"
            );
        }
        other => panic!("expected NameSplit preemption with rename_books_title_only, got {other:?}"),
    }

    assert_eq!(w.snapshot.books[&b_preemptor].title, title("Target"));
    assert_eq!(w.snapshot.books[&b_preemptor].updated_at, ts(90));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_preemptor)), Some(hlc(30, 0, 1)));

    let archived_after = &w.snapshot.books[&b_archived];
    assert_eq!(archived_after.title, title("Target (1)"));
    assert_eq!(w.snapshot.book_directory.get(&b_archived), Some(&(None, title("Target (1)"))));
    assert_eq!(archived_after.created_at, archived_before.created_at);
    assert_eq!(archived_after.updated_at, archived_before.updated_at);
    assert_eq!(archived_after.archive_state, archived_before.archive_state);
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_archived)), Some(hlc(50, 0, 2)));

    assert!(
        !w.snapshot.books.contains_key(&b_dir_only),
        "must not forge a partial BookSnapshot for directory-only bystander"
    );
    assert_eq!(w.snapshot.book_directory.get(&b_dir_only), Some(&(None, title("Target (2)"))));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_dir_only)), Some(hlc(80, 0, 3)));

    // Grouped scope: direct slot-0 preemption of a directory-only bystander
    assert!(matches!(
        w.apply_and_fold(&cas, &env(5, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("DirOnlyGrp"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(6, 15, hlc(15, 0, 1), LibraryCommand::AddBook {
            book_id: b_preemptor2, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("Other"), group_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    w.snapshot.book_directory.insert(b_dir_slot0, (Some(g1), title("Solo")));
    w.attr_hlc.insert(AttrKey::BookTitle(b_dir_slot0), hlc(70, 0, 2));

    match w.apply_and_fold(&cas, &env(7, 95, hlc(40, 0, 1), LibraryCommand::SetBookTitle {
        book_id: b_preemptor2, title: title("Solo"),
    })) {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(eff) } => {
            let m = eff.slice_delta.as_ref().expect("slice_delta required");
            assert_eq!(m.rename_books_title_only, vec![(b_dir_slot0, title("Solo (1)"))]);
            assert!(m.upsert_books.iter().all(|b| b.id != b_dir_slot0));
        }
        other => panic!("expected direct slot-0 directory-only preemption NameSplit, got {other:?}"),
    }
    assert!(!w.snapshot.books.contains_key(&b_dir_slot0));
    assert_eq!(w.snapshot.book_directory.get(&b_dir_slot0), Some(&(Some(g1), title("Solo (1)"))));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_dir_slot0)), Some(hlc(70, 0, 2)));
}
