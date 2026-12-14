mod common;

use common::{
    InMemoryCas, KernelWorld, book_id, bookmark_id, cmd_id, env, epub_highlight_locator, fsize,
    gname, group_id, hash, highlight_appearance, hlc, pdf_bookmark_locator, span_id, tag_id,
    tcolor, title, tname, ts, tval,
};
use shiro_domain::{
    ArchiveState, BookSubtitle, BookType, BookmarkLabel, PageCount, SpanQuote, TagValueRule,
    Timestamp,
};
use shiro_protocol::{AttrKey, BookMetadataFieldPatch, CommandEnvelope, DepKind, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind};

/// Mirrors Rule G-5(3) enqueue lower-bound rule: strictly scans ONLY `DepKind::HardPrecondition` edges.
fn compute_enqueued_occurred_at(local_now: Timestamp, parent_edges: &[(DepKind, Timestamp)]) -> Timestamp {
    parent_edges
        .iter()
        .filter(|(kind, _)| matches!(kind, DepKind::HardPrecondition))
        .fold(local_now, |acc, (_, parent_ts)| acc.max(*parent_ts))
}

#[test]
fn tri_temporal_lower_bound_only_crosses_hard_precondition_and_updated_at_is_monotonic() {
    let clamped = compute_enqueued_occurred_at(
        ts(900),
        &[(DepKind::HardPrecondition, ts(1_000)), (DepKind::OrderingBarrier, ts(9_999_999))],
    );
    assert_eq!(clamped, ts(1_000), "occurred_at must clamp to HardPrecondition only, never OrderingBarrier");
    let local_wins = compute_enqueued_occurred_at(
        ts(2_000),
        &[(DepKind::HardPrecondition, ts(1_000)), (DepKind::OrderingBarrier, ts(9_999_999))],
    );
    assert_eq!(local_wins, ts(2_000));

    let b1 = book_id(1);
    let h1 = hash(1);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(500));
    let mut w = KernelWorld::default();

    let add_cmd = CommandEnvelope {
        command_id: cmd_id(1),
        precondition_cmd_ids: Vec::new(),
        occurred_at: ts(1_000),
        hlc: hlc(1_000, 0, 1),
        command: LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(500),
            page_count: PageCount::new(10), title: title("Mono"), group_id: None,
        },
    };
    assert!(matches!(w.apply_and_fold(&cas, &add_cmd), AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w.snapshot.books[&b1].created_at, ts(1_000));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(1_000));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Active);

    // Higher HLC with older occurred_at (500 < 1000) MUST NOT regress updated_at
    let meta_cmd = CommandEnvelope {
        command_id: cmd_id(2),
        precondition_cmd_ids: vec![cmd_id(1)],
        occurred_at: ts(500),
        hlc: hlc(1_100, 0, 2),
        command: LibraryCommand::SetBookMetadata {
            book_id: b1,
            patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("Sub".to_string()).unwrap())),
        },
    };
    assert!(matches!(w.apply_and_fold(&cas, &meta_cmd), AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w.snapshot.books[&b1].created_at, ts(1_000));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(1_000));

    // Newer occurred_at advances updated_at monotonically while created_at never changes
    let rename_cmd = CommandEnvelope {
        command_id: cmd_id(3),
        precondition_cmd_ids: vec![cmd_id(1)],
        occurred_at: ts(1_500),
        hlc: hlc(1_200, 0, 2),
        command: LibraryCommand::SetBookTitle { book_id: b1, title: title("MonoRenamed") },
    };
    assert!(matches!(w.apply_and_fold(&cas, &rename_cmd), AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w.snapshot.books[&b1].created_at, ts(1_000));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(1_500));

    // Higher HLC SetBookTitle with older occurred_at (800 < 1500) MUST NOT regress updated_at
    assert!(matches!(
        w.apply_and_fold(&cas, &env(301, 800, hlc(1_250, 0, 2), LibraryCommand::SetBookTitle {
            book_id: b1, title: title("MonoRenamedOlderTs"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].title, title("MonoRenamedOlderTs"));
    assert_eq!(w.snapshot.books[&b1].created_at, ts(1_000));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(1_500));

    // Group: RenameGroup, MoveGroup, ArchiveGroup(false) monotonic updated_at non-regression (occurred_at < updated_at)
    let (g1, g_parent) = (group_id(50), group_id(51));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(10, 1_000, hlc(1_000, 0, 1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("GrpA"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(11, 1_000, hlc(1_000, 0, 1), LibraryCommand::CreateGroup {
            group_id: g_parent, name: gname("GrpParent"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    // Higher HLC MoveBook & ArchiveBook(false) with older occurred_at (< 1500) MUST NOT regress book.updated_at
    assert!(matches!(
        w.apply_and_fold(&cas, &env(302, 750, hlc(1_260, 0, 2), LibraryCommand::MoveBook {
            book_id: b1, group_id: Some(g_parent),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].group_id, Some(g_parent));
    assert_eq!(w.snapshot.books[&b1].created_at, ts(1_000));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(1_500));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(303, 1_200, hlc(1_270, 0, 2), LibraryCommand::ArchiveBook {
            book_id: b1, archived: true,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Archived { archived_at: ts(1_200) });
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(1_500));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(304, 650, hlc(1_280, 0, 2), LibraryCommand::ArchiveBook {
            book_id: b1, archived: false,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Active);
    assert_eq!(w.snapshot.books[&b1].created_at, ts(1_000));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(1_500));

    assert_eq!(w.snapshot.groups[&g1].created_at, ts(1_000));
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(1_000));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(12, 1_400, hlc(1_100, 0, 1), LibraryCommand::RenameGroup {
            group_id: g1, name: gname("GrpA2"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(1_400));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(13, 800, hlc(1_200, 0, 2), LibraryCommand::RenameGroup {
            group_id: g1, name: gname("GrpA3"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].created_at, ts(1_000));
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(1_400));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(14, 900, hlc(1_300, 0, 2), LibraryCommand::MoveGroup {
            group_id: g1, parent_id: Some(g_parent),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].created_at, ts(1_000));
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(1_400));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(305, 1_200, hlc(1_350, 0, 2), LibraryCommand::ArchiveGroup {
            group_id: g1, archived: true,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Archived { archived_at: ts(1_200) });
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(1_400));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(306, 700, hlc(1_360, 0, 2), LibraryCommand::ArchiveGroup {
            group_id: g1, archived: false,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Active);
    assert_eq!(w.snapshot.groups[&g1].created_at, ts(1_000));
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(1_400));

    // Tag: RenameTag / RecolorTag / MoveTag monotonic updated_at non-regression
    let (t1, t_parent) = (tag_id(50), tag_id(51));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(15, 1_000, hlc(1_000, 0, 1), LibraryCommand::CreateTag {
            tag_id: t1, name: tname("TagA"), parent_id: None,
            color: tcolor("#112233"), value_rule: TagValueRule::FreeText,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(16, 1_000, hlc(1_000, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_parent, name: tname("TagParent"), parent_id: None,
            color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t1].created_at, ts(1_000));
    assert_eq!(w.snapshot.tags[&t1].updated_at, ts(1_000));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(17, 1_300, hlc(1_100, 0, 1), LibraryCommand::RenameTag {
            tag_id: t1, name: tname("TagA2"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t1].updated_at, ts(1_300));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(18, 700, hlc(1_200, 0, 2), LibraryCommand::RenameTag {
            tag_id: t1, name: tname("TagA3"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(19, 600, hlc(1_300, 0, 2), LibraryCommand::RecolorTag {
            tag_id: t1, color: tcolor("#445566"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(20, 500, hlc(1_400, 0, 2), LibraryCommand::MoveTag {
            tag_id: t1, parent_id: Some(t_parent),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t1].created_at, ts(1_000));
    assert_eq!(w.snapshot.tags[&t1].updated_at, ts(1_300));
    // Forward advancement (occurred_at > max_time) for RecolorTag & non-cycle State ① MoveTag
    assert!(matches!(
        w.apply_and_fold(&cas, &env(307, 1_600, hlc(1_450, 0, 1), LibraryCommand::RecolorTag {
            tag_id: t1, color: tcolor("#556677"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t1].created_at, ts(1_000));
    assert_eq!(w.snapshot.tags[&t1].updated_at, ts(1_600));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(308, 1_700, hlc(1_500, 0, 1), LibraryCommand::MoveTag {
            tag_id: t1, parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t1].created_at, ts(1_000));
    assert_eq!(w.snapshot.tags[&t1].updated_at, ts(1_700));

    // BookTag / Bookmark / BookSpan monotonic updated_at non-regression + fresh re-attach init
    assert!(matches!(
        w.apply_and_fold(&cas, &env(21, 1_000, hlc(1_000, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t1, value: Some(tval("v1")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t1)].created_at, ts(1_000));
    assert_eq!(w.snapshot.book_tags[&(b1, t1)].updated_at, ts(1_000));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(22, 1_500, hlc(1_100, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t1, value: Some(tval("v2")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t1)].created_at, ts(1_000));
    assert_eq!(w.snapshot.book_tags[&(b1, t1)].updated_at, ts(1_500));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(23, 900, hlc(1_200, 0, 2), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t1, value: Some(tval("v3")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t1)].created_at, ts(1_000));
    assert_eq!(w.snapshot.book_tags[&(b1, t1)].updated_at, ts(1_500));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(24, 1_600, hlc(1_300, 0, 1), LibraryCommand::DetachBookTag {
            book_id: b1, tag_id: t1,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(25, 1_700, hlc(1_400, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t1, value: Some(tval("reborn")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t1)].created_at, ts(1_700));
    assert_eq!(w.snapshot.book_tags[&(b1, t1)].updated_at, ts(1_700));

    let (bm_m, sp_m) = (bookmark_id(50), span_id(50));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(26, 1_000, hlc(1_000, 0, 1), LibraryCommand::AddBookmark {
            bookmark_id: bm_m, book_id: b1, locator: pdf_bookmark_locator(1), progression: None, label: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.bookmarks[&bm_m].created_at, ts(1_000));
    assert_eq!(w.snapshot.bookmarks[&bm_m].updated_at, ts(1_000));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(27, 1_500, hlc(1_100, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b1, bookmark_id: bm_m, label: Some(BookmarkLabel::parse("L1".into()).unwrap()),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(28, 700, hlc(1_200, 0, 2), LibraryCommand::UpdateBookmarkLabel {
            book_id: b1, bookmark_id: bm_m, label: Some(BookmarkLabel::parse("L2".into()).unwrap()),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.bookmarks[&bm_m].created_at, ts(1_000));
    assert_eq!(w.snapshot.bookmarks[&bm_m].updated_at, ts(1_500));

    assert!(matches!(
        w.apply_and_fold(&cas, &env(29, 1_000, hlc(1_000, 0, 1), LibraryCommand::AddBookSpan {
            span_id: sp_m, book_id: b1,
            locator: epub_highlight_locator("c1.xhtml", "epubcfi(/6/2,/1:0,/1:4)"),
            progression: None, quote: SpanQuote::parse("q".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.spans[&sp_m].created_at, ts(1_000));
    assert_eq!(w.snapshot.spans[&sp_m].updated_at, ts(1_000));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(30, 1_500, hlc(1_100, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp_m, appearance: highlight_appearance("#00FF0080"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(31, 700, hlc(1_200, 0, 2), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp_m, appearance: highlight_appearance("#0000FF80"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.spans[&sp_m].created_at, ts(1_000));
    assert_eq!(w.snapshot.spans[&sp_m].updated_at, ts(1_500));
}

#[test]
fn archive_book_and_group_clamp_to_created_at_and_decouple_archived_at_from_updated_at() {
    let (b1, g1, g_clamp) = (book_id(80), group_id(80), group_id(81));
    let h1 = hash(8);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(256));
    let mut w = KernelWorld::default();

    // Seed Book & Group at created_at = 100, advance updated_at to 300
    let _ = w.apply_and_fold(&cas, &env(1, 100, hlc(100, 0, 1), LibraryCommand::AddBook {
        book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(256),
        page_count: PageCount::new(4), title: title("DecoupleBook"), group_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 300, hlc(110, 0, 1), LibraryCommand::SetBookTitle {
        book_id: b1, title: title("DecoupleBookV2"),
    }));
    let _ = w.apply_and_fold(&cas, &env(3, 100, hlc(100, 0, 1), LibraryCommand::CreateGroup {
        group_id: g1, name: gname("DecoupleGroup"), parent_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(4, 300, hlc(110, 0, 1), LibraryCommand::RenameGroup {
        group_id: g1, name: gname("DecoupleGroupV2"),
    }));
    let _ = w.apply_and_fold(&cas, &env(5, 100, hlc(100, 0, 1), LibraryCommand::CreateGroup {
        group_id: g_clamp, name: gname("ClampGroup"), parent_id: None,
    }));

    // ArchiveGroup(true) with occurred_at (50) < created_at (100) clamps archived_at to created_at (100)
    assert!(matches!(
        w.apply_and_fold(&cas, &env(6, 50, hlc(120, 0, 1), LibraryCommand::ArchiveGroup {
            group_id: g_clamp, archived: true,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g_clamp].archive_state, ArchiveState::Archived { archived_at: ts(100) });
    assert_eq!(w.snapshot.groups[&g_clamp].updated_at, ts(100));

    // Decoupling window: created_at (100) < occurred_at (200) < updated_at (300)
    // archived_at MUST equal max(200, 100) == 200 (NOT max(200, 300) == 300), while updated_at stays 300!
    assert!(matches!(
        w.apply_and_fold(&cas, &env(7, 200, hlc(120, 0, 2), LibraryCommand::ArchiveBook {
            book_id: b1, archived: true,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].created_at, ts(100));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Archived { archived_at: ts(200) });
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(300));

    assert!(matches!(
        w.apply_and_fold(&cas, &env(8, 200, hlc(120, 0, 2), LibraryCommand::ArchiveGroup {
            group_id: g1, archived: true,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].created_at, ts(100));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Archived { archived_at: ts(200) });
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(300));
}

#[test]
fn passive_bystander_name_split_emits_rename_books_title_only_and_keeps_all_timestamps_untouched() {
    let (b_bystander, b_preemptor) = (book_id(2), book_id(1));
    let h1 = hash(2);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Pdf, fsize(300));
    let mut w = KernelWorld::default();

    let _ = w.apply_and_fold(&cas, &env(1, 100, hlc(200, 0, 2), LibraryCommand::AddBook {
        book_id: b_bystander, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(300),
        page_count: PageCount::new(3), title: title("Shared"), group_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 150, hlc(210, 0, 2), LibraryCommand::ArchiveBook {
        book_id: b_bystander, archived: true,
    }));
    let _ = w.apply_and_fold(&cas, &env(3, 160, hlc(220, 0, 2), LibraryCommand::SetBookMetadata {
        book_id: b_bystander,
        patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("KeepMe".to_string()).unwrap())),
    }));
    let snap_before = w.snapshot.books[&b_bystander].clone();
    assert_eq!(snap_before.updated_at, ts(160));
    assert_eq!(snap_before.archive_state, ArchiveState::Archived { archived_at: ts(150) });
    let title_hlc_before = w.attr_hlc.get(AttrKey::BookTitle(b_bystander));

    match w.apply_and_fold(&cas, &env(4, 9_999, hlc(50, 0, 1), LibraryCommand::AddBook {
        book_id: b_preemptor, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(300),
        page_count: PageCount::new(3), title: title("Shared"), group_id: None,
    })) {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(eff) } => {
            let m = eff.slice_delta.as_ref().expect("slice_delta required");
            assert!(m.rename_books_title_only.contains(&(b_bystander, title("Shared (1)"))));
            assert!(m.upsert_books.iter().all(|b| b.id != b_bystander));
        }
        other => panic!("expected NameSplit with rename_books_title_only, got {other:?}"),
    }
    let snap_after = &w.snapshot.books[&b_bystander];
    assert_eq!(snap_after.title, title("Shared (1)"));
    assert_eq!(w.snapshot.book_directory.get(&b_bystander), Some(&(None, title("Shared (1)"))));
    assert_eq!(snap_after.created_at, snap_before.created_at);
    assert_eq!(snap_after.updated_at, snap_before.updated_at);
    assert_eq!(snap_after.archive_state, snap_before.archive_state);
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_bystander)), title_hlc_before);

    // Bystander Group & Tag passive bumps preserve timestamps, archive_state & NameField watermarks
    let (g_by, g_pre) = (group_id(2), group_id(1));
    let _ = w.apply_and_fold(&cas, &env(5, 100, hlc(200, 0, 2), LibraryCommand::CreateGroup {
        group_id: g_by, name: gname("Folder"), parent_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(6, 120, hlc(210, 0, 2), LibraryCommand::ArchiveGroup {
        group_id: g_by, archived: true,
    }));
    let g_before = w.snapshot.groups[&g_by].clone();
    let g_name_hlc = w.attr_hlc.get(AttrKey::GroupName(g_by));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(7, 8_888, hlc(50, 0, 1), LibraryCommand::CreateGroup {
            group_id: g_pre, name: gname("Folder"), parent_id: None,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.groups[&g_by].name, gname("Folder (1)"));
    assert_eq!(w.snapshot.groups[&g_by].created_at, g_before.created_at);
    assert_eq!(w.snapshot.groups[&g_by].updated_at, g_before.updated_at);
    assert_eq!(w.snapshot.groups[&g_by].archive_state, g_before.archive_state);
    assert_eq!(w.attr_hlc.get(AttrKey::GroupName(g_by)), g_name_hlc);

    let (t_by, t_pre) = (tag_id(2), tag_id(1));
    let _ = w.apply_and_fold(&cas, &env(8, 100, hlc(200, 0, 2), LibraryCommand::CreateTag {
        tag_id: t_by, name: tname("Label"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
    }));
    let t_before = w.snapshot.tags[&t_by].clone();
    let t_name_hlc = w.attr_hlc.get(AttrKey::TagName(t_by));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(9, 7_777, hlc(50, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_pre, name: tname("Label"), parent_id: None, color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.tags[&t_by].name, tname("Label (1)"));
    assert_eq!(w.snapshot.tags[&t_by].created_at, t_before.created_at);
    assert_eq!(w.snapshot.tags[&t_by].updated_at, t_before.updated_at);
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_by)), t_name_hlc);
}

#[test]
fn rule_g9_archive_visibility_flip_is_orthogonal_to_metadata_and_zero_write_lock_for_books_and_groups() {
    let (b1, b_pdf, g1, g2, t1) = (book_id(10), book_id(11), group_id(10), group_id(11), tag_id(10));
    let (h_epub, h_pdf) = (hash(5), hash(6));
    let cas = InMemoryCas::default()
        .with_entry(h_epub, BookType::Epub, fsize(256))
        .with_entry(h_pdf, BookType::Pdf, fsize(512));
    let mut w = KernelWorld::default();

    let _ = w.apply_and_fold(&cas, &env(1, 100, hlc(100, 0, 1), LibraryCommand::CreateGroup {
        group_id: g1, name: gname("ArcGrp"), parent_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 100, hlc(100, 0, 1), LibraryCommand::CreateGroup {
        group_id: g2, name: gname("TargetParent"), parent_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(3, 100, hlc(100, 0, 1), LibraryCommand::AddBook {
        book_id: b1, file_hash: h_epub, book_type: BookType::Epub, file_size: fsize(256),
        page_count: PageCount::new(2), title: title("ArcBook"), group_id: Some(g1),
    }));
    let _ = w.apply_and_fold(&cas, &env(4, 100, hlc(100, 0, 1), LibraryCommand::AddBook {
        book_id: b_pdf, file_hash: h_pdf, book_type: BookType::Pdf, file_size: fsize(512),
        page_count: PageCount::new(5), title: title("ArcPdfBook"), group_id: Some(g1),
    }));
    let _ = w.apply_and_fold(&cas, &env(5, 100, hlc(100, 0, 1), LibraryCommand::CreateTag {
        tag_id: t1, name: tname("Flag"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
    }));

    // Archive books with occurred_at < created_at -> archived_at clamps to max(occurred_at, created_at) == 100
    for (seq, bid) in [(6, b1), (7, b_pdf)] {
        assert!(matches!(
            w.apply_and_fold(&cas, &env(seq, 50, hlc(110, 0, 1), LibraryCommand::ArchiveBook { book_id: bid, archived: true })),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        assert_eq!(w.snapshot.books[&bid].archive_state, ArchiveState::Archived { archived_at: ts(100) });
    }

    // Orthogonal mutations on ALREADY-ARCHIVED books MUST succeed (zero AlreadyArchived lock) & NEVER touch archived_at
    assert!(matches!(
        w.apply_and_fold(&cas, &env(8, 300, hlc(120, 0, 1), LibraryCommand::SetBookTitle { book_id: b1, title: title("ArcBookEdited") })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(9, 350, hlc(130, 0, 1), LibraryCommand::SetBookMetadata {
            book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("MetaOk".to_string()).unwrap())),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(350));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Archived { archived_at: ts(100) });
    assert!(matches!(
        w.apply_and_fold(&cas, &env(10, 355, hlc(135, 0, 1), LibraryCommand::MoveBook { book_id: b1, group_id: Some(g2) })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(11, 360, hlc(140, 0, 1), LibraryCommand::AttachBookTag { book_id: b1, tag_id: t1, value: None })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(12, 370, hlc(150, 0, 1), LibraryCommand::AddBookmark {
            bookmark_id: bookmark_id(1), book_id: b_pdf, locator: pdf_bookmark_locator(1), progression: None, label: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(13, 375, hlc(155, 0, 1), LibraryCommand::AddBookSpan {
            span_id: span_id(1), book_id: b1,
            locator: epub_highlight_locator("c1.xhtml", "epubcfi(/6/2,/1:0,/1:4)"),
            progression: None, quote: SpanQuote::parse("q".to_string()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Archived { archived_at: ts(100) });
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(355));
    assert_eq!(w.attr_hlc.get(AttrKey::BookArchive(b1)), Some(hlc(110, 0, 1)));
    assert_eq!(w.snapshot.books[&b_pdf].archive_state, ArchiveState::Archived { archived_at: ts(100) });
    assert_eq!(w.snapshot.books[&b_pdf].updated_at, ts(100));
    assert_eq!(w.attr_hlc.get(AttrKey::BookArchive(b_pdf)), Some(hlc(110, 0, 1)));

    // Remaining Rule G-9(1) mutations on ALREADY-ARCHIVED books: DetachBookTag, UpdateBookmarkLabel,
    // RestyleBookSpan, DeleteBookmark, DeleteBookSpan -> all State ① & never touch book archived_at
    assert!(matches!(
        w.apply_and_fold(&cas, &env(131, 380, hlc(156, 0, 1), LibraryCommand::DetachBookTag { book_id: b1, tag_id: t1 })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(132, 381, hlc(157, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b_pdf, bookmark_id: bookmark_id(1), label: Some(BookmarkLabel::parse("ArcLabel".into()).unwrap()),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(133, 382, hlc(158, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: span_id(1), appearance: highlight_appearance("#00FFAA80"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(134, 383, hlc(159, 0, 1), LibraryCommand::DeleteBookmark {
            book_id: b_pdf, bookmark_id: bookmark_id(1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(135, 384, hlc(159, 1, 1), LibraryCommand::DeleteBookSpan {
            book_id: b1, span_id: span_id(1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Archived { archived_at: ts(100) });
    assert_eq!(w.snapshot.books[&b_pdf].archive_state, ArchiveState::Archived { archived_at: ts(100) });

    // Unarchive book flips back to Active without disturbing metadata HLCs and advances updated_at
    assert!(matches!(
        w.apply_and_fold(&cas, &env(14, 400, hlc(160, 0, 1), LibraryCommand::ArchiveBook { book_id: b1, archived: false })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b1].archive_state, ArchiveState::Active);
    assert_eq!(w.snapshot.books[&b1].created_at, ts(100));
    assert_eq!(w.snapshot.books[&b1].updated_at, ts(400));
    assert_eq!(w.attr_hlc.get(AttrKey::BookSubtitle(b1)), Some(hlc(130, 0, 1)));

    // Archive group g1 -> RenameGroup, MoveGroup, AND inbound AddBook/MoveBook/CreateGroup/MoveGroup
    // targeting ALREADY-ARCHIVED parent g1 MUST succeed (zero write lock) & preserve g1.archive_state
    assert!(matches!(
        w.apply_and_fold(&cas, &env(15, 410, hlc(170, 0, 1), LibraryCommand::ArchiveGroup { group_id: g1, archived: true })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Archived { archived_at: ts(410) });
    assert!(matches!(
        w.apply_and_fold(&cas, &env(16, 450, hlc(180, 0, 1), LibraryCommand::RenameGroup { group_id: g1, name: gname("ArcGrpRenamed") })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].name, gname("ArcGrpRenamed"));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Archived { archived_at: ts(410) });
    assert!(matches!(
        w.apply_and_fold(&cas, &env(17, 480, hlc(190, 0, 1), LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g2) })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].parent_id, Some(g2));
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(480));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Archived { archived_at: ts(410) });
    assert_eq!(w.attr_hlc.get(AttrKey::GroupArchive(g1)), Some(hlc(170, 0, 1)));

    let (b_into_arc, g_child_arc, g_move_into_arc) = (book_id(12), group_id(12), group_id(13));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(18, 490, hlc(195, 0, 1), LibraryCommand::CreateGroup {
            group_id: g_move_into_arc, name: gname("ToMoveIntoArc"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(19, 495, hlc(200, 0, 1), LibraryCommand::AddBook {
            book_id: b_into_arc, file_hash: h_epub, book_type: BookType::Epub, file_size: fsize(256),
            page_count: PageCount::new(1), title: title("AddedToArc"), group_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(20, 496, hlc(201, 0, 1), LibraryCommand::MoveBook {
            book_id: b1, group_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(21, 497, hlc(202, 0, 1), LibraryCommand::CreateGroup {
            group_id: g_child_arc, name: gname("ChildInArc"), parent_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(22, 498, hlc(203, 0, 1), LibraryCommand::MoveGroup {
            group_id: g_move_into_arc, parent_id: Some(g1),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.books[&b_into_arc].group_id, Some(g1));
    assert_eq!(w.snapshot.books[&b1].group_id, Some(g1));
    assert_eq!(w.snapshot.groups[&g_child_arc].parent_id, Some(g1));
    assert_eq!(w.snapshot.groups[&g_move_into_arc].parent_id, Some(g1));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Archived { archived_at: ts(410) });
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(480));
}
