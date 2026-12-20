#![cfg(test)]

mod common;

use std::{collections::BTreeSet, io::Cursor, num::NonZeroUsize, sync::Arc, time::Duration};

use client_engine::{
    BookEvictionHandler, BookEvictionReason, ClientNotificationEvent, EngineEffectReceivers,
    EngineEffectSink, LocalCasStore, RegionKind, SyncEngineActor, SyncEngineBootstrap,
    WorkspaceHandle,
    db::{
        query_archived_books, query_book_bookmarks, query_book_detail, query_book_spans,
        query_book_tag_index, query_bookshelf_cards, query_group_tree, query_tag_tree,
    },
    scheduler::{map_footprint_to_regions, map_local_commands_to_regions},
};
use common::{
    bm_label, book_id, bookmark_id, cmd_id, custom_cfg, dev_model, device_id, driver_cfg,
    epub_bm_loc, epub_hl_loc, gname, group_id, hash_b, quote, span_id, subtitle, tag_id, tcolor,
    title, tname, yellow_appearance,
};
use domain::{BookType, FileSize, PageCount, TagValueRule};
use protocol::{BookMetadataFieldPatch, LibraryCommand};
use sync_kernel::{Footprint, StateSliceId};
use tempfile::tempdir;

#[test]
fn map_footprint_to_regions_covers_group_tag_and_book_slices_without_cross_book_leakage() {
    let (b1, b2) = (book_id(1), book_id(2));

    let group_regions = map_footprint_to_regions(&Footprint {
        slices: BTreeSet::from([StateSliceId::GroupTree]),
    });
    assert!(group_regions.contains(&RegionKind::GroupTree));
    assert!(group_regions.contains(&RegionKind::Bookshelf));
    assert!(group_regions.contains(&RegionKind::ArchivedBooks));
    assert!(!group_regions.contains(&RegionKind::TagTree));

    let tag_regions = map_footprint_to_regions(&Footprint {
        slices: BTreeSet::from([StateSliceId::TagTree]),
    });
    assert!(tag_regions.contains(&RegionKind::TagTree));
    assert!(tag_regions.contains(&RegionKind::BookTagIndex));
    assert!(!tag_regions.contains(&RegionKind::Bookshelf));
    assert!(!tag_regions.contains(&RegionKind::GroupTree));

    let book_regions = map_footprint_to_regions(&Footprint {
        slices: BTreeSet::from([StateSliceId::BookSlice(b1)]),
    });
    for expected in [
        RegionKind::Bookshelf,
        RegionKind::ArchivedBooks,
        RegionKind::BookTagIndex,
        RegionKind::Bookmarks(b1),
        RegionKind::BookSpans(b1),
        RegionKind::BookDetail(b1),
    ] {
        assert!(book_regions.contains(&expected), "BookSlice(b1) must map to {expected:?}");
    }
    for forbidden in [
        RegionKind::Bookmarks(b2),
        RegionKind::BookSpans(b2),
        RegionKind::BookDetail(b2),
    ] {
        assert!(!book_regions.contains(&forbidden), "BookSlice(b1) MUST NOT leak into {forbidden:?}");
    }
}

#[test]
fn map_local_commands_to_regions_narrows_annotations_and_fixes_metadata_bookshelf_invalidation() {
    let (b1, b2, g1, t1, bm1, sp1) = (
        book_id(1),
        book_id(2),
        group_id(1),
        tag_id(1),
        bookmark_id(1),
        span_id(1),
    );
    let b1_fp = Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(b1)]) };
    let bystander_fp = Footprint {
        slices: BTreeSet::from([
            StateSliceId::GroupTree,
            StateSliceId::BookSlice(b1),
            StateSliceId::BookSlice(b2),
        ]),
    };

    // Bookmark commands only dirty Bookmarks(b1), never Bookshelf or BookTagIndex.
    assert_eq!(
        map_local_commands_to_regions(
            &[LibraryCommand::AddBookmark {
                bookmark_id: bm1,
                book_id: b1,
                locator: epub_bm_loc("ch1.xhtml", "/6/2"),
                progression: None,
                label: Some(bm_label("BM")),
            }],
            &b1_fp,
        ),
        vec![RegionKind::Bookmarks(b1)]
    );

    // Span commands only dirty BookSpans(b1), never Bookshelf or BookTagIndex.
    assert_eq!(
        map_local_commands_to_regions(
            &[LibraryCommand::AddBookSpan {
                span_id: sp1,
                book_id: b1,
                locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"),
                progression: None,
                quote: quote("Q"),
                appearance: yellow_appearance(),
            }],
            &b1_fp,
        ),
        vec![RegionKind::BookSpans(b1)]
    );

    // SetBookMetadata advances Book.updated_at -> must dirty Bookshelf, ArchivedBooks, and BookDetail(b1).
    assert_eq!(
        map_local_commands_to_regions(
            &[LibraryCommand::SetBookMetadata {
                book_id: b1,
                patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("Sub"))),
            }],
            &b1_fp,
        ),
        vec![RegionKind::Bookshelf, RegionKind::ArchivedBooks, RegionKind::BookDetail(b1)]
    );

    // AddBook with no group omits GroupTree but still preserves bystander BookDetail(b2) from footprint.
    let add_root = map_local_commands_to_regions(
        &[LibraryCommand::AddBook {
            book_id: b1,
            file_hash: hash_b(1),
            book_type: BookType::Epub,
            file_size: FileSize::try_new(1024).unwrap(),
            page_count: PageCount::new(10),
            title: title("Colliding"),
            group_id: None,
        }],
        &bystander_fp,
    );
    assert!(add_root.contains(&RegionKind::Bookshelf));
    assert!(add_root.contains(&RegionKind::ArchivedBooks));
    assert!(add_root.contains(&RegionKind::BookDetail(b1)));
    assert!(add_root.contains(&RegionKind::BookDetail(b2)));
    assert!(!add_root.contains(&RegionKind::GroupTree));

    // AddBook inside a group includes GroupTree.
    let add_in_group = map_local_commands_to_regions(
        &[LibraryCommand::AddBook {
            book_id: b1,
            file_hash: hash_b(1),
            book_type: BookType::Epub,
            file_size: FileSize::try_new(1024).unwrap(),
            page_count: PageCount::new(10),
            title: title("Grouped"),
            group_id: Some(g1),
        }],
        &b1_fp,
    );
    assert!(add_in_group.contains(&RegionKind::GroupTree));

    // ArchiveBook updates Bookshelf, ArchivedBooks, and BookDetail(b1), without dirtying GroupTree.
    let archive_book = map_local_commands_to_regions(
        &[LibraryCommand::ArchiveBook { book_id: b1, archived: true }],
        &b1_fp,
    );
    assert_eq!(
        archive_book,
        vec![RegionKind::Bookshelf, RegionKind::ArchivedBooks, RegionKind::BookDetail(b1)]
    );
    assert!(!archive_book.contains(&RegionKind::GroupTree));

    // RenameTag and RecolorTag only affect TagTree, never BookTagIndex.
    let tag_fp = Footprint { slices: BTreeSet::from([StateSliceId::TagTree]) };
    assert_eq!(
        map_local_commands_to_regions(
            &[LibraryCommand::RenameTag { tag_id: t1, name: tname("Renamed") }],
            &tag_fp,
        ),
        vec![RegionKind::TagTree]
    );
    assert_eq!(
        map_local_commands_to_regions(
            &[LibraryCommand::RecolorTag { tag_id: t1, color: tcolor("#2288AA") }],
            &tag_fp,
        ),
        vec![RegionKind::TagTree]
    );

    // DeleteTag maps TagTree + BookTagIndex + affected BookDetail(b1) from footprint.
    let delete_tag = map_local_commands_to_regions(
        &[LibraryCommand::DeleteTag { tag_id: t1 }],
        &Footprint { slices: BTreeSet::from([StateSliceId::TagTree, StateSliceId::BookSlice(b1)]) },
    );
    assert_eq!(delete_tag, vec![RegionKind::TagTree, RegionKind::BookTagIndex, RegionKind::BookDetail(b1)]);
}

#[tokio::test]
async fn sync_engine_and_effect_sink_cover_all_8_projections_dirty_regions_and_evictions() {
    let dir = tempdir().unwrap();
    let cas = Arc::new(LocalCasStore::open_or_create(dir.path()).unwrap());
    let ws = WorkspaceHandle::open_local(&dir.path().join("workspaces"), &driver_cfg())
        .await
        .unwrap();
    let read_pool = ws.read_pool().clone();
    let cfg = custom_cfg(15, 30_000, 512);

    let raw1 = b"PK\x03\x04region-test-book-one";
    let raw2 = b"PK\x03\x04region-test-book-two";
    let sz1 = FileSize::try_new(raw1.len() as u64).unwrap();
    let sz2 = FileSize::try_new(raw2.len() as u64).unwrap();
    let tok1 = cas.import_payload_fsync(BookType::Epub, sz1, &mut Cursor::new(raw1)).unwrap();
    let tok2 = cas.import_payload_fsync(BookType::Epub, sz2, &mut Cursor::new(raw2)).unwrap();

    let (ev_tx, mut ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(16).unwrap());
    let (
        effect_sink,
        EngineEffectReceivers {
            mut dirty_regions_rx,
            mut notifications_rx,
        },
    ) = EngineEffectSink::bounded_channels(
        ev_tx,
        NonZeroUsize::new(64).unwrap(),
        NonZeroUsize::new(16).unwrap(),
    );

    let (sync_actor, sync_h) = SyncEngineActor::new(
        ws,
        Arc::clone(&cas),
        None,
        effect_sink.clone(),
        SyncEngineBootstrap {
            device_id: device_id(1),
            device_model: dev_model("RegionTest"),
            runtime_cfg: cfg,
            mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        },
    );
    let sync_task = tokio::spawn(sync_actor.run());

    let (g1, t1, b1, b2, bm1, sp1) = (
        group_id(1),
        tag_id(1),
        book_id(1),
        book_id(2),
        bookmark_id(1),
        span_id(1),
    );

    // 1) Seed initial library via single-tx fanout -> verify all 8 ClientReadPool projections & dirty batch.
    sync_h
        .submit_fanout_commands(vec![
            (cmd_id(1), LibraryCommand::CreateGroup { group_id: g1, name: gname("ShelfA"), parent_id: None }),
            (cmd_id(2), LibraryCommand::CreateTag {
                tag_id: t1,
                name: tname("TagA"),
                parent_id: None,
                color: tcolor("#112233"),
                value_rule: TagValueRule::FlagOnly,
            }),
            (cmd_id(3), LibraryCommand::AddBook {
                book_id: b1,
                file_hash: tok1.content_hash(),
                book_type: BookType::Epub,
                file_size: sz1,
                page_count: PageCount::new(10),
                title: title("BookOne"),
                group_id: Some(g1),
            }),
            (cmd_id(4), LibraryCommand::AddBook {
                book_id: b2,
                file_hash: tok2.content_hash(),
                book_type: BookType::Epub,
                file_size: sz2,
                page_count: PageCount::new(10),
                title: title("BookTwo"),
                group_id: None,
            }),
            (cmd_id(5), LibraryCommand::AttachBookTag { book_id: b1, tag_id: t1, value: None }),
            (cmd_id(6), LibraryCommand::AddBookmark {
                bookmark_id: bm1,
                book_id: b1,
                locator: epub_bm_loc("ch1.xhtml", "/6/2"),
                progression: None,
                label: Some(bm_label("BM1")),
            }),
            (cmd_id(7), LibraryCommand::AddBookSpan {
                span_id: sp1,
                book_id: b1,
                locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"),
                progression: None,
                quote: quote("Excerpt"),
                appearance: yellow_appearance(),
            }),
        ])
        .await
        .unwrap();

    let seed_dirty = dirty_regions_rx.try_recv().expect("dirty batch enqueued before write reply");
    for expected in [
        RegionKind::GroupTree,
        RegionKind::Bookshelf,
        RegionKind::ArchivedBooks,
        RegionKind::TagTree,
        RegionKind::BookTagIndex,
        RegionKind::BookDetail(b1),
        RegionKind::BookDetail(b2),
        RegionKind::Bookmarks(b1),
        RegionKind::BookSpans(b1),
    ] {
        assert!(seed_dirty.contains(&expected), "seed batch missing {expected:?}");
    }

    assert_eq!(query_bookshelf_cards(&read_pool).await.unwrap().len(), 2);
    assert!(query_archived_books(&read_pool).await.unwrap().is_empty());
    assert_eq!(query_book_tag_index(&read_pool).await.unwrap().len(), 1);
    assert_eq!(query_book_bookmarks(&read_pool, b1).await.unwrap().len(), 1);
    assert_eq!(query_book_spans(&read_pool, b1).await.unwrap().len(), 1);
    assert_eq!(query_group_tree(&read_pool).await.unwrap().len(), 1);
    assert_eq!(query_tag_tree(&read_pool).await.unwrap().len(), 1);
    assert!(query_book_detail(&read_pool, b1).await.unwrap().is_some());

    // 2) Mutate GroupTree, TagTree, BookDetail via SetBookMetadata -> verify updated projections & dirty regions.
    sync_h
        .submit_fanout_commands(vec![
            (cmd_id(10), LibraryCommand::RenameGroup { group_id: g1, name: gname("ShelfA-Updated") }),
            (cmd_id(11), LibraryCommand::RecolorTag { tag_id: t1, color: tcolor("#44AA66") }),
            (cmd_id(12), LibraryCommand::SetBookMetadata {
                book_id: b1,
                patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("UpdatedSub"))),
            }),
        ])
        .await
        .unwrap();
    let meta_dirty = dirty_regions_rx.try_recv().unwrap();
    for expected in [
        RegionKind::GroupTree,
        RegionKind::TagTree,
        RegionKind::Bookshelf,
        RegionKind::ArchivedBooks,
        RegionKind::BookDetail(b1),
    ] {
        assert!(meta_dirty.contains(&expected), "meta batch missing {expected:?}");
    }
    assert!(
        !meta_dirty.contains(&RegionKind::BookTagIndex),
        "RecolorTag must not over-invalidate BookTagIndex"
    );
    assert_eq!(query_group_tree(&read_pool).await.unwrap()[0].name, "ShelfA-Updated");
    assert_eq!(query_tag_tree(&read_pool).await.unwrap()[0].color, "#44AA66");
    assert_eq!(
        query_book_detail(&read_pool, b1).await.unwrap().unwrap().card.subtitle.as_deref(),
        Some("UpdatedSub")
    );

    // 3) Archive b1 -> eviction notice + ArchivedBooks contains b1, Bookshelf drops b1.
    sync_h
        .submit_local_command(cmd_id(13), LibraryCommand::ArchiveBook { book_id: b1, archived: true })
        .await
        .unwrap();
    let arch_dirty = dirty_regions_rx.try_recv().unwrap();
    assert!(arch_dirty.contains(&RegionKind::Bookshelf));
    assert!(arch_dirty.contains(&RegionKind::ArchivedBooks));
    assert!(
        !arch_dirty.contains(&RegionKind::GroupTree),
        "ArchiveBook must not over-invalidate GroupTree"
    );
    let arch_ev = tokio::time::timeout(Duration::from_secs(1), ev_rx.recv()).await.unwrap().unwrap();
    assert_eq!(arch_ev.reason, BookEvictionReason::EffectivelyArchived);
    assert!(arch_ev.book_ids.iter().any(|&id| id == b1));
    assert!(query_bookshelf_cards(&read_pool).await.unwrap().iter().all(|c| c.id != b1));
    assert!(query_archived_books(&read_pool).await.unwrap().iter().any(|c| c.id == b1));

    // 4) Unarchive b1 -> ArchivedBooks drops b1, Bookshelf restores b1.
    sync_h
        .submit_local_command(cmd_id(14), LibraryCommand::ArchiveBook { book_id: b1, archived: false })
        .await
        .unwrap();
    let _ = dirty_regions_rx.try_recv().unwrap();
    assert!(query_archived_books(&read_pool).await.unwrap().is_empty());
    assert!(query_bookshelf_cards(&read_pool).await.unwrap().iter().any(|c| c.id == b1));

    // 5) DetachBookTag, DeleteBookmark, DeleteBookSpan, DeleteBook(b2) -> projections cleared + Deleted eviction.
    sync_h
        .submit_fanout_commands(vec![
            (cmd_id(15), LibraryCommand::DetachBookTag { book_id: b1, tag_id: t1 }),
            (cmd_id(16), LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm1 }),
            (cmd_id(17), LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp1 }),
            (cmd_id(18), LibraryCommand::DeleteBook { book_id: b2 }),
        ])
        .await
        .unwrap();
    let rm_dirty = dirty_regions_rx.try_recv().unwrap();
    for expected in [
        RegionKind::BookTagIndex,
        RegionKind::Bookmarks(b1),
        RegionKind::BookSpans(b1),
        RegionKind::Bookshelf,
        RegionKind::BookDetail(b2),
    ] {
        assert!(rm_dirty.contains(&expected), "removal batch missing {expected:?}");
    }
    let del_ev = tokio::time::timeout(Duration::from_secs(1), ev_rx.recv()).await.unwrap().unwrap();
    assert_eq!(del_ev.reason, BookEvictionReason::UnsentCompacted);
    assert!(del_ev.book_ids.iter().any(|&id| id == b2));
    assert!(query_book_tag_index(&read_pool).await.unwrap().is_empty());
    assert!(query_book_bookmarks(&read_pool, b1).await.unwrap().is_empty());
    assert!(query_book_spans(&read_pool, b1).await.unwrap().is_empty());
    assert!(query_bookshelf_cards(&read_pool).await.unwrap().iter().all(|c| c.id != b2));

    // 6) ClientNotificationEvent delivery through EngineEffectSink.
    let ping = ClientNotificationEvent::CasTransferProgress { total_pending: 0, completed: 0 };
    effect_sink.publish_notification(ping.clone()).await.unwrap();
    assert_eq!(notifications_rx.recv().await, Some(ping));

    drop(read_pool);
    drop(effect_sink);
    sync_h.shutdown().await.unwrap();
    sync_task.await.unwrap().unwrap();
}
