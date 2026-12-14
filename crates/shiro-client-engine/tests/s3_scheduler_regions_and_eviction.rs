#![cfg(test)]

mod common;

use std::{collections::BTreeSet, num::NonZeroUsize, time::Duration};

use common::{
    add_book_cmd, bm_label, book_id, bookmark_id, clock_in, cmd_id, custom_cfg, driver_cfg,
    epub_bm_loc, epub_hl_loc, gname, group_id, hash_b, quote, register_in_memory_cas, span_id,
    subtitle, tag_id, tcolor, tname, yellow_appearance,
};
use shiro_client_engine::{
    BookEvictionHandler, ClientNotificationEvent, LibrarySchedulerActor, LocalCasRegistry,
    RegionBatchDiffPayload, RegionFrame, RegionKind, RegionSnapshotPayload, WorkspaceHandle,
    dag::submit_local_command,
    scheduler::map_footprint_to_regions,
};
use shiro_domain::{BookType, TagValueRule};
use shiro_protocol::{BookMetadataFieldPatch, LibraryCommand};
use shiro_sync_kernel::{Footprint, StateSliceId};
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

#[tokio::test]
async fn scheduler_drives_all_8_regions_replace_snapshot_and_keyed_diff_removals() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    let cfg = custom_cfg(500, 15, 30_000, 512);
    let cas = LocalCasRegistry::new();
    register_in_memory_cas(&cas, BookType::Epub, hash_b(1), 1024);
    register_in_memory_cas(&cas, BookType::Epub, hash_b(2), 1024);
    let (g1, t1, b1, b2, bm1, sp1) = (
        group_id(1), tag_id(1), book_id(1), book_id(2), bookmark_id(1), span_id(1),
    );

    // 1) Seed initial library with group, tag, 2 books, tag binding, bookmark, and span.
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 1_000);
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("ShelfA"), parent_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(2), LibraryCommand::CreateTag {
            tag_id: t1, name: tname("TagA"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(3), add_book_cmd(1, 1, "BookOne", Some(g1))).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(4), add_book_cmd(2, 2, "BookTwo", None)).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(5), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t1, value: None,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(6), LibraryCommand::AddBookmark {
            bookmark_id: bm1, book_id: b1, locator: epub_bm_loc("ch1.xhtml", "/6/2"),
            progression: None, label: Some(bm_label("BM1")),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(7), LibraryCommand::AddBookSpan {
            span_id: sp1, book_id: b1, locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"),
            progression: None, quote: quote("Excerpt"), appearance: yellow_appearance(),
        }).await.unwrap();
        tx.commit().await.unwrap();
    }

    let (eviction_tx, _eviction_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(16).unwrap());
    let (actor, handle, mut notif_rx) = LibrarySchedulerActor::spawn_channel(
        ws.read_pool().clone(), cfg.clone(), eviction_tx,
        NonZeroUsize::new(64).unwrap(), NonZeroUsize::new(32).unwrap(),
    );
    let actor_task = tokio::spawn(actor.run());

    // 2) Subscribe to ALL 8 RegionKind stores and verify every InitialSnapshot payload variant.
    let mut sub_shelf = handle.subscribe(RegionKind::Bookshelf).await.unwrap();
    let mut sub_arch = handle.subscribe(RegionKind::ArchivedBooks).await.unwrap();
    let mut sub_tag_idx = handle.subscribe(RegionKind::BookTagIndex).await.unwrap();
    let mut sub_bms = handle.subscribe(RegionKind::Bookmarks(b1)).await.unwrap();
    let mut sub_spans = handle.subscribe(RegionKind::BookSpans(b1)).await.unwrap();
    let mut sub_gtree = handle.subscribe(RegionKind::GroupTree).await.unwrap();
    let mut sub_ttree = handle.subscribe(RegionKind::TagTree).await.unwrap();
    let mut sub_detail = handle.subscribe(RegionKind::BookDetail(b1)).await.unwrap();

    assert!(matches!(&sub_shelf.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::Bookshelf(v)) if v.len() == 2));
    assert!(matches!(&sub_arch.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::ArchivedBooks(v)) if v.is_empty()));
    assert!(matches!(&sub_tag_idx.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::BookTagIndex(v)) if v.len() == 1));
    assert!(matches!(&sub_bms.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::Bookmarks { book_id: id, items }) if *id == b1 && items.len() == 1));
    assert!(matches!(&sub_spans.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::BookSpans { book_id: id, items }) if *id == b1 && items.len() == 1));
    assert!(matches!(&sub_gtree.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::GroupTree(v)) if v.len() == 1));
    assert!(matches!(&sub_ttree.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::TagTree(v)) if v.len() == 1));
    assert!(matches!(&sub_detail.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::BookDetail { book_id: id, detail: Some(_) }) if *id == b1));

    // 3) Mutate all 3 Snapshot regions (GroupTree, TagTree, BookDetail(b1)) -> MUST emit ReplaceSnapshot diffs!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 2_000);
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(10), LibraryCommand::RenameGroup {
            group_id: g1, name: gname("ShelfA-Updated"),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(11), LibraryCommand::RecolorTag {
            tag_id: t1, color: tcolor("#44AA66"),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(12), LibraryCommand::SetBookMetadata {
            book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("UpdatedSub"))),
        }).await.unwrap();
        tx.commit().await.unwrap();
    }
    handle.invalidate_footprint(Footprint {
        slices: BTreeSet::from([StateSliceId::GroupTree, StateSliceId::TagTree, StateSliceId::BookSlice(b1)]),
    }).await.unwrap();

    let g_frame = tokio::time::timeout(Duration::from_millis(400), sub_gtree.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(g_frame, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::ReplaceSnapshot(RegionSnapshotPayload::GroupTree(ref v))) if v[0].name == "ShelfA-Updated"));
    let t_frame = tokio::time::timeout(Duration::from_millis(400), sub_ttree.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(t_frame, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::ReplaceSnapshot(RegionSnapshotPayload::TagTree(ref v))) if v[0].color == "#44AA66"));
    let d_frame = tokio::time::timeout(Duration::from_millis(400), sub_detail.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(d_frame, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::ReplaceSnapshot(RegionSnapshotPayload::BookDetail { book_id: id, detail: Some(ref d) })) if id == b1 && d.card.subtitle.as_deref() == Some("UpdatedSub")));
    // Drain Bookshelf update emitted for SetBookMetadata(b1) before testing ArchiveBook removal.
    let _ = tokio::time::timeout(Duration::from_millis(200), sub_shelf.updates.recv()).await;

    // 4) Archive b1 -> Bookshelf.removed contains b1 AND ArchivedBooks.upserted contains b1!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 3_000), cmd_id(13), LibraryCommand::ArchiveBook {
            book_id: b1, archived: true,
        }).await.unwrap();
        tx.commit().await.unwrap();
    }
    handle.invalidate_footprint(Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(b1)]) }).await.unwrap();
    let shelf_arch = tokio::time::timeout(Duration::from_millis(400), sub_shelf.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(shelf_arch, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::Bookshelf { ref removed, .. }) if removed.contains(&b1)));
    let arch_up = tokio::time::timeout(Duration::from_millis(400), sub_arch.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(arch_up, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::ArchivedBooks { ref upserted, .. }) if upserted.iter().any(|c| c.id == b1)));

    // 5) Unarchive b1 -> ArchivedBooks.removed contains b1 AND Bookshelf.upserted contains b1!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 3_500), cmd_id(14), LibraryCommand::ArchiveBook {
            book_id: b1, archived: false,
        }).await.unwrap();
        tx.commit().await.unwrap();
    }
    handle.invalidate_footprint(Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(b1)]) }).await.unwrap();
    let arch_rm = tokio::time::timeout(Duration::from_millis(400), sub_arch.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(arch_rm, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::ArchivedBooks { ref removed, .. }) if removed.contains(&b1)));
    let shelf_back = tokio::time::timeout(Duration::from_millis(400), sub_shelf.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(shelf_back, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::Bookshelf { ref upserted, .. }) if upserted.iter().any(|c| c.id == b1)));

    // 6) DetachBookTag, DeleteBookmark, DeleteBookSpan, DeleteBook(b2) -> non-empty `removed` across ALL KeyedDiff regions!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 4_000);
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(15), LibraryCommand::DetachBookTag { book_id: b1, tag_id: t1 }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(16), LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm1 }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(17), LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp1 }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(18), LibraryCommand::DeleteBook { book_id: b2 }).await.unwrap();
        tx.commit().await.unwrap();
    }
    handle.invalidate_footprint(Footprint {
        slices: BTreeSet::from([StateSliceId::BookSlice(b1), StateSliceId::BookSlice(b2)]),
    }).await.unwrap();

    let tag_rm = tokio::time::timeout(Duration::from_millis(400), sub_tag_idx.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(tag_rm, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::BookTagIndex { ref removed, .. }) if removed.contains(&(b1, t1))));
    let bm_rm = tokio::time::timeout(Duration::from_millis(400), sub_bms.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(bm_rm, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::Bookmarks { book_id: id, ref removed, .. }) if id == b1 && removed.contains(&bm1)));
    let sp_rm = tokio::time::timeout(Duration::from_millis(400), sub_spans.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(sp_rm, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::BookSpans { book_id: id, ref removed, .. }) if id == b1 && removed.contains(&sp1)));
    let b2_rm = tokio::time::timeout(Duration::from_millis(400), sub_shelf.updates.recv()).await.unwrap().unwrap();
    assert!(matches!(b2_rm, RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::Bookshelf { ref removed, .. }) if removed.contains(&b2)));

    let ping = ClientNotificationEvent::CasTransferProgress { total_pending: 0, completed: 0 };
    handle.publish_notification(ping.clone()).await.unwrap();
    assert_eq!(notif_rx.recv().await, Some(ping));

    handle.shutdown().await.unwrap();
    actor_task.await.unwrap();
}
