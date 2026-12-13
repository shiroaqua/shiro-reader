#![cfg(test)]

mod support;

use std::{fs, io::Cursor, sync::Arc};

use shiro_domain::{BookId, BookmarkId, CommandId, ContentHash, GroupId, SpanId, TagId};
use shiro_error_catalog::{AppLocale, ErrorCode};
use shiro_reader_client_lib::{
    config::{AppTheme, ConfigStore},
    dto::{
        ArchivedItemDto, BookmarkLocatorDto, DirtyBookMetadataPatchDto, EpubPointTargetDto,
        EpubRangeTargetDto, HighlightAppearanceDto, HighlightLocatorDto, HighlightStyleDto,
        StartupPhase, TagValueRuleDto, UpdateSettingsRequest,
    },
    runtime::ClientRuntime,
};
use support::{
    RecordingSink, android_caps, desktop_caps, sample_document_epub, smoke_cover_epub,
    smoke_pattern_pdf, snapshot_archived_items, snapshot_book_bookmarks, snapshot_book_detail,
    snapshot_bookshelf, snapshot_group_tree, snapshot_tag_tree,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn parse_book_id(raw: &str) -> BookId {
    BookId::from_uuid(Uuid::parse_str(raw).expect("valid book uuid"))
}

#[tokio::test]
async fn first_launch_settings_theme_persistence_and_restart_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let default_root = tmp.path().join("default_lib");
    let custom_root = tmp.path().join("custom_windows_lib");
    let sink = Arc::new(RecordingSink::default());

    // 1. Pure-local first launch opens default_root immediately, persists initial settings.json,
    //    and never creates multi-user identity DB files.
    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(default_root.clone()),
        AppLocale::Zh,
        None,
        sink.clone(),
    )
    .await;
    let boot = runtime.bootstrap_state();
    assert_eq!(boot.phase, StartupPhase::Ready);
    assert!(!boot.pending_restart);
    assert_eq!(boot.locale, AppLocale::Zh);
    assert_eq!(boot.theme, AppTheme::Default);
    assert_eq!(
        boot.configured_library_root,
        default_root.to_string_lossy().as_ref()
    );
    assert_eq!(
        boot.default_library_root,
        default_root.to_string_lossy().as_ref()
    );
    assert!(boot.startup_error.is_none());
    assert!(default_root.join("workspaces/local/client.db").is_file());
    assert!(!default_root.join("user.db").exists());
    assert!(config_dir.join("settings.json").is_file());
    assert!(!custom_root.exists());

    // 2. Import an EPUB into default_root and apply a non-default theme before switching roots.
    let epub_bytes = smoke_cover_epub();
    let imported = runtime
        .import_stream(
            "op-import-1",
            "My Local Book.epub",
            Cursor::new(epub_bytes.clone()),
            None,
            None,
        )
        .await
        .expect("import epub");
    assert_eq!(imported.title, "My Local Book");
    let initial_books = snapshot_bookshelf(&runtime).await;
    assert_eq!(initial_books.len(), 1);
    assert_eq!(initial_books[0].book_type, "EPUB");
    assert_eq!(initial_books[0].file_size, epub_bytes.len() as u64);
    let initial_page_count: u32 = initial_books[0].page_count;
    let imported_hash = ContentHash::parse_hex(&imported.file_hash).expect("content hash");
    let container_path = runtime
        .cas_store()
        .expect("cas store")
        .container_path(imported_hash);
    assert!(container_path.is_file());
    assert_eq!(
        fs::metadata(&container_path).unwrap().len(),
        42 + epub_bytes.len() as u64
    );
    assert_eq!(
        runtime.set_theme(AppTheme::Yellow).expect("set theme").theme,
        AppTheme::Yellow
    );

    // 3. Changing local_library_root via update_settings persists the new target with
    //    pending_restart == true while keeping the current process isolated on default_root.
    let updated = runtime
        .update_settings(UpdateSettingsRequest {
            locale: Some(AppLocale::En),
            local_library_root: Some(custom_root.display().to_string()),
        })
        .await
        .expect("update settings to custom library root");
    assert_eq!(updated.phase, StartupPhase::Ready);
    assert!(updated.pending_restart);
    assert_eq!(updated.locale, AppLocale::En);
    assert_eq!(updated.theme, AppTheme::Yellow);
    assert_eq!(runtime.locale(), AppLocale::En);
    assert_eq!(
        updated.configured_library_root,
        custom_root.to_string_lossy().as_ref()
    );
    assert!(!custom_root.exists());
    assert_eq!(snapshot_bookshelf(&runtime).await.len(), 1);

    runtime.shutdown().await;
    drop(runtime);

    // 4. Restarting opens custom_root cleanly (empty library) with persisted locale and theme.
    let restarted_custom = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(default_root.clone()),
        AppLocale::Zh,
        None,
        sink.clone(),
    )
    .await;
    let custom_boot = restarted_custom.bootstrap_state();
    assert_eq!(custom_boot.phase, StartupPhase::Ready);
    assert!(!custom_boot.pending_restart);
    assert_eq!(custom_boot.locale, AppLocale::En);
    assert_eq!(custom_boot.theme, AppTheme::Yellow);
    assert_eq!(
        custom_boot.configured_library_root,
        custom_root.to_string_lossy().as_ref()
    );
    assert!(custom_root.join("workspaces/local/client.db").is_file());
    assert!(snapshot_bookshelf(&restarted_custom).await.is_empty());

    // 5. Resetting local_library_root back to default ("") marks pending_restart and, after
    //    restart, restores access to the original book and extracted PNG cover in default_root.
    let switched_back = restarted_custom
        .update_settings(UpdateSettingsRequest {
            locale: None,
            local_library_root: Some(String::new()),
        })
        .await
        .expect("switch back to default library root");
    assert!(switched_back.pending_restart);
    restarted_custom.shutdown().await;
    drop(restarted_custom);

    let restarted_default = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(default_root.clone()),
        AppLocale::Zh,
        None,
        sink,
    )
    .await;
    let default_boot = restarted_default.bootstrap_state();
    assert_eq!(default_boot.phase, StartupPhase::Ready);
    assert!(!default_boot.pending_restart);
    assert_eq!(default_boot.theme, AppTheme::Yellow);
    assert_eq!(
        default_boot.configured_library_root,
        default_root.to_string_lossy().as_ref()
    );
    let books = snapshot_bookshelf(&restarted_default).await;
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].id, imported.id);
    assert_eq!(books[0].page_count, initial_page_count);
    let imported_book_id = parse_book_id(&imported.id);
    let cover = restarted_default
        .load_cover_bytes(imported_book_id)
        .await
        .expect("cover payload");
    assert_eq!(cover.mime, "image/png");
    assert!(cover.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    restarted_default.shutdown().await;
}

#[tokio::test]
async fn broken_library_path_and_corrupted_db_never_create_empty_library_and_can_be_repaired() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let default_root = tmp.path().join("default_lib");
    let corrupt_root = tmp.path().join("broken_lib");
    let repaired_root = tmp.path().join("repaired_lib");
    let sink = Arc::new(RecordingSink::default());

    let corrupt_db = corrupt_root.join("workspaces/local/client.db");
    fs::create_dir_all(corrupt_db.parent().unwrap()).unwrap();
    let sentinel = b"CORRUPTED_BYTES_DO_NOT_OVERWRITE";
    fs::write(&corrupt_db, sentinel).unwrap();
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("settings.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "schemaVersion": 1,
            "locale": "zh",
            "localLibraryRoot": corrupt_root,
        }))
        .unwrap(),
    )
    .unwrap();

    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(default_root.clone()),
        AppLocale::En,
        None,
        sink,
    )
    .await;

    let boot = runtime.bootstrap_state();
    assert_eq!(boot.phase, StartupPhase::StartupFailed);
    let diag = boot.startup_error.as_ref().expect("startup diagnostic");
    assert_eq!(diag.code, ErrorCode::LocalDatabaseCorrupted.code());
    assert!(diag.message.contains("损坏"));
    assert!(
        boot.buffered_errors
            .iter()
            .any(|e| e.error_id == diag.error_id)
    );
    assert_eq!(fs::read(&corrupt_db).unwrap(), sentinel);
    assert!(!default_root.exists());

    let reset_err = runtime.reset_corrupted_settings().await.unwrap_err();
    assert_eq!(reset_err.code, ErrorCode::RuntimeNotReady.code());

    let en_boot = runtime.set_locale(AppLocale::En).expect("switch locale");
    assert!(
        en_boot
            .startup_error
            .as_ref()
            .unwrap()
            .message
            .contains("corrupted")
    );

    let repaired = runtime
        .repair_local_library_root(repaired_root.clone())
        .await
        .expect("repair root");
    assert_eq!(repaired.phase, StartupPhase::Ready);
    assert!(repaired.startup_error.is_none());
    assert_eq!(
        repaired.configured_library_root,
        repaired_root.to_string_lossy().as_ref()
    );
    assert!(repaired_root.join("workspaces/local/client.db").is_file());
    assert!(repaired.buffered_errors.is_empty());
    assert!(snapshot_bookshelf(&runtime).await.is_empty());

    let repair_again_err = runtime
        .repair_local_library_root(tmp.path().join("another_lib"))
        .await
        .unwrap_err();
    assert_eq!(repair_again_err.code, ErrorCode::RuntimeNotReady.code());
}

#[tokio::test]
async fn android_uses_fixed_private_dir_and_rejects_custom_library_root() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let android_private = tmp.path().join("android_private_library");

    let runtime = ClientRuntime::initialize(
        &config_dir,
        android_caps(android_private.clone()),
        AppLocale::En,
        None,
        Arc::new(RecordingSink::default()),
    )
    .await;

    let boot = runtime.bootstrap_state();
    assert_eq!(boot.phase, StartupPhase::Ready);
    assert!(!boot.can_pick_library_dir);
    assert_eq!(
        boot.configured_library_root,
        android_private.to_string_lossy().as_ref()
    );
    assert!(android_private.join("workspaces/local/client.db").is_file());

    let err = runtime
        .update_settings(UpdateSettingsRequest {
            locale: Some(AppLocale::En),
            local_library_root: Some(tmp.path().join("other").display().to_string()),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::FolderPickerNotImplemented.code());
    assert_eq!(
        runtime.bootstrap_state().configured_library_root,
        android_private.to_string_lossy().as_ref()
    );
}

#[tokio::test]
async fn streaming_import_cancellation_restore_pairing_and_tag_value_adapter() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("lib");
    let sink = Arc::new(RecordingSink::default());

    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(lib_root.clone()),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;

    let pdf_bytes = smoke_pattern_pdf();

    // 1. Streaming import with progress callback + dedup on second book with same file hash.
    let mut progress_bytes = 0u64;
    let book1 = runtime
        .import_stream(
            "op-1",
            "Pattern Book.pdf",
            Cursor::new(pdf_bytes.clone()),
            None,
            Some(&mut |bytes| progress_bytes = bytes),
        )
        .await
        .expect("import pdf 1");
    assert_eq!(progress_bytes, pdf_bytes.len() as u64);

    sink.clear();
    let book2 = runtime
        .import_stream(
            "op-2",
            "Pattern Book Copy.pdf",
            Cursor::new(pdf_bytes.clone()),
            None,
            None,
        )
        .await
        .expect("import pdf 2 dedup");
    assert_eq!(book2.file_hash, book1.file_hash);
    assert!(sink.errors().is_empty(), "dedup must not emit error events");
    let pdf_hash = ContentHash::parse_hex(&book1.file_hash).expect("pdf content hash");
    let pdf_container = runtime
        .cas_store()
        .expect("cas store")
        .container_path(pdf_hash);
    assert!(pdf_container.is_file());
    assert_eq!(
        fs::metadata(&pdf_container).unwrap().len(),
        42 + pdf_bytes.len() as u64
    );
    let pdf_shelf = snapshot_bookshelf(&runtime).await;
    assert_eq!(pdf_shelf.len(), 2);
    assert!(pdf_shelf.iter().all(|b| b.page_count > 0));

    // 2. Fake extension -> BookFileUnsupported + paired ErrorSink event + temp cleanup.
    let bad = runtime
        .import_stream(
            "op-bad",
            "fake.pdf",
            Cursor::new(b"not a real pdf file".to_vec()),
            None,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(bad.code, ErrorCode::BookFileUnsupported.code());
    assert_eq!(bad.operation_id, "op-bad");
    assert_eq!(bad.item_id.as_deref(), Some("fake.pdf"));
    let ev = sink.errors().pop().expect("emitted unsupported event");
    assert_eq!(ev.error_id, bad.error_id);
    assert_eq!(ev.operation_id, "op-bad");

    // 3. Cancellation (pre-cancelled and stalled pipe) returns ImportCancelled without error toast.
    sink.clear();
    let cancel_flag = CancellationToken::new();
    cancel_flag.cancel();
    let cancelled = runtime
        .import_stream(
            "op-cancel",
            "cancelled.pdf",
            Cursor::new(pdf_bytes),
            Some(&cancel_flag),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(cancelled.code, ErrorCode::ImportCancelled.code());
    assert!(sink.errors().is_empty());

    let (reader, _stalled_writer) = tokio::io::duplex(64);
    let cancel = CancellationToken::new();
    let mut import = std::pin::pin!(runtime.import_stream(
        "op-stalled",
        "stalled.pdf",
        reader,
        Some(&cancel),
        None,
    ));
    assert!(futures_util::poll!(&mut import).is_pending());
    cancel.cancel();
    let error = tokio::time::timeout(std::time::Duration::from_secs(1), import)
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::ImportCancelled.code());
    assert!(sink.errors().is_empty());
    let staging_dir = lib_root.join("staging");
    if staging_dir.exists() {
        assert_eq!(fs::read_dir(&staging_dir).unwrap().count(), 0);
    }

    // 4. Client tag rule adapter maps preset rules into TagValueRuleDto and surfaces ErrorSink pairing on mismatch.
    let book1_id = parse_book_id(&book1.id);
    let book2_id = parse_book_id(&book2.id);
    let number_tag_id = TagId::from_uuid(Uuid::now_v7());
    let number_tag_id_str = number_tag_id.as_uuid().to_string();
    let number_rule = TagValueRuleDto::RegexConstrained {
        pattern: "^-?\\d+(\\.\\d+)?$".to_owned(),
    };
    runtime
        .define_tag_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            number_tag_id,
            "Volume".into(),
            None,
            "#224466".into(),
            number_rule.clone(),
        )
        .await
        .expect("define preset tag");
    let tag_tree = snapshot_tag_tree(&runtime).await;
    assert_eq!(tag_tree.len(), 1);
    assert_eq!(tag_tree[0].tag.id, number_tag_id_str);
    assert_eq!(tag_tree[0].tag.value_rule, number_rule);

    sink.clear();
    let invalid_bind = runtime
        .bind_book_tag_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            book1_id,
            number_tag_id,
            Some("not-a-number".into()),
        )
        .await
        .unwrap_err();
    assert_eq!(invalid_bind.code, ErrorCode::TagValueRegexMismatch.code());
    assert_eq!(sink.errors().len(), 1);
    assert_eq!(sink.errors()[0].error_id, invalid_bind.error_id);

    // 5. Archive, restore (including error pairing on missing book), and purge with CommandId.
    runtime
        .archive_books_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            vec![book1_id, book2_id],
            true,
        )
        .await
        .unwrap();

    sink.clear();
    let missing_book_id = BookId::from_uuid(Uuid::nil());
    let missing_err = runtime
        .archive_books_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            vec![missing_book_id],
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(missing_err.code, ErrorCode::BookNotFound.code());
    let emitted = sink.errors();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].code, ErrorCode::BookNotFound.code());
    assert_eq!(emitted[0].error_id, missing_err.error_id);
    runtime
        .archive_books_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            vec![book1_id],
            false,
        )
        .await
        .expect("restore archived book");
    assert_eq!(snapshot_bookshelf(&runtime).await.len(), 1);
    assert_eq!(snapshot_archived_items(&runtime).await.len(), 1);

    runtime
        .purge_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![book2_id])
        .await
        .unwrap();
    assert!(snapshot_archived_items(&runtime).await.is_empty());
}

#[tokio::test]
async fn corrupted_config_and_retry_startup_recover_cleanly_without_silent_reset() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("lib");
    let sink = Arc::new(RecordingSink::default());

    fs::create_dir_all(&config_dir).unwrap();
    let corrupt_json = b"{ not valid json !!!";
    fs::write(config_dir.join("settings.json"), corrupt_json).unwrap();

    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(lib_root.clone()),
        AppLocale::En,
        None,
        sink,
    )
    .await;

    let boot = runtime.bootstrap_state();
    assert_eq!(boot.phase, StartupPhase::StartupFailed);
    assert_eq!(
        boot.startup_error.as_ref().unwrap().code,
        ErrorCode::ConfigInvalid.code()
    );
    assert_eq!(fs::read(config_dir.join("settings.json")).unwrap(), corrupt_json);
    assert!(!lib_root.exists());

    let still_bad = runtime.retry_startup().await.unwrap_err();
    assert_eq!(still_bad.code, ErrorCode::ConfigInvalid.code());

    let zh_boot = runtime.set_locale(AppLocale::Zh).expect("switch locale");
    assert_eq!(zh_boot.locale, AppLocale::Zh);
    assert!(
        zh_boot
            .startup_error
            .as_ref()
            .unwrap()
            .message
            .contains("配置")
    );
    assert_eq!(fs::read(config_dir.join("settings.json")).unwrap(), corrupt_json);
    let update_err = runtime
        .update_settings(UpdateSettingsRequest {
            locale: Some(AppLocale::En),
            local_library_root: None,
        })
        .await
        .unwrap_err();
    assert_eq!(update_err.code, ErrorCode::ConfigInvalid.code());
    assert_eq!(fs::read(config_dir.join("settings.json")).unwrap(), corrupt_json);

    fs::write(
        config_dir.join("settings.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "schemaVersion": 1,
            "locale": "zh",
            "localLibraryRoot": lib_root,
        }))
        .unwrap(),
    )
    .unwrap();

    let recovered = runtime.retry_startup().await.expect("retry startup");
    assert_eq!(recovered.phase, StartupPhase::Ready);
    assert_eq!(recovered.locale, AppLocale::Zh);
    assert!(lib_root.join("workspaces/local/client.db").is_file());

    let config_dir_del = tmp.path().join("config_deleted");
    let lib_root_del = tmp.path().join("lib_deleted");
    fs::create_dir_all(&config_dir_del).unwrap();
    fs::write(config_dir_del.join("settings.json"), corrupt_json).unwrap();
    let runtime_del = ClientRuntime::initialize(
        &config_dir_del,
        desktop_caps(lib_root_del.clone()),
        AppLocale::En,
        None,
        Arc::new(RecordingSink::default()),
    )
    .await;
    runtime_del.set_locale(AppLocale::Zh).unwrap();
    runtime_del.set_theme(AppTheme::Green).unwrap();
    fs::remove_file(config_dir_del.join("settings.json")).unwrap();
    let recovered_del = runtime_del
        .retry_startup()
        .await
        .expect("retry after external delete");
    assert_eq!(recovered_del.phase, StartupPhase::Ready);
    assert_eq!(recovered_del.locale, AppLocale::Zh);
    assert_eq!(recovered_del.theme, AppTheme::Green);
    assert!(config_dir_del.join("settings.json").is_file());

    let config_dir_reset = tmp.path().join("config_reset");
    let lib_root_reset = tmp.path().join("lib_reset");
    let sink_reset = Arc::new(RecordingSink::default());
    fs::create_dir_all(&config_dir_reset).unwrap();
    fs::write(config_dir_reset.join("settings.json"), corrupt_json).unwrap();

    let runtime_reset = ClientRuntime::initialize(
        &config_dir_reset,
        desktop_caps(lib_root_reset.clone()),
        AppLocale::En,
        None,
        sink_reset.clone(),
    )
    .await;
    runtime_reset.set_locale(AppLocale::Zh).unwrap();
    runtime_reset.set_theme(AppTheme::Blue).unwrap();
    sink_reset.clear();

    let reset_boot = runtime_reset
        .reset_corrupted_settings()
        .await
        .expect("reset corrupted settings");
    assert_eq!(reset_boot.phase, StartupPhase::Ready);
    assert_eq!(reset_boot.locale, AppLocale::Zh);
    assert_eq!(reset_boot.theme, AppTheme::Blue);
    assert!(reset_boot.startup_error.is_none());
    assert!(reset_boot.buffered_errors.is_empty());
    assert_eq!(sink_reset.runtime_states().len(), 1);
    assert_eq!(sink_reset.runtime_states()[0].phase, StartupPhase::Ready);

    let saved_cfg = ConfigStore::new(&config_dir_reset).load().unwrap().unwrap();
    assert_eq!(saved_cfg.locale, AppLocale::Zh);
    assert_eq!(saved_cfg.theme, AppTheme::Blue);
    assert_eq!(saved_cfg.local_library_root, None);

    let ready_reject = runtime_reset.reset_corrupted_settings().await.unwrap_err();
    assert_eq!(ready_reject.code, ErrorCode::RuntimeNotReady.code());
}

#[tokio::test]
async fn editable_metadata_empty_string_conversion_and_error_sink_pairing() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = Arc::new(RecordingSink::default());
    let runtime = ClientRuntime::initialize(
        tmp.path().join("config"),
        desktop_caps(tmp.path().join("library")),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;

    let epub = runtime
        .import_stream(
            "op-adapter",
            "Adapter.epub",
            Cursor::new(sample_document_epub()),
            None,
            None,
        )
        .await
        .expect("import sample epub");

    let epub_book_id = parse_book_id(&epub.id);
    runtime
        .edit_book_metadata_patch(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_book_id,
            DirtyBookMetadataPatchDto {
                subtitle: Some(Some("Local Edition".into())),
                authors: Some(vec!["Alice".into()]),
                publisher: Some(Some("Local Press".into())),
                published_date: Some(Some("2025".into())),
                language: Some(Some("en-us".into())),
                description: Some(Some("Local summary.".into())),
                identifier: Some(Some("978-0-306-40615-7".into())),
            },
        )
        .await
        .expect("populate editable metadata");

    sink.clear();
    let meta_err = runtime
        .edit_book_metadata_patch(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_book_id,
            DirtyBookMetadataPatchDto {
                published_date: Some(Some("2025-13-01".into())),
                ..DirtyBookMetadataPatchDto::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(meta_err.code, ErrorCode::BookInvalidPublishedDate.code());
    assert_eq!(sink.errors().len(), 1);
    assert_eq!(sink.errors()[0].error_id, meta_err.error_id);
    assert_eq!(sink.errors()[0].operation_id, meta_err.operation_id);

    runtime
        .edit_book_metadata_patch(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_book_id,
            DirtyBookMetadataPatchDto {
                subtitle: Some(None),
                authors: Some(Vec::new()),
                publisher: Some(None),
                published_date: Some(None),
                language: Some(None),
                description: Some(None),
                identifier: Some(None),
            },
        )
        .await
        .expect("clear editable metadata via dirty null patch");

    let cleared = snapshot_book_detail(&runtime, epub.id.clone())
        .await
        .expect("book detail")
        .metadata;
    assert_eq!(cleared.subtitle, None);
    assert!(cleared.authors.is_empty());
    assert_eq!(cleared.publisher, None);
    assert_eq!(cleared.published_date, None);
    assert_eq!(cleared.language, None);
    assert_eq!(cleared.description, None);
    assert_eq!(cleared.identifier, None);

    // Bookmark & highlight runtime adapter smoke + ErrorSink pairing on invalid locator.
    let bm_id = BookmarkId::from_uuid(Uuid::now_v7());
    let bm_id_str = bm_id.as_uuid().to_string();
    runtime
        .add_bookmark_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            bm_id,
            epub_book_id,
            BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "./EPUB/chapter1.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.25 },
            },
            Some(0.1),
            Some("Note".into()),
        )
        .await
        .unwrap();
    runtime
        .update_bookmark_label_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            epub_book_id,
            bm_id,
            None,
        )
        .await
        .unwrap();
    let bms = snapshot_book_bookmarks(&runtime, epub.id.clone()).await;
    assert_eq!(bms.len(), 1);
    assert_eq!(bms[0].id, bm_id_str);
    assert_eq!(bms[0].label, None);
    runtime
        .remove_bookmark_with_cmd(CommandId::from_uuid(Uuid::now_v7()), epub_book_id, bm_id)
        .await
        .unwrap();
    assert!(snapshot_book_bookmarks(&runtime, epub.id.clone()).await.is_empty());

    sink.clear();
    let valid_hl_locator = HighlightLocatorDto::Epub {
        spine_index: Some(0),
        href: "EPUB/chapter1.xhtml".into(),
        target: EpubRangeTargetDto {
            cfi: "epubcfi(/6/2!/4/2,/1:0,/1:4)".into(),
        },
    };
    runtime
        .add_highlight_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            SpanId::from_uuid(Uuid::now_v7()),
            epub_book_id,
            valid_hl_locator.clone(),
            Some(0.2),
            "Quote".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#ffeb3b".into()),
            },
        )
        .await
        .unwrap();
    let dup_hl_err = runtime
        .add_highlight_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            SpanId::from_uuid(Uuid::now_v7()),
            epub_book_id,
            valid_hl_locator,
            Some(0.2),
            "Quote".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3BFF".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(dup_hl_err.code, ErrorCode::HighlightAlreadyExists.code());
    assert_eq!(sink.errors().len(), 1);
    assert_eq!(sink.errors()[0].error_id, dup_hl_err.error_id);

    sink.clear();
    let cfi_err = runtime
        .add_highlight_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            SpanId::from_uuid(Uuid::now_v7()),
            epub_book_id,
            HighlightLocatorDto::Epub {
                spine_index: Some(0),
                href: "EPUB/chapter1.xhtml".into(),
                target: EpubRangeTargetDto {
                    cfi: "not-a-cfi".into(),
                },
            },
            None,
            "Quote".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#ffeb3b".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(cfi_err.code, ErrorCode::BookInvalidEpubCfi.code());
    assert_eq!(sink.errors().len(), 1);
    assert_eq!(sink.errors()[0].error_id, cfi_err.error_id);
}

#[tokio::test]
async fn set_locale_theme_and_update_settings_emit_runtime_state() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let custom_root = tmp.path().join("lib");
    let sink = Arc::new(RecordingSink::default());

    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(tmp.path().join("default_lib")),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;
    sink.clear();

    let zh_state = runtime.set_locale(AppLocale::Zh).expect("set_locale");
    assert_eq!(zh_state.locale, AppLocale::Zh);
    assert_eq!(zh_state.theme, AppTheme::Default);

    let blue_state = runtime.set_theme(AppTheme::Blue).expect("set_theme");
    assert_eq!(blue_state.locale, AppLocale::Zh);
    assert_eq!(blue_state.theme, AppTheme::Blue);

    let updated = runtime
        .update_settings(UpdateSettingsRequest {
            locale: Some(AppLocale::En),
            local_library_root: Some(custom_root.display().to_string()),
        })
        .await
        .expect("update_settings");
    assert_eq!(updated.locale, AppLocale::En);
    assert_eq!(updated.theme, AppTheme::Blue);
    assert!(updated.pending_restart);

    let summary: Vec<(AppLocale, AppTheme)> = sink
        .runtime_states()
        .iter()
        .map(|s| (s.locale, s.theme))
        .collect();
    assert_eq!(
        summary,
        vec![
            (AppLocale::Zh, AppTheme::Default),
            (AppLocale::Zh, AppTheme::Blue),
            (AppLocale::En, AppTheme::Blue),
        ]
    );
}

#[tokio::test]
async fn client_runtime_group_commands_and_best_effort_restore_work_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = Arc::new(RecordingSink::default());
    let runtime = ClientRuntime::initialize(
        tmp.path().join("cfg"),
        desktop_caps(tmp.path().join("lib")),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;

    let b1 = runtime
        .import_stream(
            "op-g1",
            "GroupBook1.epub",
            Cursor::new(sample_document_epub()),
            None,
            None,
        )
        .await
        .unwrap();
    let b2 = runtime
        .import_stream(
            "op-g2",
            "GroupBook2.epub",
            Cursor::new(smoke_cover_epub()),
            None,
            None,
        )
        .await
        .unwrap();

    let b1_id = parse_book_id(&b1.id);
    let b2_id = parse_book_id(&b2.id);
    let g_root = GroupId::from_uuid(Uuid::now_v7());
    let g_root_str = g_root.as_uuid().to_string();
    let g_child = GroupId::from_uuid(Uuid::now_v7());
    let g_child_str = g_child.as_uuid().to_string();
    runtime
        .create_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_root, "Shelf".into(), None)
        .await
        .unwrap();
    runtime
        .create_group_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            g_child,
            "Sub".into(),
            Some(g_root),
        )
        .await
        .unwrap();
    runtime
        .rename_group_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            g_child,
            "Sub Renamed".into(),
        )
        .await
        .unwrap();

    runtime
        .move_books_to_group_with_cmd(
            CommandId::from_uuid(Uuid::now_v7()),
            vec![b1_id, b2_id],
            Some(g_child),
        )
        .await
        .unwrap();
    let shelf = snapshot_bookshelf(&runtime).await;
    assert!(
        shelf
            .iter()
            .all(|b| b.group_id.as_deref() == Some(g_child_str.as_str()))
    );

    // Dissolve g_child -> promotes b1 & b2 into g_root.
    runtime
        .dissolve_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_child)
        .await
        .unwrap();
    let tree = snapshot_group_tree(&runtime).await;
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].group.id, g_root_str);
    assert!(tree[0].children.is_empty());

    // Archive g_root -> archives both books and g_root, and automatically evicts open EPUB sessions.
    let open_session = runtime.open_epub(b1.id.clone()).await.unwrap().session_id;
    assert!(runtime.read_epub_entry(open_session, "mimetype").await.is_ok());

    runtime
        .archive_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_root, true)
        .await
        .unwrap();
    assert_eq!(
        runtime
            .read_epub_entry(open_session, "mimetype")
            .await
            .unwrap_err()
            .code,
        ErrorCode::ReaderSessionNotFound.code()
    );
    assert!(snapshot_bookshelf(&runtime).await.is_empty());
    let recycled = snapshot_archived_items(&runtime).await;
    assert!(matches!(
        recycled.as_slice(),
        [ArchivedItemDto::Group(g)] if g.id == g_root_str && g.book_count == 2
    ));

    // Restoring a missing group emits shiro://error, while restoring valid g_root succeeds.
    sink.clear();
    let missing_id = GroupId::from_uuid(Uuid::now_v7());
    let missing_err = runtime
        .archive_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), missing_id, false)
        .await
        .unwrap_err();
    assert_eq!(missing_err.code, ErrorCode::GroupNotFound.code());
    let errs = sink.errors();
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].code, ErrorCode::GroupNotFound.code());
    assert_eq!(errs[0].error_id, missing_err.error_id);
    runtime
        .archive_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_root, false)
        .await
        .unwrap();
    assert_eq!(snapshot_bookshelf(&runtime).await.len(), 2);
    assert!(snapshot_archived_items(&runtime).await.is_empty());

    // Move g_root under a second root, archive second root, purge it!
    let g_outer = GroupId::from_uuid(Uuid::now_v7());
    runtime
        .create_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_outer, "Outer".into(), None)
        .await
        .unwrap();
    runtime
        .move_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_root, Some(g_outer))
        .await
        .unwrap();
    runtime
        .archive_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_outer, true)
        .await
        .unwrap();
    runtime
        .purge_archived_groups_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![g_outer])
        .await
        .unwrap();
    assert!(snapshot_archived_items(&runtime).await.is_empty());
}
