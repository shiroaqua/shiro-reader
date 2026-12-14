mod common;

use common::{
    InMemoryCas, KernelWorld, book_id, bookmark_id, env, epub_highlight_locator, fsize, gname,
    group_id, hash, highlight_appearance, hlc, pdf_bookmark_locator, span_id, tag_id, tcolor,
    title, tname, ts,
};
use shiro_domain::{
    ArchiveState, BookSubtitle, BookType, EntityRef, PageCount, SpanQuote, TagValueRule,
};
use shiro_protocol::{AttrKey, BookMetadataFieldPatch, LibraryCommand, RichGroupTombstone};
use shiro_sync_kernel::{AdjudicationOutcome, AttrClearScope, ReconciliationKind, RejectionReason};

#[test]
fn row4_move_book_tri_state_root_return_preserved_title_hlc_split_resurrect_and_tombstone() {
    let b1 = book_id(1);
    let b_mover = book_id(2);
    let b_occ = book_id(3);
    let b_dir_occ = book_id(4);
    let b_m2 = book_id(5);
    let b_occ2 = book_id(6);
    let b_missing = book_id(99);
    let g1 = group_id(1);
    let g_tomb = group_id(2);
    let g_tomb_unused = group_id(3);
    let g_missing = group_id(98);
    let h1 = hash(1);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(512));
    let mut w = KernelWorld::default();

    assert!(matches!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("Shelf"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("Wanderer"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));

    // State ③: unknown B and unknown Some(G) even with stale HLC
    assert_eq!(
        w.apply_and_fold(&cas, &env(3, 15, hlc(15, 0, 1), LibraryCommand::MoveBook { book_id: b_missing, group_id: Some(g1) })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(4, 15, hlc(1, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: Some(g_missing) })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_missing) })
    );
    assert_eq!(w.snapshot.books[&b1].group_id, None);

    // State ①: move into g1 -> move back to root None -> State ② StaleHlcAbsorbed (<= BookGroup HLC)
    assert!(matches!(
        w.apply_and_fold(&cas, &env(5, 20, hlc(20, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].group_id, Some(g1));
    assert_eq!(w.snapshot.book_directory[&b1].0, Some(g1));
    // Rule G-7(2) self-exclusion: higher-HLC MoveBook into same current group MUST NOT self-split title
    assert!(matches!(
        w.apply_and_fold(&cas, &env(51, 22, hlc(22, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].group_id, Some(g1));
    assert_eq!(w.snapshot.books[&b1].title, title("Wanderer"), "in-place MoveBook must exclude self from Rule G-7(2)");
    assert_eq!(w.attr_hlc.get(AttrKey::BookGroup(b1)), Some(hlc(22, 0, 1)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(6, 30, hlc(30, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: None })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].group_id, None);
    assert_eq!(w.snapshot.book_directory[&b1].0, None);
    let before_stale_move = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(7, 35, hlc(25, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(8, 99, hlc(30, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_stale_move);
    // In-place MoveBook at root (None -> None) with higher HLC also excludes self
    assert!(matches!(
        w.apply_and_fold(&cas, &env(81, 32, hlc(32, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: None })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].title, title("Wanderer"));

    // State ② NameSplit on MoveBook MUST use preserved BookTitle(B) HLC (10 < 50), NOT MoveBook env.hlc (100)!
    // Also verify rename_books_title_only (disjoint from upsert_books), bystander timestamp/archive/watermark preservation,
    // and compatibility with a book_directory-only bystander at slot 1.
    assert!(matches!(
        w.apply_and_fold(&cas, &env(9, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
            book_id: b_mover, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("Shared"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(10, 50, hlc(50, 0, 2), LibraryCommand::AddBook {
            book_id: b_occ, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("Shared"), group_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(101, 55, hlc(52, 0, 2), LibraryCommand::ArchiveBook {
            book_id: b_occ, archived: true,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    let occ_before = w.snapshot.books[&b_occ].clone();
    assert_eq!(occ_before.created_at, ts(50));
    assert_eq!(occ_before.updated_at, ts(55));
    assert_eq!(occ_before.archive_state, ArchiveState::Archived { archived_at: ts(55) });
    w.snapshot.book_directory.insert(b_dir_occ, (Some(g1), title("Shared (1)")));
    w.attr_hlc.insert(AttrKey::BookTitle(b_dir_occ), hlc(60, 0, 3));

    match w.apply_and_fold(&cas, &env(11, 100, hlc(100, 0, 1), LibraryCommand::MoveBook { book_id: b_mover, group_id: Some(g1) })) {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(eff) } => {
            let m = eff.slice_delta.as_ref().expect("slice_delta required");
            assert!(m.rename_books_title_only.contains(&(b_occ, title("Shared (1)"))));
            assert!(m.rename_books_title_only.contains(&(b_dir_occ, title("Shared (2)"))));
            assert!(
                m.upsert_books.iter().all(|b| b.id != b_occ && b.id != b_dir_occ),
                "preempted bystanders must only appear in rename_books_title_only, never upsert_books"
            );
        }
        other => panic!("expected NameSplit with rename_books_title_only on MoveBook, got {other:?}"),
    }
    assert_eq!(w.snapshot.books[&b_mover].group_id, Some(g1));
    assert_eq!(w.snapshot.books[&b_mover].title, title("Shared"), "preserved BookTitle HLC 10 < 50 preempts slot 0");
    assert_eq!(w.snapshot.books[&b_occ].title, title("Shared (1)"));
    assert_eq!(w.snapshot.book_directory[&b_occ].1, title("Shared (1)"));
    assert_eq!(w.snapshot.books[&b_occ].created_at, occ_before.created_at);
    assert_eq!(w.snapshot.books[&b_occ].updated_at, occ_before.updated_at);
    assert_eq!(w.snapshot.books[&b_occ].archive_state, occ_before.archive_state);
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_occ)), Some(hlc(50, 0, 2)));
    assert!(!w.snapshot.books.contains_key(&b_dir_occ), "must not forge partial BookSnapshot for directory-only bystander");
    assert_eq!(w.snapshot.book_directory.get(&b_dir_occ), Some(&(Some(g1), title("Shared (2)"))));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_dir_occ)), Some(hlc(60, 0, 3)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_mover)), Some(hlc(10, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookGroup(b_mover)), Some(hlc(100, 0, 1)));

    // MoveBook after SetBookTitle MUST compare preserved BookTitle(b_m2) = 80 > 50 (yields to "Shared2 (1)"),
    // ruling out mistakenly reading BookCreate(10) or MoveBook.hlc(30) which are both < 50!
    assert!(matches!(
        w.apply_and_fold(&cas, &env(102, 10, hlc(10, 0, 3), LibraryCommand::AddBook {
            book_id: b_m2, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("BeforeRename"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(103, 50, hlc(50, 0, 2), LibraryCommand::AddBook {
            book_id: b_occ2, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("Shared2"), group_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(104, 80, hlc(80, 0, 3), LibraryCommand::SetBookTitle {
            book_id: b_m2, title: title("Shared2"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_m2)), Some(hlc(80, 0, 3)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookGroup(b_m2)), Some(hlc(10, 0, 3)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(105, 85, hlc(30, 0, 3), LibraryCommand::MoveBook {
            book_id: b_m2, group_id: Some(g1),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.books[&b_occ2].title, title("Shared2"));
    assert_eq!(w.snapshot.books[&b_m2].group_id, Some(g1));
    assert_eq!(w.snapshot.books[&b_m2].title, title("Shared2 (1)"), "preserved BookTitle HLC 80 > 50 must yield");
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_m2)), Some(hlc(80, 0, 3)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookGroup(b_m2)), Some(hlc(30, 0, 3)));

    // State ② GroupResurrection on MoveBook targeting RichGroupTombstone
    w.tombstones.rich_groups.insert(g_tomb, RichGroupTombstone {
        group_id: g_tomb, deleted_hlc: hlc(60, 0, 1), last_name: gname("Revived"),
        last_parent_id: None, last_created_at: ts(5), last_updated_at: ts(6),
        last_archive_state: ArchiveState::Active,
    });
    w.attr_hlc.insert(AttrKey::GroupName(g_tomb), hlc(5, 0, 1));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(12, 110, hlc(110, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: Some(g_tomb) })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::GroupResurrection, effect: Some(_) }
    ));
    assert!(w.snapshot.groups.contains_key(&g_tomb));
    assert!(!w.tombstones.rich_groups.contains_key(&g_tomb));
    assert_eq!(w.snapshot.books[&b1].group_id, Some(g_tomb));

    // Zero premature resurrection guard: stale/equal HLC MoveBook and deleted-book MoveBook targeting
    // an un-resurrected RichGroupTombstone MUST NOT resurrect g_tomb_unused.
    w.tombstones.rich_groups.insert(g_tomb_unused, RichGroupTombstone {
        group_id: g_tomb_unused, deleted_hlc: hlc(61, 0, 1), last_name: gname("NeverRevive"),
        last_parent_id: None, last_created_at: ts(5), last_updated_at: ts(6),
        last_archive_state: ArchiveState::Active,
    });
    w.attr_hlc.insert(AttrKey::GroupName(g_tomb_unused), hlc(5, 0, 1));
    let before_stale_tomb_move = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(121, 115, hlc(100, 0, 1), LibraryCommand::MoveBook {
            book_id: b1, group_id: Some(g_tomb_unused),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(122, 116, hlc(110, 0, 1), LibraryCommand::MoveBook {
            book_id: b1, group_id: Some(g_tomb_unused),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_stale_tomb_move);
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb_unused));
    assert!(!w.snapshot.groups.contains_key(&g_tomb_unused));

    // State ② DeleteWinsAbsorbed when moving a deleted book (including targeting RichGroupTombstone)
    assert!(matches!(
        w.apply_and_fold(&cas, &env(13, 120, hlc(120, 0, 1), LibraryCommand::DeleteBook { book_id: b1 })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(
        w.apply_and_fold(&cas, &env(14, 130, hlc(130, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(141, 135, hlc(135, 0, 1), LibraryCommand::MoveBook {
            book_id: b1, group_id: Some(g_tomb_unused),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb_unused));
    assert!(!w.snapshot.groups.contains_key(&g_tomb_unused));
}

#[test]
fn row5_and_row6_archive_and_delete_book_subtable_purge_and_slot_release() {
    let b1 = book_id(20);
    let b_epub = book_id(21);
    let b_reuse = book_id(22);
    let b_missing = book_id(99);
    let g1 = group_id(20);
    let t1 = tag_id(20);
    let bm1 = bookmark_id(20);
    let sp1 = span_id(20);
    let h_pdf = hash(8);
    let h_epub = hash(9);
    let cas = InMemoryCas::default()
        .with_entry(h_pdf, BookType::Pdf, fsize(256))
        .with_entry(h_epub, BookType::Epub, fsize(512));
    let mut w = KernelWorld::default();

    // State ③ unknown B on ArchiveBook & DeleteBook
    assert_eq!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::ArchiveBook { book_id: b_missing, archived: true })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::DeleteBook { book_id: b_missing })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );

    // Seed group, tag, PDF book (metadata + tag binding + bookmark), and EPUB book (span)
    assert!(matches!(
        w.apply_and_fold(&cas, &env(3, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("Vault"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(4, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: t1, name: tname("Fav"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(5, 20, hlc(20, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h_pdf, book_type: BookType::Pdf, file_size: fsize(256),
            page_count: PageCount::new(4), title: title("SlotFree"), group_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(6, 25, hlc(25, 0, 1), LibraryCommand::SetBookMetadata {
            book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("Sub".into()).unwrap())),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(7, 26, hlc(26, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t1, value: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(8, 27, hlc(27, 0, 1), LibraryCommand::AddBookmark {
            bookmark_id: bm1, book_id: b1, locator: pdf_bookmark_locator(1), progression: None, label: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(9, 22, hlc(22, 0, 1), LibraryCommand::AddBook {
            book_id: b_epub, file_hash: h_epub, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(5), title: title("WithSpan"), group_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(10, 28, hlc(28, 0, 1), LibraryCommand::AddBookSpan {
            span_id: sp1, book_id: b_epub,
            locator: epub_highlight_locator("c1.xhtml", "epubcfi(/6/2,/1:0,/1:4)"),
            progression: None, quote: SpanQuote::parse("q".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(w.snapshot.book_metadata.contains_key(&b1));
    assert!(w.snapshot.book_tags.contains_key(&(b1, t1)));
    assert!(w.snapshot.bookmarks.contains_key(&bm1));
    assert!(w.snapshot.spans.contains_key(&sp1));

    // Row 5 ArchiveBook: State ① true -> State ② Stale (<=) -> State ① false -> max(occurred_at, created_at) clamp
    assert!(matches!(
        w.apply_and_fold(&cas, &env(11, 40, hlc(40, 0, 1), LibraryCommand::ArchiveBook { book_id: b1, archived: true })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Archived { archived_at: ts(40) });
    assert_eq!(
        w.apply_and_fold(&cas, &env(12, 45, hlc(35, 0, 1), LibraryCommand::ArchiveBook { book_id: b1, archived: false })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(13, 45, hlc(40, 0, 1), LibraryCommand::ArchiveBook { book_id: b1, archived: false })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert!(matches!(
        w.apply_and_fold(&cas, &env(14, 50, hlc(50, 0, 1), LibraryCommand::ArchiveBook { book_id: b1, archived: false })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Active);
    assert_eq!(w.snapshot.books[&b1].created_at, ts(20));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(50));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(15, 5, hlc(55, 0, 1), LibraryCommand::ArchiveBook { book_id: b1, archived: true })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Archived { archived_at: ts(20) });
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(50));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(16, 60, hlc(60, 0, 1), LibraryCommand::ArchiveBook { book_id: b1, archived: false })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Active);
    assert_eq!(w.snapshot.books[&b1].created_at, ts(20));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(60));

    // Row 6 DeleteBook: erases BookSlice subtables + book_directory + clears BookSlice HLC + releases title slot
    match w.apply_and_fold(&cas, &env(17, 70, hlc(70, 0, 1), LibraryCommand::DeleteBook { book_id: b1 })) {
        AdjudicationOutcome::OrthogonalMerge(eff) => {
            assert!(eff.hlc_delta.cleared_scopes.contains(&AttrClearScope::BookSlice(b1)));
        }
        other => panic!("expected OrthogonalMerge on live DeleteBook(b1), got {other:?}"),
    }
    assert!(!w.snapshot.books.contains_key(&b1));
    assert!(!w.snapshot.book_directory.contains_key(&b1));
    assert!(!w.snapshot.book_metadata.contains_key(&b1));
    assert!(!w.snapshot.book_tags.contains_key(&(b1, t1)));
    assert!(!w.snapshot.bookmarks.contains_key(&bm1));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b1)), None);
    assert_eq!(w.attr_hlc.get(AttrKey::BookSubtitle(b1)), None);
    assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b1, tag_id: t1 }), None);
    assert_eq!(w.attr_hlc.get(AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm1 }), None);
    assert_eq!(w.tombstones.books.get(&b1), Some(&hlc(70, 0, 1)));

    match w.apply_and_fold(&cas, &env(18, 72, hlc(72, 0, 1), LibraryCommand::DeleteBook { book_id: b_epub })) {
        AdjudicationOutcome::OrthogonalMerge(eff) => {
            assert!(eff.hlc_delta.cleared_scopes.contains(&AttrClearScope::BookSlice(b_epub)));
        }
        other => panic!("expected OrthogonalMerge on live DeleteBook(b_epub), got {other:?}"),
    }
    assert!(!w.snapshot.books.contains_key(&b_epub));
    assert!(!w.snapshot.book_directory.contains_key(&b_epub));
    assert!(!w.snapshot.spans.contains_key(&sp1));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_epub)), None);
    assert_eq!(w.attr_hlc.get(AttrKey::SpanCreate { book_id: b_epub, span_id: sp1 }), None);
    assert_eq!(w.tombstones.books.get(&b_epub), Some(&hlc(72, 0, 1)));

    // Title slot released -> new book with exact same title in same group lands as State ① without split!
    assert!(matches!(
        w.apply_and_fold(&cas, &env(19, 75, hlc(75, 0, 1), LibraryCommand::AddBook {
            book_id: b_reuse, file_hash: h_pdf, book_type: BookType::Pdf, file_size: fsize(256),
            page_count: PageCount::new(4), title: title("SlotFree"), group_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b_reuse].title, title("SlotFree"));

    // Duplicate DeleteBook (HLC.max) & late ArchiveBook on Tombstone::Book -> State ② DeleteWinsAbsorbed
    assert!(matches!(
        w.apply_and_fold(&cas, &env(20, 80, hlc(80, 0, 1), LibraryCommand::DeleteBook { book_id: b1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w.tombstones.books.get(&b1), Some(&hlc(80, 0, 1)));
    let before_dup_le = w.clone();
    assert!(matches!(
        w.apply_and_fold(&cas, &env(21, 81, hlc(65, 0, 1), LibraryCommand::DeleteBook { book_id: b1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w, before_dup_le, "duplicate DeleteBook with env.hlc < deleted_hlc must not alter state");
    assert!(matches!(
        w.apply_and_fold(&cas, &env(211, 82, hlc(80, 0, 1), LibraryCommand::DeleteBook { book_id: b1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w, before_dup_le, "duplicate DeleteBook with env.hlc == deleted_hlc must not alter state");
    assert_eq!(w.tombstones.books.get(&b1), Some(&hlc(80, 0, 1)));
    assert_eq!(
        w.apply_and_fold(&cas, &env(22, 90, hlc(90, 0, 1), LibraryCommand::ArchiveBook { book_id: b1, archived: true })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
}
