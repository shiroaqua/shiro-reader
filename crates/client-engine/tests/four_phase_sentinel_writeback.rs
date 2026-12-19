#![cfg(test)]
mod common;

use std::num::NonZeroUsize;
use common::{
    author, bm_label, book_id, bookmark_id, driver_cfg, epub_bm_loc,
    epub_hl_loc, fsize, gname, group_id, hash_b, quote, span_id, subtitle, tag_id, tcolor, title,
    tname, ts, yellow_appearance,
};
use client_engine::{
    FourPhaseWritePlan, WorkspaceHandle,
    db::{
        query_book_bookmarks, query_book_detail, query_book_spans, query_bookshelf_cards,
        query_group_tree, query_tag_tree,
    },
};
use domain::{
    ArchiveState, BookMetadataSnapshot, BookSnapshot, BookSpanSnapshot, BookTagSnapshot, BookType,
    BookmarkSnapshot, GroupSnapshot, PageCount, RESERVED_TEMP_NAME_PREFIX, SectionKey, TagSnapshot,
    TagValueRule,
};
use sync_kernel::EntityRef;
use sync_kernel::{
    DomainSliceSnapshot, HlcDelta, SliceMutation, StateTransitionEffect, TombstoneDelta,
};
use tempfile::tempdir;

fn expected_sentinel_formula(entity: EntityRef) -> String {
    let uuid = match entity {
        EntityRef::Book(id) => id.into_inner(),
        EntityRef::Group(id) => id.into_inner(),
        EntityRef::Tag(id) => id.into_inner(),
        EntityRef::Bookmark(id) => id.into_inner(),
        EntityRef::Span(id) => id.into_inner(),
    };
    format!("{RESERVED_TEMP_NAME_PREFIX}{uuid}")
}

fn make_group(id: u128, parent: Option<u128>, name: &str, t: i64) -> GroupSnapshot {
    GroupSnapshot {
        id: group_id(id), parent_id: parent.map(group_id), name: gname(name),
        archive_state: ArchiveState::Active, created_at: ts(t), updated_at: ts(t),
    }
}

fn make_book(id: u128, group: Option<u128>, hash_seed: u8, name: &str, created: i64, updated: i64) -> BookSnapshot {
    BookSnapshot {
        id: book_id(id), group_id: group.map(group_id), file_hash: hash_b(hash_seed),
        book_type: BookType::Epub, file_size: fsize(2048), page_count: PageCount::new(100),
        title: title(name), archive_state: ArchiveState::Active, created_at: ts(created), updated_at: ts(updated),
    }
}

fn make_tag(id: u128, parent: Option<u128>, name: &str, t: i64) -> TagSnapshot {
    TagSnapshot {
        id: tag_id(id), parent_id: parent.map(tag_id), name: tname(name), color: tcolor("#224466"),
        value_rule: TagValueRule::FlagOnly, created_at: ts(t), updated_at: ts(t),
    }
}

async fn apply_work_mutation(ws: &mut WorkspaceHandle, before: &DomainSliceSnapshot, mutation: SliceMutation) {
    let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
    let effect = StateTransitionEffect { slice_delta: Some(mutation), hlc_delta: HlcDelta::default(), tombstone_delta: TombstoneDelta::default() };
    tx.work_write().apply_work_slice_mutation_four_phase(before, &effect).await.unwrap();
    tx.commit().await.unwrap();
}

async fn apply_work_mutation_with_chunk_size(
    ws: &mut WorkspaceHandle,
    before: &DomainSliceSnapshot,
    mutation: SliceMutation,
    chunk_size: NonZeroUsize,
) {
    let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
    let effect = StateTransitionEffect { slice_delta: Some(mutation), hlc_delta: HlcDelta::default(), tombstone_delta: TombstoneDelta::default() };
    tx.work_write().apply_work_slice_mutation_four_phase_with_chunk_size(before, &effect, chunk_size).await.unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn four_phase_sentinel_handles_cyclic_name_swaps_and_parent_child_inversion() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();

    // Seed G1..G3 + untouched bystander G4 + archive-only G5, B1..B2 + untouched B3, T1..T2 + untouched T3 + color-only T4.
    let mut before = DomainSliceSnapshot::default();
    let init_mutation = SliceMutation {
        upsert_groups: vec![
            make_group(1, None, "Alpha", 1_000),
            make_group(2, Some(1), "Beta", 1_000),
            make_group(3, None, "Gamma", 1_000),
            make_group(4, None, "UntouchedG", 1_000),
            make_group(5, None, "ArchiveOnlyG", 1_000),
        ],
        upsert_books: vec![
            make_book(1, Some(1), 1, "BookX", 1_000, 1_000),
            make_book(2, Some(1), 2, "BookY", 1_000, 1_000),
            make_book(3, Some(4), 3, "UntouchedB", 1_000, 1_000),
        ],
        upsert_tags: vec![
            make_tag(1, None, "TagA", 1_000),
            make_tag(2, None, "TagB", 1_000),
            make_tag(3, None, "UntouchedT", 1_000),
            make_tag(4, None, "ColorOnlyT", 1_000),
        ],
        ..Default::default()
    };
    apply_work_mutation(&mut ws, &before, init_mutation.clone()).await;
    before.apply_mutation(&init_mutation);

    // Swap G1<->G3 names, invert G1/G2 parent-child, swap B1<->B2 titles, swap T1<->T2 names,
    // while ONLY changing archive_state on G5 and ONLY changing color on T4 (neither should be staged!).
    let mut g5_archived = make_group(5, None, "ArchiveOnlyG", 1_000);
    g5_archived.archive_state = ArchiveState::Archived { archived_at: ts(2_000) };
    g5_archived.updated_at = ts(2_000);
    let mut t4_recolored = make_tag(4, None, "ColorOnlyT", 1_000);
    t4_recolored.color = tcolor("#993311");
    t4_recolored.updated_at = ts(2_000);

    let swap_mutation = SliceMutation {
        upsert_groups: vec![
            make_group(2, None, "Beta", 2_000),
            make_group(1, Some(2), "Gamma", 2_000),
            make_group(3, None, "Alpha", 2_000),
            g5_archived,
        ],
        upsert_books: vec![
            make_book(1, Some(1), 1, "BookY", 1_000, 2_000),
            make_book(2, Some(1), 2, "BookX", 1_000, 2_000),
        ],
        upsert_tags: vec![
            make_tag(1, None, "TagB", 2_000),
            make_tag(2, None, "TagA", 2_000),
            t4_recolored,
        ],
        ..Default::default()
    };
    let plan = FourPhaseWritePlan::build_for_mutation(&before, &swap_mutation);
    assert!(!plan.phase1_sentinel_unbinds.is_empty());
    for staged in &plan.phase1_sentinel_unbinds {
        assert_eq!(staged.sentinel_name, expected_sentinel_formula(staged.entity));
    }
    for must_skip in [
        EntityRef::Group(group_id(4)),
        EntityRef::Group(group_id(5)),
        EntityRef::Book(book_id(3)),
        EntityRef::Tag(tag_id(3)),
        EntityRef::Tag(tag_id(4)),
    ] {
        assert!(
            plan.phase1_sentinel_unbinds.iter().all(|s| s.entity != must_skip),
            "unchanged or non-key-mutated row {must_skip:?} MUST NOT be staged in Phase 1"
        );
    }
    apply_work_mutation(&mut ws, &before, swap_mutation).await;

    let groups = query_group_tree(ws.read_pool()).await.unwrap();
    assert!(groups.iter().all(|g| !g.name.starts_with(RESERVED_TEMP_NAME_PREFIX)));
    let g1_view = groups.iter().find(|g| g.id == group_id(1)).unwrap();
    let g2_view = groups.iter().find(|g| g.id == group_id(2)).unwrap();
    assert_eq!(g1_view.name, "Gamma");
    assert_eq!(g1_view.parent_id, Some(group_id(2)));
    assert_eq!(g2_view.parent_id, None);

    let books = query_bookshelf_cards(ws.read_pool()).await.unwrap();
    assert!(books.iter().all(|b| !b.title.starts_with(RESERVED_TEMP_NAME_PREFIX)));
    assert_eq!(books.iter().find(|b| b.id == book_id(1)).unwrap().title, "BookY");
    assert_eq!(books.iter().find(|b| b.id == book_id(2)).unwrap().title, "BookX");

    let tags = query_tag_tree(ws.read_pool()).await.unwrap();
    assert!(tags.iter().all(|t| !t.name.starts_with(RESERVED_TEMP_NAME_PREFIX)));
    assert_eq!(tags.iter().find(|t| t.id == tag_id(1)).unwrap().name, "TagB");
}

#[tokio::test]
async fn four_phase_leaf_to_root_delete_and_chunk_size_2_root_to_leaf_insert() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    // Tiny chunk_size = 2 exercises multi-chunk create_many across 4 groups & 5 books (2*12 <= 32766).
    let tiny_chunk_size = NonZeroUsize::new(2).unwrap();

    let mut before = DomainSliceSnapshot::default();
    let seed = SliceMutation {
        upsert_groups: vec![
            make_group(10, None, "Old0", 1_000),
            make_group(11, Some(10), "Old1", 1_000),
            make_group(12, Some(11), "Old2", 1_000),
            make_group(13, Some(12), "Old3", 1_000),
        ],
        upsert_tags: vec![
            make_tag(10, None, "OldT0", 1_000),
            make_tag(11, Some(10), "OldT1", 1_000),
            make_tag(12, Some(11), "OldT2a", 1_000),
            make_tag(14, Some(11), "OldT2b", 1_000),
            make_tag(15, Some(11), "OldT2c", 1_000),
            make_tag(13, Some(12), "OldT3", 1_000),
        ],
        upsert_books: vec![make_book(10, Some(13), 10, "OldLeafBook", 1_000, 1_000)],
        ..Default::default()
    };
    apply_work_mutation_with_chunk_size(&mut ws, &before, seed.clone(), tiny_chunk_size).await;
    before.apply_mutation(&seed);

    let replace = SliceMutation {
        delete_books: vec![book_id(10)],
        delete_groups: vec![group_id(10), group_id(11), group_id(12), group_id(13)],
        delete_tags: vec![
            tag_id(10), tag_id(11), tag_id(12), tag_id(13), tag_id(14), tag_id(15),
        ],
        upsert_groups: vec![
            make_group(23, Some(22), "New3", 2_000), make_group(21, Some(20), "New1", 2_000),
            make_group(20, None, "New0", 2_000), make_group(22, Some(21), "New2", 2_000),
        ],
        upsert_tags: vec![
            make_tag(23, Some(22), "NewT3", 2_000),
            make_tag(25, Some(21), "NewT2c", 2_000),
            make_tag(21, Some(20), "NewT1", 2_000),
            make_tag(24, Some(21), "NewT2b", 2_000),
            make_tag(20, None, "NewT0", 2_000),
            make_tag(22, Some(21), "NewT2a", 2_000),
        ],
        upsert_books: (20u128..25)
            .map(|i| make_book(i, Some(23), i as u8, &format!("ChunkBook-{i}"), 2_000, 2_000))
            .collect(),
        ..Default::default()
    };
    let plan = FourPhaseWritePlan::build_for_mutation_with_chunk_size(&before, &replace, tiny_chunk_size);
    assert_eq!(plan.chunk_size, Some(NonZeroUsize::new(2).unwrap()));
    let del_flat: Vec<_> = plan.phase2_leaf_to_root_group_deletes.iter().flatten().copied().collect();
    assert_eq!(del_flat, vec![group_id(13), group_id(12), group_id(11), group_id(10)]);
    let ins_flat: Vec<_> = plan.phase3_root_to_leaf_group_inserts.iter().flatten().copied().collect();
    assert_eq!(ins_flat, vec![group_id(20), group_id(21), group_id(22), group_id(23)]);

    // TagTree: 4-level leaf->root deletes & root->leaf chunked inserts (>2 siblings at depth 2).
    assert!(plan.phase2_leaf_to_root_tag_deletes.iter().all(|c| !c.is_empty() && c.len() <= 2));
    assert!(plan.phase3_root_to_leaf_tag_inserts.iter().all(|c| !c.is_empty() && c.len() <= 2));
    assert!(plan.phase3_root_to_leaf_tag_inserts.len() >= 5, "3 siblings at depth 2 must split across >=2 chunks");
    let tag_del: Vec<_> = plan.phase2_leaf_to_root_tag_deletes.iter().flatten().copied().collect();
    assert_eq!(tag_del.len(), 6);
    assert_eq!(tag_del[0], tag_id(13));
    assert!(tag_del[1..4].contains(&tag_id(12)) && tag_del[1..4].contains(&tag_id(14)) && tag_del[1..4].contains(&tag_id(15)));
    assert_eq!(tag_del[4], tag_id(11));
    assert_eq!(tag_del[5], tag_id(10));
    let tag_ins: Vec<_> = plan.phase3_root_to_leaf_tag_inserts.iter().flatten().copied().collect();
    assert_eq!(tag_ins.len(), 6);
    assert_eq!(tag_ins[0], tag_id(20));
    assert_eq!(tag_ins[1], tag_id(21));
    assert!(tag_ins[2..5].contains(&tag_id(22)) && tag_ins[2..5].contains(&tag_id(24)) && tag_ins[2..5].contains(&tag_id(25)));
    assert_eq!(tag_ins[5], tag_id(23));

    apply_work_mutation_with_chunk_size(&mut ws, &before, replace, tiny_chunk_size).await;

    let groups = query_group_tree(ws.read_pool()).await.unwrap();
    assert_eq!(groups.len(), 4);
    assert!(groups.iter().all(|g| g.name.starts_with("New")));
    let tags = query_tag_tree(ws.read_pool()).await.unwrap();
    assert_eq!(tags.len(), 6);
    assert!(tags.iter().all(|t| t.name.starts_with("NewT")));
    let books = query_bookshelf_cards(ws.read_pool()).await.unwrap();
    assert_eq!(books.len(), 5);
}

#[tokio::test]
async fn bystander_rename_books_title_only_preserves_timestamps_metadata_tags_and_annotations() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    let (b_bystander, b_winner, t1) = (book_id(30), book_id(31), tag_id(30));

    let mut before = DomainSliceSnapshot::default();
    let seed = SliceMutation {
        upsert_books: vec![
            make_book(30, None, 30, "Dune", 1_000, 1_500),
            make_book(31, None, 31, "Dune (1)", 1_100, 1_600),
        ],
        upsert_book_metadata: vec![(b_bystander, BookMetadataSnapshot {
            subtitle: Some(subtitle("Preserved")),
            authors: vec![author("Frank Herbert")],
            ..Default::default()
        })],
        upsert_tags: vec![make_tag(30, None, "Classic", 1_000)],
        upsert_book_tags: vec![BookTagSnapshot {
            book_id: b_bystander, tag_id: t1, value: None, created_at: ts(1_000), updated_at: ts(1_000),
        }],
        upsert_bookmarks: vec![BookmarkSnapshot {
            id: bookmark_id(30), book_id: b_bystander, locator: epub_bm_loc("ch1.xhtml", "epubcfi(/6/2!/4/2:0)"),
            progression: None, label: Some(bm_label("KeepMe")), created_at: ts(1_000), updated_at: ts(1_000),
        }],
        upsert_spans: vec![BookSpanSnapshot {
            id: span_id(30), book_id: b_bystander, locator: epub_hl_loc("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:6)"),
            progression: None, quote: quote("Fear is the mind-killer"), appearance: yellow_appearance(),
            section_keys: vec![SectionKey::Epub(domain::EpubResourcePath::parse("ch1.xhtml".into()).unwrap())],
            created_at: ts(1_000), updated_at: ts(1_000),
        }],
        ..Default::default()
    };
    apply_work_mutation(&mut ws, &before, seed.clone()).await;
    before.apply_mutation(&seed);

    // Winner claims "Dune" while bystander shifts to "Dune (1)" strictly via `rename_books_title_only`.
    let bystander_shift = SliceMutation {
        upsert_books: vec![make_book(31, None, 31, "Dune", 1_100, 2_500)],
        rename_books_title_only: vec![(b_bystander, title("Dune (1)"))],
        ..Default::default()
    };
    let plan = FourPhaseWritePlan::build_for_mutation(&before, &bystander_shift);
    assert!(plan.phase1_sentinel_unbinds.iter().any(|s| s.entity == EntityRef::Book(b_bystander)));
    assert_eq!(plan.phase4_bystander_title_only_renames, vec![(b_bystander, title("Dune (1)"))]);
    apply_work_mutation(&mut ws, &before, bystander_shift).await;

    let detail = query_book_detail(ws.read_pool(), b_bystander).await.unwrap().unwrap();
    assert_eq!(detail.card.title, "Dune (1)");
    assert_eq!(detail.card.created_at, ts(1_000), "created_at MUST remain untouched");
    assert_eq!(detail.card.updated_at, ts(1_500), "updated_at MUST remain untouched");
    assert_eq!(detail.card.archive_state, ArchiveState::Active);
    assert_eq!(detail.card.subtitle.as_deref(), Some("Preserved"));
    assert_eq!(detail.tags.len(), 1);
    assert_eq!(query_book_bookmarks(ws.read_pool(), b_bystander).await.unwrap().len(), 1);
    assert_eq!(query_book_spans(ws.read_pool(), b_bystander).await.unwrap().len(), 1);
    assert_eq!(query_book_detail(ws.read_pool(), b_winner).await.unwrap().unwrap().card.title, "Dune");
}

#[tokio::test]
async fn four_phase_sentinel_stages_fk_only_moves_against_root_homonym_bystander() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();

    // Rule D-5(3)(c) Phase 1: root untouched homonyms ("Shared" / "SharedBook") exist at parent=None;
    // moving child group/book between non-null parents (Some(41) -> Some(42)) or swapping root/child
    // homonyms ("SwapMe") WITHOUT changing name/title MUST still stage sentinel names before unbinding FK to None!
    let mut before = DomainSliceSnapshot::default();
    let seed = SliceMutation {
        upsert_groups: vec![
            make_group(40, None, "Shared", 1_000), make_group(41, None, "Src", 1_000),
            make_group(42, None, "Dst", 1_000), make_group(43, Some(41), "Shared", 1_000),
            make_group(44, None, "SwapMe", 1_000), make_group(45, Some(41), "SwapMe", 1_000),
        ],
        upsert_books: vec![
            make_book(40, None, 40, "SharedBook", 1_000, 1_000),
            make_book(41, Some(41), 41, "SharedBook", 1_000, 1_000),
        ],
        upsert_tags: vec![
            make_tag(40, None, "SharedTag", 1_000),
            make_tag(41, None, "SrcTag", 1_000),
            make_tag(42, None, "DstTag", 1_000),
            make_tag(43, Some(41), "SharedTag", 1_000),
        ],
        ..Default::default()
    };
    apply_work_mutation(&mut ws, &before, seed.clone()).await;
    before.apply_mutation(&seed);

    let fk_only_moves = SliceMutation {
        upsert_groups: vec![
            make_group(43, Some(42), "Shared", 2_000), // same name "Shared", FK Some(41)->Some(42)
            make_group(44, Some(42), "SwapMe", 2_000), // same name "SwapMe", FK None->Some(42)
            make_group(45, None, "SwapMe", 2_000),     // same name "SwapMe", FK Some(41)->None
        ],
        upsert_books: vec![make_book(41, Some(42), 41, "SharedBook", 1_000, 2_000)],
        upsert_tags: vec![make_tag(43, Some(42), "SharedTag", 2_000)],
        ..Default::default()
    };
    let plan = FourPhaseWritePlan::build_for_mutation(&before, &fk_only_moves);
    for expected in [
        EntityRef::Group(group_id(43)), EntityRef::Group(group_id(44)),
        EntityRef::Group(group_id(45)), EntityRef::Book(book_id(41)),
        EntityRef::Tag(tag_id(43)),
    ] {
        assert!(
            plan.phase1_sentinel_unbinds.iter().any(|s| s.entity == expected && s.sentinel_name == expected_sentinel_formula(expected)),
            "FK-only move without rename MUST stage sentinel name for {expected:?}"
        );
    }
    for untouched in [
        EntityRef::Group(group_id(40)), EntityRef::Book(book_id(40)), EntityRef::Tag(tag_id(40)),
    ] {
        assert!(
            plan.phase1_sentinel_unbinds.iter().all(|s| s.entity != untouched),
            "untouched root homonym bystander {untouched:?} MUST NOT be staged in Phase 1"
        );
    }
    apply_work_mutation(&mut ws, &before, fk_only_moves).await;

    let groups = query_group_tree(ws.read_pool()).await.unwrap();
    assert!(groups.iter().all(|g| !g.name.starts_with(RESERVED_TEMP_NAME_PREFIX)));
    assert_eq!(groups.iter().find(|g| g.id == group_id(40)).unwrap().parent_id, None);
    assert_eq!(groups.iter().find(|g| g.id == group_id(43)).unwrap().parent_id, Some(group_id(42)));
    assert_eq!(groups.iter().find(|g| g.id == group_id(44)).unwrap().parent_id, Some(group_id(42)));
    assert_eq!(groups.iter().find(|g| g.id == group_id(45)).unwrap().parent_id, None);
    let books = query_bookshelf_cards(ws.read_pool()).await.unwrap();
    assert!(books.iter().all(|b| !b.title.starts_with(RESERVED_TEMP_NAME_PREFIX)));
    assert_eq!(books.iter().find(|b| b.id == book_id(40)).unwrap().group_id, None);
    assert_eq!(books.iter().find(|b| b.id == book_id(41)).unwrap().group_id, Some(group_id(42)));
    let tags = query_tag_tree(ws.read_pool()).await.unwrap();
    assert!(tags.iter().all(|t| !t.name.starts_with(RESERVED_TEMP_NAME_PREFIX)));
    assert_eq!(tags.iter().find(|t| t.id == tag_id(40)).unwrap().parent_id, None);
    assert_eq!(tags.iter().find(|t| t.id == tag_id(43)).unwrap().parent_id, Some(tag_id(42)));
    assert_eq!(tags.iter().find(|t| t.id == tag_id(43)).unwrap().name, "SharedTag");
}
