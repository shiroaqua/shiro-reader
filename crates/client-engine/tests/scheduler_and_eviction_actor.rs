#![cfg(test)]
mod common;

use std::{io::Cursor, num::NonZeroUsize, sync::Arc};

use client_engine::{
    BookEvictionHandler, BookEvictionNotice, BookEvictionReason, ClientEngineError,
    ClientNotificationEvent, CrossDeviceProgressPrompt, EngineEffectReceivers, EngineEffectSink,
    LocalCasStore, RegionKind, SyncConnectionSnapshot, SyncEngineActor, SyncEngineBootstrap,
    WorkspaceHandle,
    dag::submit_local_command,
    db::{ConflictInboxItemView, query_archived_books, query_bookshelf_cards},
};
use common::{
    add_book_cmd, bm_label, book_id, bookmark_id, clock_in, cmd_id, custom_cfg, dev_model,
    device_id, driver_cfg, epub_bm_loc, epub_hl_loc, gname, group_id, hash_b, quote,
    register_in_memory_cas, span_id, subtitle, tel_header, title, ts, yellow_appearance,
};
use domain::{BookProgression, BookType, FileSize, NavigationLocator, PageCount, PdfDestination};
use error_catalog::ErrorCode;
use protocol::{
    BookMetadataFieldPatch, ClientPlatform, DeviceBookProgressDto, LibraryCommand, NonEmptyVec,
    ReaderRenderMode, TelemetryPayload,
};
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
async fn engine_effect_sink_enqueues_before_write_reply_delivers_all_notifications_and_tolerates_closed_receivers() {
    let dir = tempdir().unwrap();
    let cas = Arc::new(LocalCasStore::open_or_create(dir.path()).unwrap());
    let ws = WorkspaceHandle::open_local(&dir.path().join("workspaces"), &driver_cfg())
        .await
        .unwrap();
    let read_pool = ws.read_pool().clone();
    let cfg = custom_cfg(15, 30_000, 512);

    let raw1 = b"PK\x03\x04effect-sink-book-1";
    let raw2 = b"PK\x03\x04effect-sink-book-2";
    let sz1 = FileSize::try_new(raw1.len() as u64).unwrap();
    let sz2 = FileSize::try_new(raw2.len() as u64).unwrap();
    let tok1 = cas.import_payload_fsync(BookType::Epub, sz1, &mut Cursor::new(raw1)).unwrap();
    let tok2 = cas.import_payload_fsync(BookType::Epub, sz2, &mut Cursor::new(raw2)).unwrap();

    let (ev_tx, ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(16).unwrap());
    let (
        effect_sink,
        EngineEffectReceivers {
            mut dirty_regions_rx,
            mut notifications_rx,
        },
    ) = EngineEffectSink::bounded_channels(
        ev_tx,
        NonZeroUsize::new(64).unwrap(),
        NonZeroUsize::new(32).unwrap(),
    );

    // 1) All 3 ClientNotificationEvent variants deliver in order through EngineEffectSink.
    let notif_conflict = ClientNotificationEvent::ConflictInboxUpdated(vec![ConflictInboxItemView {
        command_id: cmd_id(99),
        error_code: ErrorCode::BookPurged,
        detected_at: ts(4_000),
    }]);
    let notif_progress = ClientNotificationEvent::CrossDeviceProgress(CrossDeviceProgressPrompt {
        book_id: book_id(1),
        newer_remote_devices: NonEmptyVec::singleton(DeviceBookProgressDto {
            device_id: device_id(2),
            device_model: dev_model("Phone"),
            device_alias: None,
            platform: ClientPlatform::Android,
            updated_at: ts(4_100),
            locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 9 } },
            progression: BookProgression::try_new(0.55).unwrap(),
        }),
    });
    let notif_cas = ClientNotificationEvent::CasTransferProgress { total_pending: 3, completed: 1 };
    for ev in [&notif_conflict, &notif_progress, &notif_cas] {
        effect_sink.publish_notification(ev.clone()).await.unwrap();
    }
    assert_eq!(notifications_rx.recv().await, Some(notif_conflict));
    assert_eq!(notifications_rx.recv().await, Some(notif_progress));
    assert_eq!(notifications_rx.recv().await, Some(notif_cas.clone()));

    // 2) Mount real SyncEngineActor and verify commit -> enqueue -> reply ordering (try_recv succeeds immediately).
    let (sync_actor, sync_handle) = SyncEngineActor::new(
        ws,
        Arc::clone(&cas),
        None,
        effect_sink.clone(),
        SyncEngineBootstrap {
            device_id: device_id(1),
            device_model: dev_model("SinkTest"),
            runtime_cfg: cfg,
            mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        },
    );
    let sync_task = tokio::spawn(sync_actor.run());

    let (b1, b2, bm1, sp1) = (book_id(1), book_id(2), bookmark_id(1), span_id(1));

    sync_handle
        .submit_local_command(
            cmd_id(1),
            LibraryCommand::AddBook {
                book_id: b1,
                file_hash: tok1.content_hash(),
                book_type: BookType::Epub,
                file_size: sz1,
                page_count: PageCount::new(10),
                title: title("Same Title"),
                group_id: None,
            },
        )
        .await
        .unwrap();
    let add_b1_regions = dirty_regions_rx
        .try_recv()
        .expect("dirty regions MUST be enqueued before submit_local_command returns");
    assert_eq!(
        add_b1_regions,
        vec![RegionKind::Bookshelf, RegionKind::ArchivedBooks, RegionKind::BookDetail(b1)]
    );

    // Adding a second root book in the same canonical stem family (`"Same Title (1)"`)
    // expands the Rule G-7(2) bystander stem chain in affected_footprint -> BookDetail(b1) included!
    sync_handle
        .submit_local_command(
            cmd_id(2),
            LibraryCommand::AddBook {
                book_id: b2,
                file_hash: tok2.content_hash(),
                book_type: BookType::Epub,
                file_size: sz2,
                page_count: PageCount::new(10),
                title: title("Same Title (1)"),
                group_id: None,
            },
        )
        .await
        .unwrap();
    let add_b2_regions = dirty_regions_rx
        .try_recv()
        .expect("dirty regions for colliding AddBook must be immediately present");
    assert!(add_b2_regions.contains(&RegionKind::BookDetail(b2)));
    assert!(
        add_b2_regions.contains(&RegionKind::BookDetail(b1)),
        "Rule G-7(2) bystander book split must invalidate BookDetail(b1), got {add_b2_regions:?}"
    );

    // SetBookMetadata must dirty Bookshelf, ArchivedBooks, and BookDetail(b1).
    sync_handle
        .submit_local_command(
            cmd_id(3),
            LibraryCommand::SetBookMetadata {
                book_id: b1,
                patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("MetaSub"))),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        dirty_regions_rx.try_recv().unwrap(),
        vec![RegionKind::Bookshelf, RegionKind::ArchivedBooks, RegionKind::BookDetail(b1)]
    );

    // AddBookmark must ONLY dirty Bookmarks(b1).
    sync_handle
        .submit_local_command(
            cmd_id(4),
            LibraryCommand::AddBookmark {
                bookmark_id: bm1,
                book_id: b1,
                locator: epub_bm_loc("ch1.xhtml", "/6/2"),
                progression: None,
                label: Some(bm_label("BM1")),
            },
        )
        .await
        .unwrap();
    assert_eq!(dirty_regions_rx.try_recv().unwrap(), vec![RegionKind::Bookmarks(b1)]);

    // AddBookSpan must ONLY dirty BookSpans(b1).
    sync_handle
        .submit_local_command(
            cmd_id(5),
            LibraryCommand::AddBookSpan {
                span_id: sp1,
                book_id: b1,
                locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"),
                progression: None,
                quote: quote("SpanQuote"),
                appearance: yellow_appearance(),
            },
        )
        .await
        .unwrap();
    assert_eq!(dirty_regions_rx.try_recv().unwrap(), vec![RegionKind::BookSpans(b1)]);

    // 3) Dropping all downstream receivers while SyncEngineActor is running MUST NOT turn
    //    committed writes or archive evictions into Err, while direct sink methods report ActorChannelClosed.
    drop(dirty_regions_rx);
    drop(notifications_rx);
    drop(ev_rx);

    assert!(matches!(
        effect_sink.invalidate_regions(vec![RegionKind::Bookshelf]).await,
        Err(ClientEngineError::ActorChannelClosed { .. })
    ));
    assert!(matches!(
        effect_sink.publish_notification(notif_cas).await,
        Err(ClientEngineError::ActorChannelClosed { .. })
    ));

    let archived_out = sync_handle
        .submit_local_command(
            cmd_id(6),
            LibraryCommand::ArchiveBook { book_id: b1, archived: true },
        )
        .await
        .expect("committed local write MUST stay Ok even when downstream observer channels are closed");
    assert!(archived_out.eviction_notice.is_some());
    assert!(query_bookshelf_cards(&read_pool).await.unwrap().iter().all(|c| c.id != b1));
    assert!(query_archived_books(&read_pool).await.unwrap().iter().any(|c| c.id == b1));

    drop(read_pool);
    drop(effect_sink);
    sync_handle.shutdown().await.unwrap();
    sync_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn book_eviction_flushes_tail_progress_bypassing_debounce_before_emitting_notice() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(&dir.path().join("workspaces"), &driver_cfg()).await.unwrap();
    // PROGRESS_SAMPLE_DEBOUNCE = 1_500..2_000ms (custom_cfg default)
    let cfg = custom_cfg(15, 30_000, 512);
    let cas_store = Arc::new(LocalCasStore::open_or_create(dir.path()).unwrap());
    register_in_memory_cas(cas_store.registry(), BookType::Epub, hash_b(7), 1024);
    register_in_memory_cas(cas_store.registry(), BookType::Epub, hash_b(8), 1024);

    // 1) Seed group G1 and books B1 (inside G1) + b_direct (root), then test BOTH ancestor ArchiveGroup
    //    AND direct ArchiveBook(true) -> Rule G-9(3) emits BookEvictionNotice for both!
    let (g1, b1, b_direct) = (group_id(7), book_id(7), book_id(8));
    let (eviction_notice, direct_notice) = {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), clock_in(1, 10_000), cmd_id(10),
            LibraryCommand::CreateGroup { group_id: g1, name: gname("Reading"), parent_id: None }).await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), clock_in(1, 10_000), cmd_id(11), add_book_cmd(7, 7, "ActiveRead", Some(g1)))
            .await
            .unwrap();
        submit_local_command(&mut tx, cas_store.registry(), clock_in(1, 10_000), cmd_id(13), add_book_cmd(8, 8, "DirectRead", None))
            .await
            .unwrap();
        let out_group = submit_local_command(&mut tx, cas_store.registry(), clock_in(1, 10_100), cmd_id(12),
            LibraryCommand::ArchiveGroup { group_id: g1, archived: true }).await.unwrap();
        let out_direct = submit_local_command(&mut tx, cas_store.registry(), clock_in(1, 10_150), cmd_id(14),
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

    // 2) Drive eviction delivery through EngineEffectSink (`effect_sink.trigger_eviction`)
    //    and drive debounce-bypassing tail flush through real SyncEngineActor (`record_telemetry` + `on_book_closed`).
    let (eviction_tx, mut eviction_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (
        effect_sink,
        EngineEffectReceivers {
            dirty_regions_rx: _dirty_rx,
            mut notifications_rx,
        },
    ) = EngineEffectSink::bounded_channels(
        eviction_tx,
        NonZeroUsize::new(16).unwrap(),
        NonZeroUsize::new(16).unwrap(),
    );
    let cas_notif = ClientNotificationEvent::CasTransferProgress { total_pending: 1, completed: 1 };
    effect_sink.publish_notification(cas_notif.clone()).await.unwrap();
    assert_eq!(notifications_rx.recv().await, Some(cas_notif));

    let remote_notice = BookEvictionNotice {
        book_ids: NonEmptyVec::singleton(b1),
        reason: BookEvictionReason::Deleted,
    };
    effect_sink.trigger_eviction(eviction_notice.clone()).await.unwrap();
    effect_sink.trigger_eviction(remote_notice.clone()).await.unwrap();
    assert_eq!(eviction_rx.recv().await, Some(eviction_notice));
    assert_eq!(eviction_rx.recv().await, Some(remote_notice));

    let (sync_actor, sync_handle) = SyncEngineActor::new(
        ws,
        cas_store,
        None,
        effect_sink,
        SyncEngineBootstrap {
            device_id: device_id(1),
            device_model: dev_model("DesktopTest"),
            runtime_cfg: cfg,
            mailbox_capacity: NonZeroUsize::new(32).unwrap(),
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
}
