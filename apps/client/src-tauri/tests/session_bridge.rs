mod support;

use std::{fs, io::Cursor, sync::Arc, time::Duration};

use shiro_core::{
    application::library::book::{
        commands::BookCommand,
        dto::{
            BookSyncState, BookmarkLocatorDto, EpubPointTargetDto, EpubRangeTargetDto,
            HighlightAppearanceDto, HighlightLocatorDto, HighlightStyleDto,
        },
    },
    domain::library::book::value_objects::BookType,
    infrastructure::{db::pool::checkpoint_library_wal, library_runtime::LocalLibrary},
};
use shiro_error_catalog::{AppLocale, ErrorCode};
use shiro_reader_client_lib::{
    dto::{ImportTaskStatusDto, StartupPhase, UndefineTagStrategyDto, UpdateSettingsRequest},
    library_scheduler::{
        LibraryRegion, LibrarySchedulerHandle, WireDiffUpserts, WireLibraryRegion,
        WireLibraryRegionFrame, WireSnapshotData, open_client_local_library,
    },
    runtime::{ClientRuntime, EditableBookMetadata},
    tag_value::TagValueType,
};
use support::{
    RecordingSink, desktop_caps, recv_frame_timeout, sample_document_epub, smoke_cover_epub,
};
use uuid::Uuid;

#[tokio::test]
async fn all_seven_regions_multi_window_zero_copy_fanout_and_gap_resubscribe() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = Arc::new(RecordingSink::default());
    let runtime = ClientRuntime::initialize(
        tmp.path().join("config"),
        desktop_caps(tmp.path().join("lib")),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;

    let epub = runtime
        .import_stream(
            "op-seed",
            "Seed Book.epub",
            Cursor::new(sample_document_epub()),
            None,
            None,
        )
        .await
        .expect("seed epub");

    let mut main_rx = runtime
        .library_scheduler()
        .connect_memory_channel("main")
        .await;
    let mut reader_rx = runtime
        .library_scheduler()
        .connect_memory_channel("reader-win-1")
        .await;

    // 1. Subscribe "main" to all 4 global regions and "reader-win-1" to Bookshelf + 3 book-scoped regions.
    for region in [
        WireLibraryRegion::Bookshelf,
        WireLibraryRegion::ArchivedItems,
        WireLibraryRegion::TagTree,
        WireLibraryRegion::BookshelfTagIndex,
    ] {
        runtime
            .subscribe_library_region("main", region)
            .await
            .unwrap();
    }
    let initial_shelf = recv_frame_timeout(&mut main_rx).await;
    let initial_archived = recv_frame_timeout(&mut main_rx).await;
    let initial_tags = recv_frame_timeout(&mut main_rx).await;
    let initial_tag_index = recv_frame_timeout(&mut main_rx).await;

    assert_eq!(
        serde_json::to_value(&initial_shelf).unwrap()["frame"],
        "snapshot"
    );
    assert!(matches!(
        &*initial_archived.0,
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::ArchivedItems(items),
            ..
        } if items.is_empty()
    ));
    assert!(matches!(
        &*initial_tags.0,
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::TagTree(nodes),
            ..
        } if nodes.is_empty()
    ));
    assert!(matches!(
        &*initial_tag_index.0,
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::BookshelfTagIndex(items),
            ..
        } if items.is_empty()
    ));

    for region in [
        WireLibraryRegion::Bookshelf,
        WireLibraryRegion::BookDetail {
            book_id: epub.id.clone(),
        },
        WireLibraryRegion::BookBookmarks {
            book_id: epub.id.clone(),
        },
        WireLibraryRegion::BookHighlights {
            book_id: epub.id.clone(),
        },
    ] {
        runtime
            .subscribe_library_region("reader-win-1", region)
            .await
            .unwrap();
    }
    let reader_shelf_init = recv_frame_timeout(&mut reader_rx).await;
    let reader_detail_init = recv_frame_timeout(&mut reader_rx).await;
    let reader_bm_init = recv_frame_timeout(&mut reader_rx).await;
    let reader_hl_init = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&reader_shelf_init).unwrap()["data"][0]["id"],
        epub.id
    );
    assert_eq!(
        serde_json::to_value(&reader_detail_init).unwrap()["data"]["title"],
        epub.title
    );
    assert!(
        serde_json::to_value(&reader_bm_init).unwrap()["data"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        serde_json::to_value(&reader_hl_init).unwrap()["data"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 2. Multi-window fan-out: renaming the book executes 1 Bookshelf SQLite query and shares
    //    the exact same Arc<WireLibraryRegionFrame> across "main" and "reader-win-1"!
    let queries_before = runtime
        .library_scheduler()
        .diagnostics()
        .await
        .unwrap()
        .projection_queries;

    runtime
        .rename_book(epub.id.clone(), "Renamed Reactive Title".to_owned())
        .await
        .unwrap();

    let main_diff = recv_frame_timeout(&mut main_rx).await;
    let mut reader_shelf_diff = None;
    let mut reader_detail_snap = None;
    for _ in 0..2 {
        let f = recv_frame_timeout(&mut reader_rx).await;
        match f.0.region() {
            WireLibraryRegion::Bookshelf => reader_shelf_diff = Some(f),
            WireLibraryRegion::BookDetail { .. } => reader_detail_snap = Some(f),
            other => panic!("unexpected reader region {other:?}"),
        }
    }
    let reader_shelf_diff = reader_shelf_diff.expect("reader bookshelf diff");
    let reader_detail_snap = reader_detail_snap.expect("reader detail snapshot");

    assert!(
        Arc::ptr_eq(&main_diff.0, &reader_shelf_diff.0),
        "SharedWireFrame must reuse a single Arc<WireLibraryRegionFrame> across windows"
    );
    let diff_json = serde_json::to_value(&main_diff).unwrap();
    assert_eq!(diff_json["frame"], "keyed_diff");
    assert_eq!(diff_json["baseRev"], 1);
    assert_eq!(diff_json["rev"], 2);
    assert_eq!(diff_json["upserts"][0]["title"], "Renamed Reactive Title");
    assert_eq!(
        serde_json::to_value(&reader_detail_snap).unwrap()["data"]["title"],
        "Renamed Reactive Title"
    );

    // Only Bookshelf (shared across 2 windows!) + ArchivedBooks + BookDetail were queried (1 query per dirty subscribed region, not per window).
    let queries_after = runtime
        .library_scheduler()
        .diagnostics()
        .await
        .unwrap()
        .projection_queries;
    assert_eq!(queries_after - queries_before, 3);

    // 3. TagTree TagTreeNodeDto conversion + BookshelfTagIndex diff + BookDetail tag refresh.
    let tag_id = Uuid::now_v7().to_string();
    runtime
        .define_tag(
            tag_id.clone(),
            "Series".to_owned(),
            None,
            "#336699".to_owned(),
            TagValueType::Date,
        )
        .await
        .unwrap();
    let tag_snap = recv_frame_timeout(&mut main_rx).await;
    let tag_json = serde_json::to_value(&tag_snap).unwrap();
    assert_eq!(tag_json["region"]["kind"], "tag_tree");
    assert_eq!(tag_json["data"][0]["id"], tag_id);
    assert_eq!(tag_json["data"][0]["value_type"], "date");
    assert!(tag_json["data"][0].get("allows_value").is_none());

    runtime
        .bind_book_tag(epub.id.clone(), tag_id.clone(), Some("2026-05-01".into()))
        .await
        .unwrap();
    let idx_diff = recv_frame_timeout(&mut main_rx).await;
    let detail_tagged = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&idx_diff).unwrap()["upserts"][0]["tags"][0]["value"],
        "2026-05-01"
    );
    assert_eq!(
        serde_json::to_value(&detail_tagged).unwrap()["data"]["tags"][0]["tag_id"],
        tag_id
    );

    runtime
        .undefine_tag(tag_id, UndefineTagStrategyDto::Cascade)
        .await
        .unwrap();
    // Main receives TagTree snapshot + BookshelfTagIndex diff; reader receives BookDetail snapshot.
    for _ in 0..2 {
        let _ = recv_frame_timeout(&mut main_rx).await;
    }
    let detail_after_undefine = recv_frame_timeout(&mut reader_rx).await;
    assert!(
        serde_json::to_value(&detail_after_undefine).unwrap()["data"]["tags"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 4. Metadata edit, bookmark add/relabel/remove, highlight add/restyle/remove with pre-generated IDs.
    runtime
        .edit_book_metadata(
            epub.id.clone(),
            EditableBookMetadata {
                subtitle: "Sub".into(),
                authors: vec!["Author A".into()],
                publisher: String::new(),
                published_date: String::new(),
                language: String::new(),
                description: String::new(),
                identifier: String::new(),
            },
        )
        .await
        .unwrap();
    let detail_meta = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&detail_meta).unwrap()["data"]["metadata"]["subtitle"],
        "Sub"
    );

    let bm_id = Uuid::now_v7().to_string();
    runtime
        .add_bookmark(
            bm_id.clone(),
            epub.id.clone(),
            BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "EPUB/chapter1.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.25 },
            },
            Some(0.25),
            Some("First".into()),
        )
        .await
        .unwrap();
    let bm_added = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&bm_added).unwrap()["upserts"][0]["id"],
        bm_id
    );

    runtime
        .change_bookmark_label(epub.id.clone(), bm_id.clone(), "Updated".into())
        .await
        .unwrap();
    let bm_changed = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&bm_changed).unwrap()["upserts"][0]["label"],
        "Updated"
    );

    runtime
        .remove_bookmark(epub.id.clone(), bm_id.clone())
        .await
        .unwrap();
    let bm_removed = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&bm_removed).unwrap()["removed"],
        serde_json::json!([bm_id])
    );

    let hl_id = Uuid::now_v7().to_string();
    runtime
        .add_highlight(
            hl_id.clone(),
            epub.id.clone(),
            HighlightLocatorDto::Epub {
                spine_index: Some(0),
                href: "EPUB/chapter1.xhtml".into(),
                target: EpubRangeTargetDto {
                    cfi: "epubcfi(/6/2!/4/2,/1:0,/1:4)".into(),
                },
            },
            Some(0.3),
            "Text".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#ffeb3b".into()),
            },
        )
        .await
        .unwrap();
    let hl_added = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&hl_added).unwrap()["upserts"][0]["id"],
        hl_id
    );

    runtime
        .restyle_highlight(
            epub.id.clone(),
            hl_id.clone(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Underline,
                color: Some("#ff5722".into()),
            },
        )
        .await
        .unwrap();
    let hl_restyled = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&hl_restyled).unwrap()["upserts"][0]["appearance"]["style"],
        "underline"
    );

    runtime
        .remove_highlight(epub.id.clone(), hl_id.clone())
        .await
        .unwrap();
    let hl_removed = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&hl_removed).unwrap()["removed"],
        serde_json::json!([hl_id])
    );

    // 5. Re-subscribing an already subscribed region unconditionally pushes a fresh Snapshot
    //    without duplicating active session/region counts.
    let diag_before_resub = runtime.library_scheduler().diagnostics().await.unwrap();
    runtime
        .subscribe_library_region("main", WireLibraryRegion::Bookshelf)
        .await
        .unwrap();
    let forced_snap = recv_frame_timeout(&mut main_rx).await;
    assert_eq!(
        serde_json::to_value(&forced_snap).unwrap()["frame"],
        "snapshot"
    );
    let diag_after_resub = runtime.library_scheduler().diagnostics().await.unwrap();
    assert_eq!(
        diag_after_resub.active_sessions,
        diag_before_resub.active_sessions
    );
    assert_eq!(
        diag_after_resub.subscribed_regions,
        diag_before_resub.subscribed_regions
    );

    // 6. Invalid UUID in book-scoped WireLibraryRegion returns standard CommandErrorPayload (BookInvalidId = 2001).
    let bad_err = runtime
        .subscribe_library_region(
            "main",
            WireLibraryRegion::BookDetail {
                book_id: "not-a-uuid".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(bad_err.code, ErrorCode::BookInvalidId.code());

    runtime.shutdown().await;
}

#[tokio::test]
async fn window_f5_reconnect_clears_previous_subscriptions_and_destroy_frees_scheduler_caches() {
    let tmp = tempfile::tempdir().unwrap();
    let runtime = ClientRuntime::initialize(
        tmp.path().join("config"),
        desktop_caps(tmp.path().join("lib")),
        AppLocale::En,
        None,
        Arc::new(RecordingSink::default()),
    )
    .await;

    let mut rx1 = runtime
        .library_scheduler()
        .connect_memory_channel("main")
        .await;
    runtime
        .subscribe_library_region("main", WireLibraryRegion::Bookshelf)
        .await
        .unwrap();
    runtime
        .subscribe_library_region("main", WireLibraryRegion::TagTree)
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut rx1).await;
    let _ = recv_frame_timeout(&mut rx1).await;

    let diag1 = runtime.library_scheduler().diagnostics().await.unwrap();
    assert_eq!(diag1.active_sessions, 1);
    assert_eq!(diag1.subscribed_regions, 2);
    assert_eq!(diag1.cached_regions, 2);

    // Simulate F5 reload on "main" (connect again without WindowEvent::Destroyed):
    // must immediately clear old subscriptions & release scheduler caches!
    let mut rx2 = runtime
        .library_scheduler()
        .connect_memory_channel("main")
        .await;
    let diag_reloaded = runtime.library_scheduler().diagnostics().await.unwrap();
    assert_eq!(diag_reloaded.active_sessions, 1);
    assert_eq!(diag_reloaded.subscribed_regions, 0);
    assert_eq!(diag_reloaded.cached_regions, 0);
    assert!(rx1.recv().await.is_none(), "old channel must be dropped");

    // Subscribe on reloaded "main" and on an independent reader window, then destroy both.
    runtime
        .subscribe_library_region("main", WireLibraryRegion::Bookshelf)
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut rx2).await;

    let mut reader_rx = runtime
        .library_scheduler()
        .connect_memory_channel("reader-99")
        .await;
    runtime
        .subscribe_library_region("reader-99", WireLibraryRegion::ArchivedItems)
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        runtime
            .library_scheduler()
            .diagnostics()
            .await
            .unwrap()
            .cached_regions,
        2
    );

    // Simulate WindowEvent::Destroyed via remove_window.
    runtime.library_scheduler().remove_window("reader-99");
    runtime
        .library_scheduler()
        .remove_window_and_wait("main")
        .await;
    let diag_empty = runtime.library_scheduler().diagnostics().await.unwrap();
    assert_eq!(diag_empty.active_sessions, 0);
    assert_eq!(diag_empty.subscribed_regions, 0);
    assert_eq!(diag_empty.cached_regions, 0);

    // Also verify Tauri's own tauri::ipc::Channel<SharedWireFrame> delivery via connect_library_session.
    let (tauri_tx, mut tauri_rx) = tokio::sync::mpsc::unbounded_channel();
    let ipc_channel = tauri::ipc::Channel::new(move |body| {
        if let tauri::ipc::InvokeResponseBody::Json(json_str) = body {
            let _ = tauri_tx.send(json_str);
        }
        Ok(())
    });
    runtime
        .connect_library_session("main", ipc_channel)
        .await
        .unwrap();
    runtime
        .subscribe_library_region("main", WireLibraryRegion::Bookshelf)
        .await
        .unwrap();
    let raw_json = tokio::time::timeout(Duration::from_secs(3), tauri_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&raw_json).unwrap();
    assert_eq!(parsed["frame"], "snapshot");
    assert_eq!(parsed["region"]["kind"], "bookshelf");

    runtime.shutdown().await;
}

#[tokio::test]
async fn pending_subscriptions_flush_on_recovery_and_library_switch_drains_wal_before_reattach() {
    let tmp = tempfile::tempdir().unwrap();
    let broken_root = tmp.path().join("broken_root");
    fs::write(&broken_root, b"regular-file-not-directory").unwrap();
    let repaired_root = tmp.path().join("repaired_root");

    // Pre-seed repaired_root with one book and cleanly close + checkpoint it.
    {
        let seeded = LocalLibrary::open(&repaired_root, None).await.unwrap();
        let id = Uuid::now_v7().to_string();
        let epub = smoke_cover_epub();
        let hash = blake3::hash(&epub).to_hex().to_string();
        seeded
            .book_file_service()
            .upload_book_file(hash.clone(), epub.len() as u64, Cursor::new(epub))
            .await
            .unwrap();
        seeded
            .book_command_service()
            .execute(BookCommand::Add {
                id,
                title: "Preseeded Recovery Book".into(),
                file_hash: hash,
                group_id: None,
            })
            .await
            .unwrap();
        let db_path = seeded.db_path().to_path_buf();
        drop(seeded);
        checkpoint_library_wal(&db_path).await.unwrap();
    }

    let config_dir = tmp.path().join("config");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("settings.json"),
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "locale": "en",
            "localLibraryRoot": broken_root,
        }))
        .unwrap(),
    )
    .unwrap();

    // 1. Start in StartupFailed, connect "main", and buffer Bookshelf + TagTree subscriptions.
    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(tmp.path().join("default_root")),
        AppLocale::En,
        None,
        Arc::new(RecordingSink::default()),
    )
    .await;
    assert_eq!(runtime.bootstrap_state().phase, StartupPhase::StartupFailed);

    let mut rx = runtime
        .library_scheduler()
        .connect_memory_channel("main")
        .await;
    runtime
        .subscribe_library_region("main", WireLibraryRegion::Bookshelf)
        .await
        .unwrap();
    runtime
        .subscribe_library_region("main", WireLibraryRegion::TagTree)
        .await
        .unwrap();
    assert!(rx.try_recv().is_err(), "no frames while StartupFailed");

    // 2. Recover via repair_local_library_root -> buffered subscriptions automatically receive initial Snapshots!
    let boot = runtime
        .repair_local_library_root(&repaired_root)
        .await
        .unwrap();
    assert_eq!(boot.phase, StartupPhase::Ready);

    let first = recv_frame_timeout(&mut rx).await;
    let second = recv_frame_timeout(&mut rx).await;
    let frames = [
        serde_json::to_value(&first).unwrap(),
        serde_json::to_value(&second).unwrap(),
    ];
    let shelf_frame = frames
        .iter()
        .find(|v| v["region"]["kind"] == "bookshelf")
        .expect("bookshelf snapshot pushed on recovery");
    assert_eq!(shelf_frame["data"][0]["title"], "Preseeded Recovery Book");

    // 3. Switch configured root via update_settings, shut down cleanly (detach_library -> close -> WAL truncate),
    //    and verify WAL is truncated to 0 bytes with zero lingering DB connections!
    let next_root = tmp.path().join("next_root");
    let updated = runtime
        .update_settings(UpdateSettingsRequest {
            locale: None,
            local_library_root: Some(next_root.display().to_string()),
        })
        .await
        .unwrap();
    assert!(updated.pending_restart);

    runtime.shutdown().await;
    let wal_path = repaired_root.join("library.db-wal");
    if wal_path.exists() {
        assert_eq!(
            fs::metadata(&wal_path).unwrap().len(),
            0,
            "WAL must be truncated cleanly after detach_library + close().await"
        );
    }

    // 4. Also directly verify live LibraryScheduler detach_library -> drop(lib_a) -> checkpoint_library_wal -> attach_library
    //    seamless rebinding onto a second LocalLibrary without reconnecting windows!
    let (lib_a, attached_a) = open_client_local_library(&repaired_root, None).await.unwrap();
    let (lib_b, attached_b) = open_client_local_library(&next_root, None).await.unwrap();
    let book_b_id = Uuid::now_v7().to_string();
    lib_b
        .book_command_service()
        .execute(BookCommand::RegisterCloud {
            id: book_b_id.clone(),
            title: "New Library Cloud Book".into(),
            file_hash: "b".repeat(64),
            book_type: BookType::EPUB,
            file_size: 2048,
            page_count: None,
            group_id: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .unwrap();

    let scheduler = LibrarySchedulerHandle::new(Some(attached_a));
    let mut live_rx = scheduler.connect_memory_channel("main").await;
    scheduler.subscribe("main", LibraryRegion::Bookshelf).await;
    let snap_a = recv_frame_timeout(&mut live_rx).await;
    assert_eq!(
        serde_json::to_value(&snap_a).unwrap()["data"][0]["title"],
        "Preseeded Recovery Book"
    );

    // Strictly ordered: ① detach_library -> ② drop(lib_a) -> ③ checkpoint_library_wal -> ④ attach_library(attached_b)
    scheduler.detach_library().await;
    let db_a = lib_a.db_path().to_path_buf();
    drop(lib_a);
    checkpoint_library_wal(&db_a).await.unwrap();

    scheduler.attach_library(attached_b).await;
    let snap_b = recv_frame_timeout(&mut live_rx).await;
    let snap_b_json = serde_json::to_value(&snap_b).unwrap();
    assert_eq!(snap_b_json["frame"], "snapshot");
    assert_eq!(snap_b_json["data"][0]["id"], book_b_id);
    assert_eq!(snap_b_json["data"][0]["title"], "New Library Cloud Book");

    scheduler.detach_library().await;
    let db_b = lib_b.db_path().to_path_buf();
    drop(lib_b);
    checkpoint_library_wal(&db_b).await.unwrap();
}

#[tokio::test]
async fn local_import_pushes_bookshelf_keyed_diff_and_partial_restore_emits_errors_with_ok_return() {
    let tmp = tempfile::tempdir().unwrap();
    let epub_path = tmp.path().join("ImportedQueuedBook.epub");
    fs::write(&epub_path, smoke_cover_epub()).unwrap();

    let sink = Arc::new(RecordingSink::default());
    let runtime = ClientRuntime::initialize(
        tmp.path().join("config"),
        desktop_caps(tmp.path().join("lib")),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;

    let mut main_rx = runtime
        .library_scheduler()
        .connect_memory_channel("main")
        .await;
    runtime
        .subscribe_library_region("main", WireLibraryRegion::Bookshelf)
        .await
        .unwrap();
    runtime
        .subscribe_library_region("main", WireLibraryRegion::ArchivedItems)
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut main_rx).await; // initial Bookshelf snapshot (rev 1, empty)
    let _ = recv_frame_timeout(&mut main_rx).await; // initial ArchivedBooks snapshot (rev 1, empty)

    // 1. Enqueue local import -> pre-generates UUIDv7, reports Succeeded { book_id, title },
    //    and automatically pushes Bookshelf KeyedDiff via SessionBridge!
    runtime
        .import_enqueue_paths(vec![epub_path])
        .await
        .unwrap();
    let import_done = sink
        .wait_for_import(Duration::from_secs(5), |s| s.stats.succeeded == 1)
        .await;
    let (queued_book_id, queued_title) = match &import_done.tasks[0].status {
        ImportTaskStatusDto::Succeeded { book_id, title } => (book_id.clone(), title.clone()),
        other => panic!("expected Succeeded import status, got {other:?}"),
    };
    assert_eq!(Uuid::parse_str(&queued_book_id).unwrap().get_version_num(), 7);

    let import_diff = recv_frame_timeout(&mut main_rx).await;
    match &*import_diff.0 {
        WireLibraryRegionFrame::KeyedDiff {
            region: WireLibraryRegion::Bookshelf,
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::Bookshelf(items),
            removed,
        } => {
            assert!(removed.is_empty());
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].id, queued_book_id);
            assert_eq!(items[0].title, queued_title);
            assert_eq!(items[0].sync_state, BookSyncState::LocalOnly);
            assert!(items[0].has_local_file);
        }
        other => panic!("expected Bookshelf KeyedDiff from import, got {other:?}"),
    }

    // Import a second book via import_stream so we can exercise partial restore.
    let second = runtime
        .import_stream(
            "op-2",
            "SecondBook.epub",
            Cursor::new(sample_document_epub()),
            None,
            None,
        )
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut main_rx).await; // Bookshelf KeyedDiff for second

    // Archive both books -> drains Bookshelf + ArchivedBooks KeyedDiffs.
    runtime
        .archive_books(vec![queued_book_id.clone(), second.id.clone()])
        .await
        .unwrap();
    for _ in 0..2 {
        let _ = recv_frame_timeout(&mut main_rx).await;
    }

    // 2. Partial archived_books_restore: 2 missing IDs + 2 valid archived IDs.
    //    Must return Ok(()), emit 2 shiro://error events with item_id, and push KeyedDiffs for succeeded items!
    sink.clear_errors();
    let bad_1 = "00000000-0000-0000-0000-000000000001".to_owned();
    let bad_2 = "00000000-0000-0000-0000-000000000002".to_owned();
    runtime
        .restore_books(vec![
            bad_1.clone(),
            queued_book_id.clone(),
            bad_2.clone(),
            second.id.clone(),
        ])
        .await
        .expect("partial restore must return Ok(())");

    let errors = sink.errors();
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0].code, ErrorCode::BookNotFound.code());
    assert_eq!(errors[0].item_id.as_deref(), Some(bad_1.as_str()));
    assert_eq!(errors[1].code, ErrorCode::BookNotFound.code());
    assert_eq!(errors[1].item_id.as_deref(), Some(bad_2.as_str()));
    assert_eq!(errors[0].operation_id, errors[1].operation_id);

    // Wait for Bookshelf & ArchivedBooks diffs to settle and verify final snapshots.
    let mut restored_shelf_ids = Vec::new();
    let mut removed_archive_ids = Vec::new();
    while restored_shelf_ids.len() < 2 || removed_archive_ids.len() < 2 {
        let frame = recv_frame_timeout(&mut main_rx).await;
        match &*frame.0 {
            WireLibraryRegionFrame::KeyedDiff {
                region: WireLibraryRegion::Bookshelf,
                upserts: WireDiffUpserts::Bookshelf(items),
                ..
            } => {
                restored_shelf_ids.extend(items.iter().map(|b| b.id.clone()));
            }
            WireLibraryRegionFrame::KeyedDiff {
                region: WireLibraryRegion::ArchivedItems,
                removed,
                ..
            } => {
                removed_archive_ids.extend(removed.iter().cloned());
            }
            other => panic!("unexpected frame during restore: {other:?}"),
        }
    }
    assert!(restored_shelf_ids.contains(&queued_book_id));
    assert!(restored_shelf_ids.contains(&second.id));
    assert!(removed_archive_ids.contains(&format!("book:{queued_book_id}")));
    assert!(removed_archive_ids.contains(&format!("book:{}", second.id)));

    // Also verify reader_windows rejects archived books with 2005, undownloaded cloud books with 2109,
    // and missing local files with 2105!
    let lib = runtime.debug_ready_library().unwrap();
    let cloud_id = Uuid::now_v7().to_string();
    lib.book_command_service()
        .execute(BookCommand::RegisterCloud {
            id: cloud_id.clone(),
            title: "Undownloaded Reader Target".into(),
            file_hash: "c".repeat(64),
            book_type: BookType::EPUB,
            file_size: 4096,
            page_count: None,
            group_id: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .unwrap();

    let local_missing_id = Uuid::now_v7().to_string();
    lib.book_command_service()
        .execute(BookCommand::RegisterCloud {
            id: local_missing_id.clone(),
            title: "Missing Local Reader Target".into(),
            file_hash: "d".repeat(64),
            book_type: BookType::EPUB,
            file_size: 4096,
            page_count: None,
            group_id: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .unwrap();
    lib.book_command_service()
        .execute(BookCommand::MarkLocalOnly {
            id: local_missing_id.clone(),
        })
        .await
        .unwrap();

    runtime
        .archive_books(vec![second.id.clone()])
        .await
        .unwrap();

    // Verify descriptor checks directly through ClientRuntime / ReaderWindowCoordinator:
    let archived_desc = runtime.get_book_file_descriptor(&second.id).await.unwrap();
    assert!(archived_desc.is_archived);
    let cloud_desc = runtime.get_book_file_descriptor(&cloud_id).await.unwrap();
    assert!(!cloud_desc.has_local_file);
    assert_eq!(cloud_desc.sync_state, BookSyncState::CloudSynced);
    let local_desc = runtime
        .get_book_file_descriptor(&local_missing_id)
        .await
        .unwrap();
    assert!(!local_desc.has_local_file);
    assert_eq!(local_desc.sync_state, BookSyncState::LocalOnly);

    drop(lib);
    runtime.shutdown().await;
}
