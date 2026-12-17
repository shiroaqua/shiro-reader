#![cfg(test)]

mod support;

use std::{fs, io::Cursor, num::NonZeroUsize, path::Path, sync::Arc, time::Duration};

use client_engine::{
    BookEvictionHandler, BookEvictionReceiver, ClientRuntimeConfig, LocalCasStore, RegionKind,
    SqliteDriverConfig, WorkspaceHandle,
    dag::{LocalWriteClockInput, submit_local_command},
};
use domain::{
    BookId, BookTitle, BookType, BookmarkId, CommandId, DeviceId, FileSize, PageCount, SpanId,
    TagId, Timestamp,
};
use error_catalog::{AppLocale, ErrorCode};
use protocol::{LibraryCommand, NonZeroDuration};
use shiro_reader_client_lib::{
    dto::{
        BookmarkLocatorDto, DirtyBookMetadataPatchDto, EpubPointTargetDto, EpubRangeTargetDto,
        HighlightAppearanceDto, HighlightLocatorDto, HighlightStyleDto, ImportTaskStatusDto,
        StartupPhase, TagValueRuleDto, UndefineTagStrategyDto, UpdateSettingsRequest,
    },
    library_scheduler::{
        AttachedEnginePool, LibraryRegion, LibrarySchedulerHandle, WireDiffUpserts,
        WireLibraryRegion, WireLibraryRegionFrame, WireSnapshotData,
    },
    runtime::ClientRuntime,
};
use support::{
    RecordingSink, desktop_caps, recv_frame_timeout, sample_document_epub, smoke_cover_epub,
};
use tokio::sync::mpsc;
use uuid::Uuid;

fn parse_book_id(raw: &str) -> BookId {
    BookId::from_uuid(Uuid::parse_str(raw).expect("valid book uuid"))
}

fn test_driver_config() -> SqliteDriverConfig {
    SqliteDriverConfig {
        busy_timeout: NonZeroDuration::try_new(Duration::from_secs(5))
            .expect("non-zero busy timeout"),
        read_pool_max_connections: NonZeroUsize::new(4).expect("non-zero read pool size"),
    }
}

async fn seed_book_in_workspace(
    workspace: &mut WorkspaceHandle,
    cas: &LocalCasStore,
    title: &str,
    bytes: Vec<u8>,
) -> BookId {
    let cfg = ClientRuntimeConfig::default();
    let size = FileSize::try_new(bytes.len() as u64).expect("non-empty book bytes");
    let mut cursor = Cursor::new(bytes);
    let token = cas
        .import_payload_fsync(BookType::Epub, size, &mut cursor)
        .expect("import payload into local CAS");
    let book_id = BookId::from_uuid(Uuid::now_v7());
    let clock = LocalWriteClockInput {
        local_device_id: DeviceId::from_uuid(Uuid::now_v7()),
        local_now_ms: Timestamp::from_millis(1_700_000_000_000),
    };
    let mut tx = workspace
        .write_db_mut()
        .begin_local_write_tx()
        .await
        .expect("begin local write tx");
    let _ = submit_local_command(
        &mut tx,
        cas.registry(),
        &cfg,
        clock,
        CommandId::from_uuid(Uuid::now_v7()),
        LibraryCommand::AddBook {
            book_id,
            file_hash: token.content_hash(),
            book_type: token.book_type(),
            file_size: token.payload_size(),
            page_count: PageCount::new(1),
            title: BookTitle::parse(title.to_owned()).expect("valid book title"),
            group_id: None,
        },
    )
    .await
    .expect("submit AddBook");
    tx.commit().await.expect("commit local write tx");
    book_id
}

async fn open_local_workspace_pool(
    root: &Path,
) -> (
    WorkspaceHandle,
    LocalCasStore,
    mpsc::Sender<Vec<RegionKind>>,
    BookEvictionReceiver,
    AttachedEnginePool,
) {
    let workspace = WorkspaceHandle::open_local(&root.join("workspaces"), &test_driver_config())
        .await
        .expect("open local workspace");
    let cas = LocalCasStore::open_or_create(root).expect("open local cas");
    let cfg = ClientRuntimeConfig::default();
    let (dirty_tx, dirty_regions_rx) = mpsc::channel(64);
    let (eviction, eviction_rx) = BookEvictionHandler::bounded_channel(
        NonZeroUsize::new(64).expect("non-zero eviction capacity"),
    );
    let pool = AttachedEnginePool {
        read_pool: workspace.read_pool().clone(),
        cfg,
        dirty_regions_rx,
        eviction,
    };
    (workspace, cas, dirty_tx, eviction_rx, pool)
}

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
    .await
    .unwrap();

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

    let epub_id = parse_book_id(&epub.id);
    runtime
        .rename_book_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_id,
            "Renamed Reactive Title".to_owned(),
        )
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
    let tag_id = TagId::from_uuid(Uuid::now_v7());
    let tag_id_str = tag_id.as_uuid().to_string();
    runtime
        .define_tag_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            tag_id,
            "Series".to_owned(),
            None,
            "#336699".to_owned(),
            TagValueRuleDto::RegexConstrained {
                pattern: "^\\d{4}-\\d{2}-\\d{2}$".to_owned(),
            },
        )
        .await
        .unwrap();
    let tag_snap = recv_frame_timeout(&mut main_rx).await;
    let tag_json = serde_json::to_value(&tag_snap).unwrap();
    assert_eq!(tag_json["region"]["kind"], "tag_tree");
    assert_eq!(tag_json["data"][0]["id"], tag_id_str);
    assert_eq!(
        tag_json["data"][0]["value_rule"]["kind"],
        "regex_constrained"
    );
    assert!(tag_json["data"][0].get("allows_value").is_none());

    runtime
        .bind_book_tag_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_id,
            tag_id,
            Some("2026-05-01".into()),
        )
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
        tag_id_str
    );

    runtime
        .undefine_tag_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            tag_id,
            UndefineTagStrategyDto::Cascade,
        )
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
        .edit_book_metadata_patch(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_id,
            DirtyBookMetadataPatchDto {
                subtitle: Some(Some("Sub".into())),
                authors: Some(vec!["Author A".into()]),
                ..DirtyBookMetadataPatchDto::default()
            },
        )
        .await
        .unwrap();
    let detail_meta = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&detail_meta).unwrap()["data"]["metadata"]["subtitle"],
        "Sub"
    );

    let bm_id = BookmarkId::from_uuid(Uuid::now_v7());
    let bm_id_str = bm_id.as_uuid().to_string();
    runtime
        .add_bookmark_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            bm_id,
            epub_id,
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
        bm_id_str
    );

    runtime
        .update_bookmark_label_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_id,
            bm_id,
            Some("Updated".into()),
        )
        .await
        .unwrap();
    let bm_changed = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&bm_changed).unwrap()["upserts"][0]["label"],
        "Updated"
    );

    runtime
        .remove_bookmark_with_cmd(CommandId::from_uuid(Uuid::now_v7()), epub_id, bm_id)
        .await
        .unwrap();
    let bm_removed = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&bm_removed).unwrap()["removed"],
        serde_json::json!([bm_id_str])
    );

    let hl_id = SpanId::from_uuid(Uuid::now_v7());
    let hl_id_str = hl_id.as_uuid().to_string();
    runtime
        .add_highlight_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            hl_id,
            epub_id,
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
        hl_id_str
    );

    runtime
        .restyle_highlight_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_id,
            hl_id,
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
        .remove_highlight_with_cmd(CommandId::from_uuid(Uuid::now_v7()), epub_id, hl_id)
        .await
        .unwrap();
    let hl_removed = recv_frame_timeout(&mut reader_rx).await;
    assert_eq!(
        serde_json::to_value(&hl_removed).unwrap()["removed"],
        serde_json::json!([hl_id_str])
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
    .await
    .unwrap();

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
    let (tauri_tx, mut tauri_rx) = mpsc::channel(64);
    let ipc_channel = tauri::ipc::Channel::new(move |body| {
        if let tauri::ipc::InvokeResponseBody::Json(json_str) = body {
            let _ = tauri_tx.try_send(json_str);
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

    // Pre-seed repaired_root with one book and cleanly drain + checkpoint it via WorkspaceHandle.
    {
        let mut workspace = WorkspaceHandle::open_local(
            &repaired_root.join("workspaces"),
            &test_driver_config(),
        )
        .await
        .unwrap();
        let cas = LocalCasStore::open_or_create(&repaired_root).unwrap();
        let _ = seed_book_in_workspace(
            &mut workspace,
            &cas,
            "Preseeded Recovery Book",
            smoke_cover_epub(),
        )
        .await;
        let _ = workspace.close_and_checkpoint().await.unwrap();
    }

    let config_dir = tmp.path().join("config");
    fs::create_dir_all(&config_dir).unwrap();
    let mut doc = toml_edit::DocumentMut::new();
    doc.insert("schema_version", toml_edit::value(1));
    let mut app_tbl = toml_edit::Table::new();
    app_tbl.insert("locale", toml_edit::value("en"));
    doc.insert("app", toml_edit::Item::Table(app_tbl));
    let mut lib_tbl = toml_edit::Table::new();
    lib_tbl.insert(
        "local_root",
        toml_edit::value(broken_root.to_string_lossy().into_owned()),
    );
    doc.insert("library", toml_edit::Item::Table(lib_tbl));
    fs::write(config_dir.join("settings.toml"), doc.to_string()).unwrap();

    // 1. Start in StartupFailed, connect "main", and buffer Bookshelf + TagTree subscriptions.
    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(tmp.path().join("default_root")),
        AppLocale::En,
        None,
        Arc::new(RecordingSink::default()),
    )
    .await
    .unwrap();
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
    let wal_path = repaired_root.join("workspaces/local/client.db-wal");
    if wal_path.exists() {
        assert_eq!(
            fs::metadata(&wal_path).unwrap().len(),
            0,
            "WAL must be truncated cleanly after detach_engine_pool + close_and_checkpoint"
        );
    }

    // 4. Directly verify live LibraryScheduler detach_engine_pool -> close_and_checkpoint
    //    -> attach_engine_pool seamless rebinding onto a second workspace without reconnecting windows.
    let (ws_a, _cas_a, _dirty_tx_a, _evict_rx_a, attached_a) =
        open_local_workspace_pool(&repaired_root).await;
    let (mut ws_b, cas_b, _dirty_tx_b, _evict_rx_b, attached_b) =
        open_local_workspace_pool(&next_root).await;
    let book_b_id = seed_book_in_workspace(
        &mut ws_b,
        &cas_b,
        "New Library Book",
        sample_document_epub(),
    )
    .await;
    let book_b_id_str = book_b_id.as_uuid().to_string();

    let scheduler = LibrarySchedulerHandle::new(None);
    scheduler.attach_engine_pool(attached_a).await;
    let mut live_rx = scheduler.connect_memory_channel("main").await;
    scheduler.subscribe("main", LibraryRegion::Bookshelf).await;
    let snap_a = recv_frame_timeout(&mut live_rx).await;
    assert_eq!(
        serde_json::to_value(&snap_a).unwrap()["data"][0]["title"],
        "Preseeded Recovery Book"
    );

    // Strictly ordered: ① detach_engine_pool -> ② close_and_checkpoint -> ③ attach_engine_pool(attached_b)
    scheduler.detach_engine_pool().await;
    let _ = ws_a.close_and_checkpoint().await.unwrap();

    scheduler.attach_engine_pool(attached_b).await;
    let snap_b = recv_frame_timeout(&mut live_rx).await;
    let snap_b_json = serde_json::to_value(&snap_b).unwrap();
    assert_eq!(snap_b_json["frame"], "snapshot");
    assert_eq!(snap_b_json["data"][0]["id"], book_b_id_str);
    assert_eq!(snap_b_json["data"][0]["title"], "New Library Book");

    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _ = ws_b.close_and_checkpoint().await.unwrap();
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
    .await
    .unwrap();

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
    let queued_id = parse_book_id(&queued_book_id);
    let second_id = parse_book_id(&second.id);
    runtime
        .archive_books_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            vec![queued_id, second_id],
            true,
        )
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
        .archive_books_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            vec![
                parse_book_id(&bad_1),
                queued_id,
                parse_book_id(&bad_2),
                second_id,
            ],
            false,
        )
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

    // Verify archived descriptor check directly through ClientRuntime:
    runtime
        .archive_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![second_id], true)
        .await
        .unwrap();
    let archived_desc = runtime
        .resolve_reader_book_open_info(BookId::from_uuid(Uuid::parse_str(&second.id).unwrap()))
        .await
        .unwrap();
    assert!(archived_desc.is_archived);

    runtime.shutdown().await;
}
