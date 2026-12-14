#![cfg(test)]
mod common;

use std::{collections::BTreeSet, num::NonZeroUsize, time::Duration};
use common::{
    add_book_cmd, book_id, clock_in, cmd_id, custom_cfg, dev_model, device_id, driver_cfg, gname,
    group_id, hash_b, register_in_memory_cas, tel_header, title, ts,
};
use shiro_client_engine::{
    BookEvictionHandler, BookEvictionNotice, BookEvictionReason, ClientEngineError,
    ClientNotificationEvent, CrossDeviceProgressPrompt, LibrarySchedulerActor, LocalCasRegistry,
    LocalCasStore, RegionBatchDiffPayload, RegionFrame, RegionKind, RegionSnapshotPayload,
    SyncConnectionSnapshot, SyncEngineActor, SyncEngineBootstrap, WorkspaceHandle,
    dag::submit_local_command,
    db::ConflictInboxItemView,
    scheduler::map_footprint_to_regions,
};
use shiro_domain::{
    BookProgression, BookType, NavigationLocator, NonEmptyVec, PdfDestination,
};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    ClientPlatform, DeviceBookProgressDto, LibraryCommand, ReaderRenderMode, TelemetryPayload,
};
use shiro_sync_kernel::{Footprint, StateSliceId};
use tempfile::tempdir;

fn progress_sample(page: u32, prog: f64, is_closing_flush: bool) -> TelemetryPayload {
    TelemetryPayload::ProgressSample {
        locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } },
        chapter_index: Some(page),
        progression: BookProgression::try_new(prog).unwrap(),
        visible_start_offset: None,
        visible_end_offset: None,
        render_mode: ReaderRenderMode::FixedPage,
        is_closing_flush,
    }
}

#[tokio::test]
async fn scheduler_emits_atomic_first_frame_snapshot_then_coalesces_burst_diffs() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    // 200ms coalesce window so two independent commits inside the window MUST fold into one BatchDiff.
    let cfg = custom_cfg(500, 200, 30_000, 512);
    let cas = LocalCasRegistry::new();
    for s in 1u8..=3 {
        register_in_memory_cas(&cas, BookType::Epub, hash_b(s), 1024);
    }

    // 1) Seed B1 before subscribing.
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_000), cmd_id(1), add_book_cmd(1, 1, "Initial", None))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    let (eviction_tx, _eviction_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(16).unwrap());
    let (actor, handle, mut notif_rx) = LibrarySchedulerActor::spawn_channel(
        ws.read_pool().clone(),
        cfg.clone(),
        eviction_tx,
        NonZeroUsize::new(64).unwrap(),
        NonZeroUsize::new(32).unwrap(),
    );
    let actor_task = tokio::spawn(actor.run());

    // 2) First-frame subscription MUST atomically return InitialSnapshot immediately (bypassing 200ms coalesce window).
    let t_sub = tokio::time::Instant::now();
    let mut sub = handle.subscribe(RegionKind::Bookshelf).await.unwrap();
    assert!(t_sub.elapsed() < Duration::from_millis(120), "InitialSnapshot must bypass 200ms coalesce delay");
    match &sub.initial_snapshot {
        RegionFrame::InitialSnapshot(RegionSnapshotPayload::Bookshelf(cards)) => {
            assert_eq!(cards.len(), 1);
            assert_eq!(cards[0].title, "Initial");
        }
        other => panic!("first frame MUST be InitialSnapshot(Bookshelf), got {other:?}"),
    }

    // 3) Verify footprint-to-region mapping & that unsubscribed TagTree invalidation emits zero frames on Bookshelf.
    let tag_fp = Footprint { slices: BTreeSet::from([StateSliceId::TagTree]) };
    assert!(map_footprint_to_regions(&tag_fp).contains(&RegionKind::TagTree));
    handle.invalidate_footprint(tag_fp).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(260), sub.updates.recv()).await.is_err(),
        "unsubscribed TagTree invalidation must emit zero frames to Bookshelf subscriber"
    );

    // 4) Two INDEPENDENT write transactions committed & invalidated inside the same 200ms coalesce window:
    //    A buggy non-coalescing scheduler emits an intermediate "DraftB2" frame and fails!
    //    A compliant coalescing scheduler folds both commits into ONE CoalescedBatchDiff with "FinalB2" + "BookB3".
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 2_000), cmd_id(2), add_book_cmd(2, 2, "DraftB2", None))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    handle
        .invalidate_footprint(Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(book_id(2))]) })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 2_010), cmd_id(3), LibraryCommand::SetBookTitle {
            book_id: book_id(2), title: title("FinalB2"),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 2_020), cmd_id(4), add_book_cmd(3, 3, "BookB3", None))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    handle
        .invalidate_footprint(Footprint {
            slices: BTreeSet::from([StateSliceId::BookSlice(book_id(2)), StateSliceId::BookSlice(book_id(3))]),
        })
        .await
        .unwrap();

    let frame = tokio::time::timeout(Duration::from_millis(600), sub.updates.recv())
        .await
        .expect("coalesced batch diff must arrive")
        .unwrap();
    match frame {
        RegionFrame::CoalescedBatchDiff(RegionBatchDiffPayload::Bookshelf { upserted, removed }) => {
            assert!(removed.is_empty());
            let b2_card = upserted.iter().find(|c| c.id == book_id(2)).expect("FinalB2 in folded diff");
            assert_eq!(b2_card.title, "FinalB2", "intermediate DraftB2 frame must NEVER leak");
            assert!(upserted.iter().any(|c| c.id == book_id(3) && c.title == "BookB3"));
        }
        other => panic!("expected single CoalescedBatchDiff(Bookshelf), got {other:?}"),
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(260), sub.updates.recv()).await.is_err(),
        "cross-tx burst invalidations within window must NOT emit uncoalesced extra frames"
    );

    // 5) Unsubscribe silences all subsequent invalidations on that subscription.
    handle.unsubscribe(sub.id).await.unwrap();
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 3_000), cmd_id(5), LibraryCommand::SetBookTitle {
            book_id: book_id(3), title: title("SilentAfterUnsub"),
        }).await.unwrap();
        tx.commit().await.unwrap();
    }
    handle
        .invalidate_footprint(Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(book_id(3))]) })
        .await
        .unwrap();
    let after_unsub = tokio::time::timeout(Duration::from_millis(260), sub.updates.recv()).await;
    assert!(
        matches!(after_unsub, Err(_) | Ok(None)),
        "unsubscribed region must receive zero subsequent frames, got {after_unsub:?}"
    );

    // 6) publish_notification delivers ALL 3 ClientNotificationEvent variants on notif_rx.
    let notif_conflict = ClientNotificationEvent::ConflictInboxUpdated(vec![ConflictInboxItemView {
        command_id: cmd_id(99), error_code: ErrorCode::BookPurged, detected_at: ts(4_000),
    }]);
    let notif_progress = ClientNotificationEvent::CrossDeviceProgress(CrossDeviceProgressPrompt {
        book_id: book_id(1),
        newer_remote_devices: NonEmptyVec::singleton(DeviceBookProgressDto {
            device_id: device_id(2), device_model: dev_model("Phone"), device_alias: None,
            platform: ClientPlatform::Android, updated_at: ts(4_100),
            locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 9 } },
            progression: BookProgression::try_new(0.55).unwrap(),
        }),
    });
    let notif_cas = ClientNotificationEvent::CasTransferProgress { total_pending: 3, completed: 1 };
    for ev in [&notif_conflict, &notif_progress, &notif_cas] {
        handle.publish_notification(ev.clone()).await.unwrap();
    }
    assert_eq!(notif_rx.recv().await, Some(notif_conflict));
    assert_eq!(notif_rx.recv().await, Some(notif_progress));
    assert_eq!(notif_rx.recv().await, Some(notif_cas));

    handle.shutdown().await.unwrap();
    actor_task.await.unwrap();
}

#[tokio::test]
async fn book_eviction_flushes_tail_progress_bypassing_debounce_before_emitting_notice() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(&dir.path().join("workspaces"), &driver_cfg()).await.unwrap();
    // PROGRESS_SAMPLE_DEBOUNCE = 1_500..2_000ms (custom_cfg default)
    let cfg = custom_cfg(500, 15, 30_000, 512);
    let cas_store = std::sync::Arc::new(LocalCasStore::open_or_create(
        dir.path().join("cas"), dir.path().join("staging"), dir.path().join("covers"),
    ).unwrap());
    register_in_memory_cas(cas_store.registry(), BookType::Epub, hash_b(7), 1024);
    register_in_memory_cas(cas_store.registry(), BookType::Epub, hash_b(8), 1024);
    let (g1, b1, b_direct) = (group_id(7), book_id(7), book_id(8));

    // 1) Seed book in group G1 and archive G1 -> EffectivelyArchived; also directly ArchiveBook(b_direct, true) -> EffectivelyArchived.
    let (eviction_notice, direct_notice) = {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 10_000), cmd_id(10), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("Reading"), parent_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 10_000), cmd_id(11), add_book_cmd(7, 7, "ActiveRead", Some(g1)))
            .await
            .unwrap();
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 10_000), cmd_id(13), add_book_cmd(8, 8, "DirectRead", None))
            .await
            .unwrap();
        let out_group = submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 10_100), cmd_id(12),
            LibraryCommand::ArchiveGroup { group_id: g1, archived: true }).await.unwrap();
        let out_direct = submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 10_150), cmd_id(14),
            LibraryCommand::ArchiveBook { book_id: b_direct, archived: true }).await.unwrap();
        tx.commit().await.unwrap();
        (
            out_group.eviction_notice.expect("archiving ancestor group MUST emit eviction notice for B1"),
            out_direct.eviction_notice.expect("direct ArchiveBook(true) MUST emit eviction notice for b_direct"),
        )
    };
    assert_eq!(eviction_notice.reason, BookEvictionReason::EffectivelyArchived);
    assert_eq!(*eviction_notice.book_ids.head(), b1);
    assert_eq!(direct_notice.reason, BookEvictionReason::EffectivelyArchived);
    assert_eq!(*direct_notice.book_ids.head(), b_direct);

    // 1b) Direct BookEvictionHandler::try_notify & notify contract (bounded capacity=1 backpressure + closed receiver error).
    {
        let (cap1_tx, mut cap1_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(1).unwrap());
        cap1_tx.try_notify(direct_notice.clone()).unwrap();
        assert!(cap1_tx.try_notify(eviction_notice.clone()).is_err(), "full capacity-1 channel must reject non-blocking try_notify");
        assert_eq!(cap1_rx.recv().await, Some(direct_notice.clone()));
        cap1_tx.notify(eviction_notice.clone()).await.unwrap();
        assert_eq!(cap1_rx.recv().await, Some(eviction_notice.clone()));
        drop(cap1_rx);
        assert!(matches!(
            cap1_tx.try_notify(direct_notice.clone()),
            Err(ClientEngineError::ActorChannelClosed { .. })
        ));
        assert!(matches!(
            cap1_tx.notify(direct_notice).await,
            Err(ClientEngineError::ActorChannelClosed { .. })
        ));
    }

    // 2) Drive eviction delivery through real LibrarySchedulerActor (`sched_handle.trigger_eviction`)
    //    and drive debounce-bypassing tail flush through real SyncEngineActor (`record_telemetry` + `on_book_closed`).
    let (eviction_tx, mut eviction_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched_actor, sched_handle, mut notif_rx) = LibrarySchedulerActor::spawn_channel(
        ws.read_pool().clone(), cfg.clone(), eviction_tx,
        NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap(),
    );
    let sched_task = tokio::spawn(sched_actor.run());
    let cas_notif = ClientNotificationEvent::CasTransferProgress { total_pending: 1, completed: 1 };
    sched_handle.publish_notification(cas_notif.clone()).await.unwrap();
    assert_eq!(notif_rx.recv().await, Some(cas_notif));

    let remote_notice = BookEvictionNotice {
        book_ids: NonEmptyVec::singleton(b1),
        reason: BookEvictionReason::Deleted,
    };
    sched_handle.trigger_eviction(eviction_notice.clone()).await.unwrap();
    sched_handle.trigger_eviction(remote_notice.clone()).await.unwrap();
    assert_eq!(eviction_rx.recv().await, Some(eviction_notice));
    assert_eq!(eviction_rx.recv().await, Some(remote_notice));

    let (sync_actor, sync_handle) = SyncEngineActor::new(
        ws, cas_store, None, sched_handle.clone(),
        SyncEngineBootstrap {
            device_id: device_id(1), device_model: dev_model("DesktopTest"),
            platform: ClientPlatform::Linux, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        },
    );
    assert_eq!(*sync_handle.status_receiver().borrow(), SyncConnectionSnapshot::OfflineLocalOnly);
    let sync_task = tokio::spawn(sync_actor.run());

    // Record reading progress at t = 10_000ms, then close book ONLY 100ms later (<< 1_500ms PROGRESS_SAMPLE_DEBOUNCE!).
    sync_handle
        .record_telemetry(tel_header(1, b1, 10_000, 100), progress_sample(5, 0.20, false))
        .await
        .unwrap();
    sync_handle
        .on_book_closed(
            b1,
            (tel_header(2, b1, 10_100, 200), progress_sample(6, 0.24, true)),
            tel_header(3, b1, 10_101, 201),
        )
        .await
        .unwrap();

    let opened = sync_handle.on_book_opened(b1).await.unwrap().unwrap();
    assert_eq!(opened.updated_at, ts(10_100), "on_book_closed tail flush MUST bypass PROGRESS_SAMPLE_DEBOUNCE");
    assert_eq!(sync_handle.query_cross_device_progress(b1).await.unwrap(), None, "offline cross-device query silently falls back");

    sync_handle.shutdown().await.unwrap();
    sync_task.await.unwrap().unwrap();
    sched_handle.shutdown().await.unwrap();
    sched_task.await.unwrap();
}
