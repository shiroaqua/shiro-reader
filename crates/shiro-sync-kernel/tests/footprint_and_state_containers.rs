mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{
    InMemoryCas, KernelWorld, book_id, bookmark_id, env, epub_highlight_locator, fsize, gname,
    group_id, hash, highlight_appearance, hlc, pdf_bookmark_locator, span_id, tag_id, tcolor,
    title, tname, ts,
};
use shiro_domain::{
    AnnotationId, ArchiveState, BookId, BookSnapshot, BookSubtitle, BookTitle, BookType, GroupId,
    PageCount, SpanQuote, TagId, TagValueRule,
};
use shiro_protocol::{
    AttrKey, BookMetadataFieldPatch, LibraryCommand, RichGroupTombstone, TagTombstone, Tombstone,
};
use shiro_sync_kernel::{
    AdjudicationOutcome, AttrClearScope, AttrHlcMap, DomainSliceSnapshot, FootprintTopologyLookup,
    HlcDelta, ReconciliationKind, SliceMutation, StateSliceId, TombstoneDelta, TombstoneSet,
    compute_footprint,
};

#[derive(Default)]
struct InMemoryTopology {
    books: BTreeMap<BookId, (Option<GroupId>, BookTitle)>,
    tag_books: BTreeMap<TagId, Vec<BookId>>,
}

impl FootprintTopologyLookup for InMemoryTopology {
    fn live_books_in_group(&self, group_id: Option<GroupId>) -> Vec<(BookId, BookTitle)> {
        self.books
            .iter()
            .filter(|(_, (g, _))| *g == group_id)
            .map(|(&id, (_, t))| (id, t.clone()))
            .collect()
    }

    fn book_group_and_title(&self, id: BookId) -> Option<(Option<GroupId>, BookTitle)> {
        self.books.get(&id).cloned()
    }

    fn live_book_ids_with_tag(&self, tid: TagId) -> Vec<BookId> {
        self.tag_books.get(&tid).cloned().unwrap_or_default()
    }
}

fn slices(items: impl IntoIterator<Item = StateSliceId>) -> BTreeSet<StateSliceId> {
    items.into_iter().collect()
}

#[test]
fn compute_footprint_expands_canonical_stem_chain_without_polluting_unrelated_books() {
    use StateSliceId::{BookSlice, GroupTree, TagTree};

    let (g1, g2, t1) = (group_id(1), group_id(2), tag_id(1));
    let (b_root_a, b_root_other) = (book_id(1), book_id(2));
    let (b_g1_dune, b_g1_dune1, b_g1_other) = (book_id(3), book_id(4), book_id(5));
    let (b_g2_dune, b_new) = (book_id(6), book_id(7));

    let mut topo = InMemoryTopology::default();
    topo.books.insert(b_root_a, (None, title("Alpha")));
    topo.books.insert(b_root_other, (None, title("UnrelatedRoot")));
    topo.books.insert(b_g1_dune, (Some(g1), title("Dune")));
    topo.books.insert(b_g1_dune1, (Some(g1), title("Dune (1)")));
    topo.books.insert(b_g1_other, (Some(g1), title("OtherStem")));
    topo.books.insert(b_g2_dune, (Some(g2), title("Dune")));
    topo.tag_books.insert(t1, vec![b_g1_dune, b_g2_dune]);

    let fp = |cmd: LibraryCommand| compute_footprint(&cmd, &topo).slices;

    // AddBook into g1 with stem "Dune" expands ONLY b_g1_dune & b_g1_dune1, NOT b_g1_other or root/g2
    assert_eq!(
        fp(LibraryCommand::AddBook {
            book_id: b_new, file_hash: hash(1), book_type: BookType::Epub, file_size: fsize(64),
            page_count: PageCount::new(1), title: title("Dune"), group_id: Some(g1),
        }),
        slices([GroupTree, BookSlice(b_new), BookSlice(b_g1_dune), BookSlice(b_g1_dune1)])
    );

    // AddBook into root (None) with stem "Alpha" expands ONLY b_root_a, NOT b_root_other or g1/g2
    assert_eq!(
        fp(LibraryCommand::AddBook {
            book_id: b_new, file_hash: hash(1), book_type: BookType::Epub, file_size: fsize(64),
            page_count: PageCount::new(1), title: title("Alpha"), group_id: None,
        }),
        slices([GroupTree, BookSlice(b_new), BookSlice(b_root_a)])
    );

    // SetBookTitle on b_g1_other -> "Dune" expands same-group stem chain only
    assert_eq!(
        fp(LibraryCommand::SetBookTitle { book_id: b_g1_other, title: title("Dune") }),
        slices([GroupTree, BookSlice(b_g1_other), BookSlice(b_g1_dune), BookSlice(b_g1_dune1)])
    );

    // MoveBook b_g2_dune ("Dune") -> Some(g1) expands g1's "Dune" chain only (no b_g1_other, no root)
    assert_eq!(
        fp(LibraryCommand::MoveBook { book_id: b_g2_dune, group_id: Some(g1) }),
        slices([GroupTree, BookSlice(b_g2_dune), BookSlice(b_g1_dune), BookSlice(b_g1_dune1)])
    );

    // DeleteGroup(g1) dynamically expands all live BookSlices in g1; DeleteTag(t1) expands bound BookSlices
    assert_eq!(
        fp(LibraryCommand::DeleteGroup { group_id: g1 }),
        slices([GroupTree, BookSlice(b_g1_dune), BookSlice(b_g1_dune1), BookSlice(b_g1_other)])
    );
    assert_eq!(
        fp(LibraryCommand::DeleteTag { tag_id: t1 }),
        slices([TagTree, BookSlice(b_g1_dune), BookSlice(b_g2_dune)])
    );
    assert_eq!(fp(LibraryCommand::DeleteGroup { group_id: group_id(99) }), slices([GroupTree]));
    assert_eq!(fp(LibraryCommand::DeleteTag { tag_id: tag_id(99) }), slices([TagTree]));
    assert_eq!(
        fp(LibraryCommand::CreateGroup { group_id: g1, name: gname("G"), parent_id: None }),
        slices([GroupTree])
    );
    assert_eq!(
        fp(LibraryCommand::RenameGroup { group_id: g1, name: gname("G2") }),
        slices([GroupTree])
    );
    assert_eq!(
        fp(LibraryCommand::ArchiveGroup { group_id: g1, archived: true }),
        slices([GroupTree])
    );
    assert_eq!(
        fp(LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g2) }),
        slices([GroupTree])
    );
    assert_eq!(
        fp(LibraryCommand::CreateTag {
            tag_id: t1,
            name: tname("Rust"),
            parent_id: None,
            color: tcolor("#112233"),
            value_rule: TagValueRule::FlagOnly,
        }),
        slices([TagTree])
    );
    assert_eq!(
        fp(LibraryCommand::RenameTag { tag_id: t1, name: tname("Rust2") }),
        slices([TagTree])
    );
    assert_eq!(
        fp(LibraryCommand::RecolorTag { tag_id: t1, color: tcolor("#445566") }),
        slices([TagTree])
    );
    assert_eq!(
        fp(LibraryCommand::MoveTag { tag_id: t1, parent_id: None }),
        slices([TagTree])
    );

    // Single-book closed commands MUST NOT include GroupTree or TagTree; DeleteBook/Tag bindings stay exact
    let single = slices([BookSlice(b_g1_dune)]);
    assert_eq!(
        fp(LibraryCommand::SetBookMetadata {
            book_id: b_g1_dune, patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("S".into()).unwrap())),
        }),
        single
    );
    assert_eq!(fp(LibraryCommand::ArchiveBook { book_id: b_g1_dune, archived: true }), single);
    assert_eq!(
        fp(LibraryCommand::AddBookmark {
            bookmark_id: bookmark_id(1), book_id: b_g1_dune, locator: pdf_bookmark_locator(1), progression: None, label: None,
        }),
        single
    );
    assert_eq!(
        fp(LibraryCommand::UpdateBookmarkLabel {
            book_id: b_g1_dune, bookmark_id: bookmark_id(1), label: None,
        }),
        single
    );
    assert_eq!(
        fp(LibraryCommand::DeleteBookmark { book_id: b_g1_dune, bookmark_id: bookmark_id(1) }),
        single
    );
    assert_eq!(
        fp(LibraryCommand::AddBookSpan {
            span_id: span_id(1), book_id: b_g1_dune,
            locator: epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:5)"),
            progression: None, quote: SpanQuote::parse("q".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
        }),
        single
    );
    assert_eq!(
        fp(LibraryCommand::RestyleBookSpan {
            book_id: b_g1_dune, span_id: span_id(1), appearance: highlight_appearance("#00CCFF80"),
        }),
        single
    );
    assert_eq!(fp(LibraryCommand::DeleteBookSpan { book_id: b_g1_dune, span_id: span_id(1) }), single);
    assert_eq!(fp(LibraryCommand::DeleteBook { book_id: b_g1_dune }), slices([BookSlice(b_g1_dune), GroupTree]));
    assert_eq!(
        fp(LibraryCommand::AttachBookTag { book_id: b_g1_dune, tag_id: t1, value: None }),
        slices([BookSlice(b_g1_dune), TagTree])
    );
    assert_eq!(
        fp(LibraryCommand::DetachBookTag { book_id: b_g1_dune, tag_id: t1 }),
        slices([BookSlice(b_g1_dune), TagTree])
    );
}

#[test]
fn compute_footprint_canonical_stem_suffix_root_move_and_missing_book_fallback() {
    use StateSliceId::{BookSlice, GroupTree};

    let (g1, g2) = (group_id(101), group_id(102));
    let (b_g1_dune, b_g1_dune1, b_g1_chron, b_g1_dune0, b_g1_other) =
        (book_id(101), book_id(102), book_id(103), book_id(104), book_id(105));
    let (b_root_dune, b_root_chron, b_root_dune0) = (book_id(106), book_id(107), book_id(108));
    let (b_g2_dune2, b_new, b_missing) = (book_id(109), book_id(110), book_id(999));

    let mut topo = InMemoryTopology::default();
    topo.books.insert(b_g1_dune, (Some(g1), title("Dune")));
    topo.books.insert(b_g1_dune1, (Some(g1), title("Dune (1)")));
    topo.books.insert(b_g1_chron, (Some(g1), title("Dune Chronicles")));
    topo.books.insert(b_g1_dune0, (Some(g1), title("Dune (0)")));
    topo.books.insert(b_g1_other, (Some(g1), title("Other")));
    topo.books.insert(b_root_dune, (None, title("Dune")));
    topo.books.insert(b_root_chron, (None, title("Dune Chronicles")));
    topo.books.insert(b_root_dune0, (None, title("Dune (0)")));
    topo.books.insert(b_g2_dune2, (Some(g2), title("Dune (2)")));

    let fp = |cmd: LibraryCommand| compute_footprint(&cmd, &topo).slices;

    // Suffixed request "Dune (2)" has canonical base "Dune": includes "Dune" & "Dune (1)",
    // MUST NOT expand "Dune Chronicles" or non-canonical "Dune (0)" (rejects starts_with bugs).
    assert_eq!(
        fp(LibraryCommand::AddBook {
            book_id: b_new, file_hash: hash(3), book_type: BookType::Epub, file_size: fsize(64),
            page_count: PageCount::new(1), title: title("Dune (2)"), group_id: Some(g1),
        }),
        slices([GroupTree, BookSlice(b_new), BookSlice(b_g1_dune), BookSlice(b_g1_dune1)])
    );
    assert_eq!(
        fp(LibraryCommand::AddBook {
            book_id: b_new, file_hash: hash(3), book_type: BookType::Epub, file_size: fsize(64),
            page_count: PageCount::new(1), title: title("Dune (0)"), group_id: Some(g1),
        }),
        slices([GroupTree, BookSlice(b_new), BookSlice(b_g1_dune0)])
    );
    assert_eq!(
        fp(LibraryCommand::SetBookTitle { book_id: b_g1_other, title: title("Dune (2)") }),
        slices([GroupTree, BookSlice(b_g1_other), BookSlice(b_g1_dune), BookSlice(b_g1_dune1)])
    );
    // MoveBook with suffixed title "Dune (2)" into Some(g1) and root None
    assert_eq!(
        fp(LibraryCommand::MoveBook { book_id: b_g2_dune2, group_id: Some(g1) }),
        slices([GroupTree, BookSlice(b_g2_dune2), BookSlice(b_g1_dune), BookSlice(b_g1_dune1)])
    );
    assert_eq!(
        fp(LibraryCommand::MoveBook { book_id: b_g2_dune2, group_id: None }),
        slices([GroupTree, BookSlice(b_g2_dune2), BookSlice(b_root_dune)])
    );

    // Missing book_id in topology still returns static slice {BookSlice(B), GroupTree}
    assert_eq!(
        fp(LibraryCommand::SetBookTitle { book_id: b_missing, title: title("Dune") }),
        slices([GroupTree, BookSlice(b_missing)])
    );
    assert_eq!(
        fp(LibraryCommand::MoveBook { book_id: b_missing, group_id: Some(g1) }),
        slices([GroupTree, BookSlice(b_missing)])
    );
    assert_eq!(
        fp(LibraryCommand::MoveBook { book_id: b_missing, group_id: None }),
        slices([GroupTree, BookSlice(b_missing)])
    );
}

#[test]
fn state_containers_apply_mutation_hlc_clear_scopes_and_tombstone_deltas() {
    let (b1, b_dir_only) = (book_id(10), book_id(11));
    let (g1, t1) = (group_id(10), tag_id(10));
    let (bm1, sp1) = (bookmark_id(10), span_id(10));

    let mut snap = DomainSliceSnapshot::default();
    snap.book_directory.insert(b_dir_only, (Some(g1), title("DirOnly")));
    let b1_row = BookSnapshot {
        id: b1, group_id: Some(g1), file_hash: hash(2), book_type: BookType::Pdf,
        file_size: fsize(100), page_count: PageCount::new(4), title: title("Loaded"),
        archive_state: ArchiveState::Archived { archived_at: ts(50) },
        created_at: ts(10), updated_at: ts(60),
    };
    snap.apply_mutation(&SliceMutation { upsert_books: vec![b1_row], ..Default::default() });
    assert_eq!(snap.book_directory.get(&b1), Some(&(Some(g1), title("Loaded"))));

    // rename_books_title_only preserves timestamps/archive_state and never fabricates books[b_dir_only]
    snap.apply_mutation(&SliceMutation {
        rename_books_title_only: vec![(b1, title("Loaded (1)")), (b_dir_only, title("DirOnly (1)"))],
        ..Default::default()
    });
    assert_eq!(snap.books[&b1].title, title("Loaded (1)"));
    assert_eq!(snap.book_directory.get(&b1), Some(&(Some(g1), title("Loaded (1)"))));
    assert_eq!(snap.books[&b1].created_at, ts(10));
    assert_eq!(snap.books[&b1].updated_at, ts(60));
    assert_eq!(snap.books[&b1].archive_state, ArchiveState::Archived { archived_at: ts(50) });
    assert_eq!(snap.book_directory.get(&b_dir_only), Some(&(Some(g1), title("DirOnly (1)"))));
    assert!(!snap.books.contains_key(&b_dir_only));

    snap.apply_mutation(&SliceMutation { delete_books: vec![b1], ..Default::default() });
    assert!(!snap.books.contains_key(&b1));
    assert!(!snap.book_directory.contains_key(&b1));

    // AttrHlcMap::iter + apply_delta isolation:
    // TagOwnAttrs(t1) preserves BookTagVal & t2; Annotation clears Create+Label/Appearance without touching siblings;
    // BookSlice(b1) clears all 11 book/metadata keys + b1 tag bindings/annotations without touching b2.
    let (b2, t2) = (book_id(12), tag_id(12));
    let (bm2, sp2, bm3, sp3) = (bookmark_id(12), span_id(12), bookmark_id(13), span_id(13));
    let mut hlc_map = AttrHlcMap::default();
    let h = hlc(100, 0, 1);
    let h2 = hlc(105, 0, 2);
    let initial_entries = vec![
        // All 11 Book & Metadata keys for b1
        (AttrKey::BookCreate(b1), h),
        (AttrKey::BookTitle(b1), h),
        (AttrKey::BookGroup(b1), h),
        (AttrKey::BookArchive(b1), h),
        (AttrKey::BookSubtitle(b1), h),
        (AttrKey::BookAuthors(b1), h),
        (AttrKey::BookPublisher(b1), h),
        (AttrKey::BookPublishedDate(b1), h),
        (AttrKey::BookLanguage(b1), h),
        (AttrKey::BookDescription(b1), h),
        (AttrKey::BookIdentifier(b1), h),
        (AttrKey::BookTagVal { book_id: b1, tag_id: t1 }, h),
        (AttrKey::BookTagVal { book_id: b1, tag_id: t2 }, h),
        // b1 annotations (two bookmarks, two spans — each with Create + mutable attr)
        (AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm1 }, h),
        (AttrKey::BookmarkLabel { book_id: b1, bookmark_id: bm1 }, h),
        (AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm2 }, h2),
        (AttrKey::BookmarkLabel { book_id: b1, bookmark_id: bm2 }, h2),
        (AttrKey::SpanCreate { book_id: b1, span_id: sp1 }, h),
        (AttrKey::SpanAppearance { book_id: b1, span_id: sp1 }, h),
        (AttrKey::SpanCreate { book_id: b1, span_id: sp2 }, h2),
        (AttrKey::SpanAppearance { book_id: b1, span_id: sp2 }, h2),
        // Second book b2 (must survive every b1/t1 clear)
        (AttrKey::BookCreate(b2), h2),
        (AttrKey::BookTitle(b2), h2),
        (AttrKey::BookSubtitle(b2), h2),
        (AttrKey::BookTagVal { book_id: b2, tag_id: t1 }, h2),
        (AttrKey::BookmarkCreate { book_id: b2, bookmark_id: bm3 }, h2),
        (AttrKey::BookmarkLabel { book_id: b2, bookmark_id: bm3 }, h2),
        (AttrKey::SpanCreate { book_id: b2, span_id: sp3 }, h2),
        (AttrKey::SpanAppearance { book_id: b2, span_id: sp3 }, h2),
        // Tags t1 and t2
        (AttrKey::TagCreate(t1), h),
        (AttrKey::TagName(t1), h),
        (AttrKey::TagParent(t1), h),
        (AttrKey::TagColor(t1), h),
        (AttrKey::TagCreate(t2), h2),
        (AttrKey::TagName(t2), h2),
        (AttrKey::TagParent(t2), h2),
        (AttrKey::TagColor(t2), h2),
        // Group g1
        (AttrKey::GroupName(g1), h),
    ];
    let mut expected_map: BTreeMap<AttrKey, shiro_protocol::Hlc> =
        initial_entries.iter().copied().collect();
    hlc_map.apply_delta(&HlcDelta { upserted: initial_entries, cleared_scopes: Vec::new() });
    let iter_snapshot: Vec<(AttrKey, shiro_protocol::Hlc)> =
        hlc_map.iter().map(|(&k, &v)| (k, v)).collect();
    let expected_vec: Vec<(AttrKey, shiro_protocol::Hlc)> =
        expected_map.iter().map(|(&k, &v)| (k, v)).collect();
    assert_eq!(iter_snapshot, expected_vec, "AttrHlcMap::iter must deterministically yield all entries in AttrKey order");

    // 1) TagOwnAttrs(t1): clears t1 own keys ONLY; preserves BookTagVal(*, t1) and all t2 keys
    hlc_map.apply_delta(&HlcDelta { upserted: Vec::new(), cleared_scopes: vec![AttrClearScope::TagOwnAttrs(t1)] });
    for k in [AttrKey::TagCreate(t1), AttrKey::TagName(t1), AttrKey::TagParent(t1), AttrKey::TagColor(t1)] {
        assert_eq!(hlc_map.get(k), None);
        expected_map.remove(&k);
    }
    assert_eq!(hlc_map.get(AttrKey::BookTagVal { book_id: b1, tag_id: t1 }), Some(h), "TagOwnAttrs MUST preserve b1 BookTagVal");
    assert_eq!(hlc_map.get(AttrKey::BookTagVal { book_id: b2, tag_id: t1 }), Some(h2), "TagOwnAttrs MUST preserve b2 BookTagVal");
    for k in [AttrKey::TagCreate(t2), AttrKey::TagName(t2), AttrKey::TagParent(t2), AttrKey::TagColor(t2)] {
        assert_eq!(hlc_map.get(k), Some(h2), "TagOwnAttrs(t1) MUST NOT clear t2");
    }

    // 2) Annotation(b1, Bookmark(bm1)): clears BookmarkCreate + BookmarkLabel for bm1 ONLY; preserves bm2, sp1, sp2, b2
    hlc_map.apply_delta(&HlcDelta {
        upserted: Vec::new(),
        cleared_scopes: vec![AttrClearScope::Annotation { book_id: b1, annotation_id: AnnotationId::Bookmark(bm1) }],
    });
    for k in [
        AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm1 },
        AttrKey::BookmarkLabel { book_id: b1, bookmark_id: bm1 },
    ] {
        assert_eq!(hlc_map.get(k), None);
        expected_map.remove(&k);
    }
    assert_eq!(hlc_map.get(AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm2 }), Some(h2));
    assert_eq!(hlc_map.get(AttrKey::BookmarkLabel { book_id: b1, bookmark_id: bm2 }), Some(h2));
    assert_eq!(hlc_map.get(AttrKey::SpanCreate { book_id: b1, span_id: sp1 }), Some(h));
    assert_eq!(hlc_map.get(AttrKey::SpanAppearance { book_id: b1, span_id: sp1 }), Some(h));

    // 3) Annotation(b1, Span(sp1)): clears SpanCreate + SpanAppearance for sp1 ONLY; preserves sp2, bm2, b2
    hlc_map.apply_delta(&HlcDelta {
        upserted: Vec::new(),
        cleared_scopes: vec![AttrClearScope::Annotation { book_id: b1, annotation_id: AnnotationId::Span(sp1) }],
    });
    for k in [
        AttrKey::SpanCreate { book_id: b1, span_id: sp1 },
        AttrKey::SpanAppearance { book_id: b1, span_id: sp1 },
    ] {
        assert_eq!(hlc_map.get(k), None);
        expected_map.remove(&k);
    }
    assert_eq!(hlc_map.get(AttrKey::SpanCreate { book_id: b1, span_id: sp2 }), Some(h2));
    assert_eq!(hlc_map.get(AttrKey::SpanAppearance { book_id: b1, span_id: sp2 }), Some(h2));
    assert_eq!(hlc_map.get(AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm2 }), Some(h2));

    // 4) BookSlice(b1): clears ALL 11 book/metadata keys + b1 tag bindings + remaining b1 annotations; preserves b2, t2, g1
    hlc_map.apply_delta(&HlcDelta { upserted: Vec::new(), cleared_scopes: vec![AttrClearScope::BookSlice(b1)] });
    let b1_cleared = [
        AttrKey::BookCreate(b1), AttrKey::BookTitle(b1), AttrKey::BookGroup(b1), AttrKey::BookArchive(b1),
        AttrKey::BookSubtitle(b1), AttrKey::BookAuthors(b1), AttrKey::BookPublisher(b1),
        AttrKey::BookPublishedDate(b1), AttrKey::BookLanguage(b1), AttrKey::BookDescription(b1),
        AttrKey::BookIdentifier(b1),
        AttrKey::BookTagVal { book_id: b1, tag_id: t1 },
        AttrKey::BookTagVal { book_id: b1, tag_id: t2 },
        AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm2 },
        AttrKey::BookmarkLabel { book_id: b1, bookmark_id: bm2 },
        AttrKey::SpanCreate { book_id: b1, span_id: sp2 },
        AttrKey::SpanAppearance { book_id: b1, span_id: sp2 },
    ];
    for k in b1_cleared {
        assert_eq!(hlc_map.get(k), None);
        expected_map.remove(&k);
    }
    let remaining: Vec<(AttrKey, shiro_protocol::Hlc)> =
        hlc_map.iter().map(|(&k, &v)| (k, v)).collect();
    let expected_remaining: Vec<(AttrKey, shiro_protocol::Hlc)> =
        expected_map.iter().map(|(&k, &v)| (k, v)).collect();
    assert_eq!(remaining, expected_remaining, "BookSlice(b1) MUST NOT clear any key of b2, t2, or g1");

    // TombstoneSet::apply_delta: upsert all 4 variants + removed_rich_groups
    let mut tombs = TombstoneSet::default();
    tombs.apply_delta(&TombstoneDelta {
        upserted: vec![
            Tombstone::Book { book_id: b1, deleted_hlc: h },
            Tombstone::RichGroup(RichGroupTombstone {
                group_id: g1, deleted_hlc: h, last_name: gname("Old"), last_parent_id: None,
                last_created_at: ts(1), last_updated_at: ts(2), last_archive_state: ArchiveState::Active,
            }),
            Tombstone::Tag(TagTombstone { tag_id: t1, deleted_hlc: h, last_parent_id: None }),
            Tombstone::Annotation { book_id: b1, annotation_id: AnnotationId::Span(sp1), deleted_hlc: h },
        ],
        removed_rich_groups: Vec::new(),
    });
    assert!(tombs.rich_groups.contains_key(&g1));
    tombs.apply_delta(&TombstoneDelta { upserted: Vec::new(), removed_rich_groups: vec![g1] });
    assert!(!tombs.rich_groups.contains_key(&g1));
    assert_eq!(tombs.books.get(&b1), Some(&h));
    assert!(tombs.tags.contains_key(&t1));
    assert_eq!(tombs.annotations.get(&(b1, AnnotationId::Span(sp1))), Some(&h));
}

#[test]
fn book_directory_is_single_source_of_truth_for_bystander_group_non_empty_and_name_split() {
    let g1 = group_id(50);
    let (b_bystander, b_new, b_late) = (book_id(51), book_id(52), book_id(53));
    let h1 = hash(9);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(512));
    let mut w = KernelWorld::default();

    assert!(matches!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("Shelf"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    // Populate ONLY 3-column book_directory + BookTitle HLC for bystander; snapshot.books remains EMPTY
    w.snapshot.book_directory.insert(b_bystander, (Some(g1), title("Shared")));
    w.attr_hlc.insert(AttrKey::BookTitle(b_bystander), hlc(200, 0, 2));
    assert!(w.snapshot.books.is_empty());

    // 1) Rule G-8(3): DeleteGroup(g1) MUST detect non-empty group solely from book_directory
    assert!(matches!(
        w.apply_and_fold(&cas, &env(2, 20, hlc(20, 0, 1), LibraryCommand::DeleteGroup { group_id: g1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NonEmptyGroupDeleteAbsorbed, .. }
    ));
    assert!(w.snapshot.groups.contains_key(&g1));

    // 2) Rule G-7(2): AddBook with lower HLC (50 < 200) preempts slot 0 -> emits rename_books_title_only for bystander
    match w.apply_and_fold(&cas, &env(3, 30, hlc(50, 0, 1), LibraryCommand::AddBook {
        book_id: b_new, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
        page_count: PageCount::new(8), title: title("Shared"), group_id: Some(g1),
    })) {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(eff) } => {
            let m = eff.slice_delta.as_ref().expect("slice_delta required");
            assert!(m.rename_books_title_only.contains(&(b_bystander, title("Shared (1)"))));
            assert!(m.upsert_books.iter().all(|b| b.id != b_bystander));
        }
        other => panic!("expected NameSplit preempting book_directory bystander, got {other:?}"),
    }
    assert_eq!(w.snapshot.books[&b_new].title, title("Shared"));
    assert_eq!(w.snapshot.book_directory.get(&b_bystander), Some(&(Some(g1), title("Shared (1)"))));
    assert!(!w.snapshot.books.contains_key(&b_bystander), "MUST NOT fabricate partial BookSnapshot for bystander");
    assert_eq!(w.attr_hlc.get(AttrKey::BookTitle(b_bystander)), Some(hlc(200, 0, 2)));

    // 3) Third book with higher HLC (300 > 200) sees both b_new and directory-only bystander -> lands at "Shared (2)"
    assert!(matches!(
        w.apply_and_fold(&cas, &env(4, 40, hlc(300, 0, 3), LibraryCommand::AddBook {
            book_id: b_late, file_hash: h1, book_type: BookType::Epub, file_size: fsize(512),
            page_count: PageCount::new(8), title: title("Shared"), group_id: Some(g1),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.books[&b_late].title, title("Shared (2)"));
    assert!(!w.snapshot.books.contains_key(&b_bystander));
}
