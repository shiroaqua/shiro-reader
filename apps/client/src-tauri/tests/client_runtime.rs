use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use futures_util::TryStreamExt;
use shiro_error_catalog::{AppLocale, ErrorCode, ErrorEventPayload};
use shiro_reader_client_lib::{
    config::{AppTheme, ConfigStore, PlatformCapabilities},
    dto::{BootstrapStateDto, DeleteTagStrategyDto, StartupPhase, UpdateSettingsRequest},
    error_sink::ErrorSink,
    runtime::{ClientRuntime, EditableBookMetadata},
    tag_value::TagValueType,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct RecordingSink {
    events: Mutex<Vec<ErrorEventPayload>>,
    runtime_states: Mutex<Vec<BootstrapStateDto>>,
}

impl RecordingSink {
    fn events(&self) -> Vec<ErrorEventPayload> {
        self.events.lock().unwrap().clone()
    }

    fn runtime_states(&self) -> Vec<BootstrapStateDto> {
        self.runtime_states.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.events.lock().unwrap().clear();
        self.runtime_states.lock().unwrap().clear();
    }
}

impl ErrorSink for RecordingSink {
    fn emit_error(&self, event: &ErrorEventPayload) {
        self.events.lock().unwrap().push(event.clone());
    }

    fn emit_runtime_state(&self, state: &BootstrapStateDto) {
        self.runtime_states.lock().unwrap().push(state.clone());
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("workspace root")
        .to_path_buf()
}

fn desktop_caps(default_root: PathBuf) -> PlatformCapabilities {
    PlatformCapabilities {
        can_pick_library_dir: true,
        can_configure_log_level: true,
        can_import_books: true,
        retain_completed_imports: false,
        default_library_root: default_root,
        cover_url_base: "http://shiro-cover.localhost/book/".to_owned(),
        font_url_base: "shiro-font://localhost/font/".to_owned(),
        can_enumerate_system_fonts: true,
    }
}

fn android_caps(private_root: PathBuf) -> PlatformCapabilities {
    PlatformCapabilities {
        can_pick_library_dir: false,
        can_configure_log_level: false,
        can_import_books: true,
        retain_completed_imports: true,
        default_library_root: private_root,
        cover_url_base: "http://shiro-cover.localhost/book/".to_owned(),
        font_url_base: "http://shiro-font.localhost/font/".to_owned(),
        can_enumerate_system_fonts: false,
    }
}

#[tokio::test]
async fn first_launch_setup_mode_lock_settings_persistence_and_restart_isolation() {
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
    assert!(default_root.join("library.db").is_file());
    assert!(!default_root.join("user.db").exists());
    assert!(config_dir.join("settings.json").is_file());
    assert!(!custom_root.exists());

    // 2. Import a book into default_root.
    let epub_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_cover.epub"))
        .expect("smoke_cover.epub");
    let imported = runtime
        .import_stream(
            "op-import-1",
            "My Local Book.epub",
            Cursor::new(epub_bytes),
            None,
            None,
        )
        .await
        .expect("import epub");
    assert_eq!(imported.title, "My Local Book");
    assert_eq!(imported.book_type, "EPUB");
    assert_eq!(runtime.list_books().await.unwrap().len(), 1);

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
    assert_eq!(runtime.locale(), AppLocale::En);
    assert_eq!(
        updated.configured_library_root,
        custom_root.to_string_lossy().as_ref()
    );
    assert!(!custom_root.exists());
    assert_eq!(runtime.list_books().await.unwrap().len(), 1);

    // 4. Shutdown checkpoints SQLite WAL cleanly before dropping the library handle.
    runtime.shutdown().await;
    drop(runtime);
    let default_wal = default_root.join("library.db-wal");
    if default_wal.exists() {
        assert_eq!(
            fs::metadata(&default_wal).unwrap().len(),
            0,
            "SQLite WAL on default_root must be checkpointed on shutdown"
        );
    }

    // 5. Restarting opens custom_root cleanly (empty library) with persisted locale.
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
    assert_eq!(
        custom_boot.configured_library_root,
        custom_root.to_string_lossy().as_ref()
    );
    assert!(custom_root.join("library.db").is_file());
    assert!(restarted_custom.list_books().await.unwrap().is_empty());

    // 6. Resetting local_library_root back to default ("") marks pending_restart and, after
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
    assert_eq!(
        default_boot.configured_library_root,
        default_root.to_string_lossy().as_ref()
    );
    let books = restarted_default.list_books().await.unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].id, imported.id);
    let (mut stream, mime) = restarted_default
        .get_cover_stream(imported.id)
        .await
        .expect("cover stream");
    assert_eq!(mime, "image/png");
    let mut cover = Vec::new();
    while let Some(chunk) = stream.try_next().await.unwrap() {
        cover.extend_from_slice(&chunk);
    }
    assert!(cover.starts_with(b"\x89PNG\r\n\x1a\n"));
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

    // Pre-write a valid config pointing to a directory with a corrupted library.db.
    fs::create_dir_all(&corrupt_root).unwrap();
    let sentinel = b"CORRUPTED_BYTES_DO_NOT_OVERWRITE";
    fs::write(corrupt_root.join("library.db"), sentinel).unwrap();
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
        sink.clone(),
    )
    .await;

    let boot = runtime.bootstrap_state();
    assert_eq!(boot.phase, StartupPhase::StartupFailed);
    let diag = boot.startup_error.as_ref().expect("startup diagnostic");
    assert_eq!(diag.code, ErrorCode::LocalDatabaseCorrupted.code());
    assert!(diag.message.contains("损坏"));
    // Early startup error is preserved in bounded buffer for frontend replay.
    assert!(
        boot.buffered_errors
            .iter()
            .any(|e| e.error_id == diag.error_id)
    );
    // Must NOT silently overwrite corrupted DB or fall back to default_root!
    assert_eq!(fs::read(corrupt_root.join("library.db")).unwrap(), sentinel);
    assert!(!default_root.exists());

    // reset_corrupted_settings must refuse to overwrite valid settings when config_corrupted is false.
    let reset_err = runtime.reset_corrupted_settings().await.unwrap_err();
    assert_eq!(reset_err.code, ErrorCode::RuntimeNotReady.code());

    // Switching language immediately re-localizes startup diagnostic.
    let en_boot = runtime.set_locale(AppLocale::En).expect("switch locale");
    assert!(
        en_boot
            .startup_error
            .as_ref()
            .unwrap()
            .message
            .contains("corrupted")
    );

    // Repairing to a valid folder opens the library cleanly and clears StartupFailed.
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
    assert!(repaired_root.join("library.db").is_file());
    assert!(repaired.buffered_errors.is_empty());
    assert!(runtime.list_books().await.unwrap().is_empty());

    // Once Ready, repair_local_library_root is rejected with RuntimeNotReady.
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
    let sink = Arc::new(RecordingSink::default());

    let runtime = ClientRuntime::initialize(
        &config_dir,
        android_caps(android_private.clone()),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;

    let boot = runtime.bootstrap_state();
    assert_eq!(boot.phase, StartupPhase::Ready);
    assert!(!boot.can_pick_library_dir);
    assert_eq!(
        boot.configured_library_root,
        android_private.to_string_lossy().as_ref()
    );
    assert!(android_private.join("library.db").is_file());

    // Attempting to supply a custom local root on Android must return FolderPickerNotImplemented.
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
async fn bookshelf_trash_tags_streaming_import_cancellation_and_error_id_pairing() {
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

    let pdf_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_pattern.pdf"))
        .expect("smoke_pattern.pdf");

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

    // Same file bytes under a different title deduplicates cleanly with ZERO error events!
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
    assert!(sink.events().is_empty(), "dedup must not emit error events");

    // 2. Fake extension (.pdf with plain text bytes) -> BookFileUnsupported + temp cleanup.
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
    let ev = sink.events().pop().expect("emitted unsupported event");
    assert_eq!(ev.error_id, bad.error_id);
    assert_eq!(ev.operation_id, "op-bad");

    // 3. Cancellation returns ImportCancelled WITHOUT emitting an error toast event.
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
    assert!(
        sink.events().is_empty(),
        "cancellation must not emit error event"
    );

    // This source stays open without producing bytes, like a stalled provider pipe.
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
    assert!(sink.events().is_empty());

    // Temp dir must have no leftover temp files.
    let temp_entries = fs::read_dir(lib_root.join("books/.temp")).unwrap().count();
    assert_eq!(temp_entries, 0, "temp files must be cleaned up");

    // 4. Tags CRUD & book binding.
    let root_tag = runtime
        .define_tag("Science".into(), None, "#336699".into(), TagValueType::None)
        .await
        .expect("define root tag");
    assert_eq!(root_tag.value_type, TagValueType::None);
    assert_eq!(root_tag.value_regex, None);

    let child_tag = runtime
        .define_tag(
            "Physics".into(),
            Some(root_tag.id.clone()),
            "#224466".into(),
            TagValueType::Number,
        )
        .await
        .expect("define child tag");
    assert_eq!(child_tag.value_type, TagValueType::Number);
    assert_eq!(
        child_tag.value_regex.as_deref(),
        TagValueType::Number.default_regex()
    );

    let invalid_bind = runtime
        .bind_book_tag(
            book1.id.clone(),
            child_tag.id.clone(),
            Some("not-a-number".into()),
        )
        .await
        .unwrap_err();
    assert_eq!(invalid_bind.code, ErrorCode::TagValueRegexMismatch.code());

    runtime
        .bind_book_tag(book1.id.clone(), child_tag.id.clone(), Some("101".into()))
        .await
        .expect("bind tag");
    assert_eq!(
        runtime.get_book_tags(book1.id.clone()).await.unwrap().len(),
        1
    );
    runtime
        .rename_tag(child_tag.id.clone(), "Astrophysics".into())
        .await
        .unwrap();
    runtime
        .change_tag_color(child_tag.id.clone(), "#112233".into())
        .await
        .unwrap();
    runtime
        .undefine_tag(root_tag.id.clone(), DeleteTagStrategyDto::Promote)
        .await
        .unwrap();
    let tree = runtime.get_tag_tree().await.unwrap();
    assert!(
        tree.iter()
            .any(|n| n.tag.id == child_tag.id && n.tag.name == "Astrophysics")
    );

    // 5. Trash & item-by-item restore with paired error ID for failed item.
    runtime
        .rename_book(book1.id.clone(), "Renamed Pattern".into())
        .await
        .unwrap();
    runtime
        .delete_books(vec![book1.id.clone(), book2.id.clone()])
        .await
        .unwrap();
    assert_eq!(runtime.list_trash().await.unwrap().len(), 2);

    sink.clear();
    let missing_id = "00000000-0000-0000-0000-000000000000".to_owned();
    let restore = runtime
        .restore_books(vec![book1.id.clone(), missing_id.clone()])
        .await
        .expect("item-by-item restore");
    assert_eq!(restore.restored_ids, vec![book1.id.clone()]);
    assert_eq!(restore.failed.len(), 1);
    let item_err = restore.failed[0].error.as_ref().unwrap();
    assert_eq!(item_err.code, ErrorCode::BookNotFound.code());
    assert_eq!(item_err.operation_id, restore.operation_id);
    assert_eq!(item_err.item_id.as_deref(), Some(missing_id.as_str()));
    let emitted = sink.events();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].error_id, item_err.error_id);
    assert_eq!(emitted[0].item_id.as_deref(), Some(missing_id.as_str()));

    // Permanently delete book2; original file still exists for book1.
    runtime
        .permanently_delete_books(vec![book2.id.clone()])
        .await
        .unwrap();
    assert!(runtime.list_trash().await.unwrap().is_empty());
    assert_eq!(runtime.list_books().await.unwrap().len(), 1);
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
        sink.clone(),
    )
    .await;

    let boot = runtime.bootstrap_state();
    assert_eq!(boot.phase, StartupPhase::StartupFailed);
    assert_eq!(
        boot.startup_error.as_ref().unwrap().code,
        ErrorCode::ConfigInvalid.code()
    );
    // Corrupted config file must NOT be overwritten on startup.
    assert_eq!(
        fs::read(config_dir.join("settings.json")).unwrap(),
        corrupt_json
    );
    assert!(!lib_root.exists());

    // Retrying while settings.json is still corrupted fails with ConfigInvalid.
    let still_bad = runtime.retry_startup().await.unwrap_err();
    assert_eq!(still_bad.code, ErrorCode::ConfigInvalid.code());

    // Switching locale on StartupError screen must relocalize diagnostics WITHOUT overwriting
    // the corrupted settings.json on disk, and partial update_settings must be rejected.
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
    assert_eq!(
        fs::read(config_dir.join("settings.json")).unwrap(),
        corrupt_json
    );
    let update_err = runtime
        .update_settings(UpdateSettingsRequest {
            locale: Some(AppLocale::En),
            local_library_root: None,
        })
        .await
        .unwrap_err();
    assert_eq!(update_err.code, ErrorCode::ConfigInvalid.code());
    assert_eq!(
        fs::read(config_dir.join("settings.json")).unwrap(),
        corrupt_json
    );

    // (1a) User fixes settings.json externally and calls retry_startup().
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
    assert!(lib_root.join("library.db").is_file());

    // (1b) User externally deletes corrupted settings.json and calls retry_startup():
    //      preserves in-memory locale & theme, writes default settings.json, and opens library.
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
    assert_eq!(
        runtime_del.bootstrap_state().phase,
        StartupPhase::StartupFailed
    );
    runtime_del.set_locale(AppLocale::Zh).unwrap();
    runtime_del.set_theme(AppTheme::Green).unwrap();
    assert_eq!(
        fs::read(config_dir_del.join("settings.json")).unwrap(),
        corrupt_json
    );

    fs::remove_file(config_dir_del.join("settings.json")).unwrap();
    let recovered_del = runtime_del
        .retry_startup()
        .await
        .expect("retry after external delete");
    assert_eq!(recovered_del.phase, StartupPhase::Ready);
    assert_eq!(recovered_del.locale, AppLocale::Zh);
    assert_eq!(recovered_del.theme, AppTheme::Green);
    assert!(lib_root_del.join("library.db").is_file());
    assert!(config_dir_del.join("settings.json").is_file());

    // (2) Calling reset_corrupted_settings() preserves in-memory locale & theme, writes default
    //     settings.json, clears buffered startup errors, and emits runtime_state.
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
    assert_eq!(
        runtime_reset.bootstrap_state().phase,
        StartupPhase::StartupFailed
    );

    runtime_reset.set_locale(AppLocale::Zh).unwrap();
    runtime_reset.set_theme(AppTheme::Blue).unwrap();
    assert_eq!(
        fs::read(config_dir_reset.join("settings.json")).unwrap(),
        corrupt_json
    );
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
    assert!(lib_root_reset.join("library.db").is_file());
    assert_eq!(sink_reset.runtime_states().len(), 1);
    assert_eq!(sink_reset.runtime_states()[0].phase, StartupPhase::Ready);

    let saved_cfg = ConfigStore::new(&config_dir_reset)
        .load()
        .expect("load reset settings.json")
        .expect("settings.json exists");
    assert_eq!(saved_cfg.locale, AppLocale::Zh);
    assert_eq!(saved_cfg.theme, AppTheme::Blue);
    assert_eq!(saved_cfg.local_library_root, None);

    // (3) Calling reset_corrupted_settings() when already Ready is rejected with RuntimeNotReady.
    let ready_reject = runtime_reset
        .reset_corrupted_settings()
        .await
        .unwrap_err();
    assert_eq!(ready_reject.code, ErrorCode::RuntimeNotReady.code());
    let still_saved = ConfigStore::new(&config_dir_reset)
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(still_saved.theme, AppTheme::Blue);
}

#[tokio::test]
async fn theme_selection_applies_and_persists_across_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let default_root = tmp.path().join("default_lib");
    let sink = Arc::new(RecordingSink::default());

    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(default_root.clone()),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;
    assert_eq!(runtime.bootstrap_state().phase, StartupPhase::Ready);
    assert_eq!(runtime.bootstrap_state().theme, AppTheme::Default);
    assert!(config_dir.join("settings.json").is_file());

    let boot = runtime.set_theme(AppTheme::Green).expect("set green theme");
    assert_eq!(boot.theme, AppTheme::Green);

    let boot = runtime
        .set_theme(AppTheme::Yellow)
        .expect("set yellow theme");
    assert_eq!(boot.theme, AppTheme::Yellow);
    runtime.shutdown().await;
    drop(runtime);

    let restarted = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(default_root),
        AppLocale::En,
        None,
        sink,
    )
    .await;
    assert_eq!(restarted.bootstrap_state().theme, AppTheme::Yellow);
    restarted.shutdown().await;
}

#[tokio::test]
async fn custom_regex_tags_resolve_to_text_while_preserving_regex_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("library");

    let (custom_tag_id, date_tag_id, plain_text_tag_id, none_tag_id) = {
        let local = shiro_core::infrastructure::library_runtime::LocalLibrary::open(&lib_root, None)
            .await
            .expect("open local library");

        let custom_tag = local
            .tag_command_service()
            .define_tag(
                shiro_core::application::library::tag::commands::CreateTagDefinitionCommand {
                    name: "Code".into(),
                    parent_id: None,
                    color: "#336699".into(),
                    allows_value: true,
                    value_regex: Some("[A-Z]{3}".into()),
                },
            )
            .await
            .expect("define custom regex tag");

        let date_tag = local
            .tag_command_service()
            .define_tag(
                shiro_core::application::library::tag::commands::CreateTagDefinitionCommand {
                    name: "Published".into(),
                    parent_id: None,
                    color: "#336699".into(),
                    allows_value: true,
                    value_regex: TagValueType::Date.default_regex().map(str::to_owned),
                },
            )
            .await
            .expect("define preset date tag");

        let plain_text_tag = local
            .tag_command_service()
            .define_tag(
                shiro_core::application::library::tag::commands::CreateTagDefinitionCommand {
                    name: "Note".into(),
                    parent_id: None,
                    color: "#336699".into(),
                    allows_value: true,
                    value_regex: None,
                },
            )
            .await
            .expect("define plain text tag");

        let none_tag = local
            .tag_command_service()
            .define_tag(
                shiro_core::application::library::tag::commands::CreateTagDefinitionCommand {
                    name: "Favorite".into(),
                    parent_id: None,
                    color: "#336699".into(),
                    allows_value: false,
                    value_regex: None,
                },
            )
            .await
            .expect("define none tag");

        (custom_tag.id, date_tag.id, plain_text_tag.id, none_tag.id)
    };

    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(lib_root),
        AppLocale::En,
        None,
        Arc::new(RecordingSink::default()),
    )
    .await;

    let pdf_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_pattern.pdf"))
        .expect("smoke_pattern.pdf");
    let book = runtime
        .import_stream(
            "op-custom-regex",
            "CustomTag.pdf",
            Cursor::new(pdf_bytes),
            None,
            None,
        )
        .await
        .expect("import pdf");

    let tree = runtime.get_tag_tree().await.expect("get tag tree");
    let custom = tree.iter().find(|n| n.tag.id == custom_tag_id).unwrap();
    assert_eq!(custom.tag.value_type, TagValueType::Text);
    assert_eq!(custom.tag.value_regex.as_deref(), Some("[A-Z]{3}"));

    let date = tree.iter().find(|n| n.tag.id == date_tag_id).unwrap();
    assert_eq!(date.tag.value_type, TagValueType::Date);
    assert_eq!(
        date.tag.value_regex.as_deref(),
        Some("^[0-9]{4}-[0-9]{2}-[0-9]{2}$")
    );

    let plain = tree.iter().find(|n| n.tag.id == plain_text_tag_id).unwrap();
    assert_eq!(plain.tag.value_type, TagValueType::Text);
    assert_eq!(plain.tag.value_regex, None);

    let none = tree.iter().find(|n| n.tag.id == none_tag_id).unwrap();
    assert_eq!(none.tag.value_type, TagValueType::None);
    assert_eq!(none.tag.value_regex, None);

    let invalid = runtime
        .bind_book_tag(book.id.clone(), custom_tag_id.clone(), Some("ab".into()))
        .await
        .unwrap_err();
    assert_eq!(invalid.code, ErrorCode::TagValueRegexMismatch.code());

    runtime
        .bind_book_tag(book.id.clone(), custom_tag_id, Some("ABC".into()))
        .await
        .expect("custom regex matching value should succeed");
}

#[tokio::test]
async fn local_runtime_reads_updates_clears_and_reports_errors_for_book_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("library");
    let sink = Arc::new(RecordingSink::default());

    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(lib_root),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;

    let epub_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_cover.epub"))
        .expect("smoke_cover.epub");
    let book = runtime
        .import_stream(
            "op-meta-local",
            "LocalMeta.epub",
            Cursor::new(epub_bytes.clone()),
            None,
            None,
        )
        .await
        .expect("import epub");

    let initial = runtime
        .get_book_metadata(book.id.clone())
        .await
        .expect("get initial metadata");
    assert_eq!(initial.book_id, book.id);
    assert_eq!(initial.book_type, "EPUB");
    assert_eq!(initial.file_size, epub_bytes.len() as u64);
    assert_eq!(initial.page_count, None);

    runtime
        .edit_book_metadata(
            book.id.clone(),
            EditableBookMetadata {
                subtitle: "Local Edition".into(),
                authors: vec!["Alice".into(), "Bob".into()],
                publisher: "Local Press".into(),
                published_date: "2025".into(),
                language: "en-us".into(),
                description: "Local summary.".into(),
                identifier: "978-0-306-40615-7".into(),
            },
        )
        .await
        .expect("edit all metadata together");

    let updated = runtime
        .get_book_metadata(book.id.clone())
        .await
        .expect("get updated metadata");
    assert_eq!(updated.subtitle.as_deref(), Some("Local Edition"));
    assert_eq!(updated.authors, vec!["Alice", "Bob"]);
    assert_eq!(updated.publisher.as_deref(), Some("Local Press"));
    assert_eq!(updated.published_date.as_deref(), Some("2025"));
    assert_eq!(updated.language.as_deref(), Some("en-US"));
    assert_eq!(updated.description.as_deref(), Some("Local summary."));
    assert_eq!(updated.identifier.as_deref(), Some("9780306406157"));

    sink.clear();
    let author_err = runtime
        .edit_book_metadata(
            book.id.clone(),
            EditableBookMetadata {
                subtitle: "Local Edition".into(),
                authors: vec!["Alice".into(), "Alice".into()],
                publisher: "Local Press".into(),
                published_date: "2025".into(),
                language: "en-US".into(),
                description: "Local summary.".into(),
                identifier: "9780306406157".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(author_err.code, ErrorCode::BookInvalidAuthor.code());
    assert_eq!(sink.events().len(), 1);
    assert_eq!(sink.events()[0].code, ErrorCode::BookInvalidAuthor.code());

    sink.clear();
    let err = runtime
        .edit_book_metadata(
            book.id.clone(),
            EditableBookMetadata {
                subtitle: "Local Edition".into(),
                authors: vec!["Alice".into(), "Bob".into()],
                publisher: "Local Press".into(),
                published_date: "2025-13-01".into(),
                language: "en-US".into(),
                description: "Local summary.".into(),
                identifier: "9780306406157".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::BookInvalidPublishedDate.code());
    assert_eq!(sink.events().len(), 1);
    assert_eq!(sink.events()[0].code, ErrorCode::BookInvalidPublishedDate.code());

    runtime
        .edit_book_metadata(
            book.id.clone(),
            EditableBookMetadata {
                subtitle: String::new(),
                authors: Vec::new(),
                publisher: String::new(),
                published_date: String::new(),
                language: String::new(),
                description: String::new(),
                identifier: String::new(),
            },
        )
        .await
        .expect("clear full metadata");

    let cleared = runtime
        .get_book_metadata(book.id.clone())
        .await
        .expect("get cleared metadata");
    assert_eq!(cleared.subtitle, None);
    assert!(cleared.authors.is_empty());
    assert_eq!(cleared.publisher, None);
    assert_eq!(cleared.published_date, None);
    assert_eq!(cleared.language, None);
    assert_eq!(cleared.description, None);
    assert_eq!(cleared.identifier, None);
}

#[tokio::test]
async fn local_runtime_manages_bookmarks_and_highlights_and_dispatches_errors() {
    use shiro_core::application::library::book::dto::{
        BookmarkLocatorDto, EpubPointTargetDto, EpubRangeTargetDto, HighlightAppearanceDto,
        HighlightLocatorDto, HighlightStyleDto, NormalizedRectDto, PdfPageRectsDto,
        PdfSelectionTargetDto,
    };

    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("library");
    let sink = Arc::new(RecordingSink::default());

    let runtime = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(lib_root),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;

    let samples_dir = workspace_root().join("crates/core/tests/samples");
    let epub_bytes = fs::read(samples_dir.join("sample_document.epub")).expect("sample epub");
    let pdf_bytes = fs::read(samples_dir.join("sample_document.pdf")).expect("sample pdf");

    let epub = runtime
        .import_stream(
            "op-bm-epub",
            "LocalBookmarkEpub.epub",
            Cursor::new(epub_bytes),
            None,
            None,
        )
        .await
        .expect("import epub");
    let pdf = runtime
        .import_stream(
            "op-bm-pdf",
            "LocalHighlightPdf.pdf",
            Cursor::new(pdf_bytes),
            None,
            None,
        )
        .await
        .expect("import pdf");

    let bm = runtime
        .create_bookmark(
            epub.id.clone(),
            BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "./EPUB/chapter1.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.25 },
            },
            Some(0.1),
            Some("Local bookmark".into()),
        )
        .await
        .expect("create local bookmark");
    assert_eq!(
        runtime
            .list_bookmarks(epub.id.clone(), Some("/EPUB/chapter1.xhtml".into()), None)
            .await
            .unwrap(),
        vec![bm.clone()]
    );
    let renamed = runtime
        .change_bookmark_label(epub.id.clone(), bm.id.clone(), "Updated".into())
        .await
        .unwrap();
    assert_eq!(renamed.label.as_deref(), Some("Updated"));
    let cleared = runtime
        .clear_bookmark_label(epub.id.clone(), bm.id.clone())
        .await
        .unwrap();
    assert_eq!(cleared.label, None);
    runtime
        .delete_bookmark(epub.id.clone(), bm.id.clone())
        .await
        .unwrap();
    assert!(
        runtime
            .list_bookmarks(epub.id.clone(), None, None)
            .await
            .unwrap()
            .is_empty()
    );

    let hl = runtime
        .create_highlight(
            pdf.id.clone(),
            HighlightLocatorDto::Pdf {
                page_index: 1,
                target: PdfSelectionTargetDto {
                    rects: vec![NormalizedRectDto {
                        left: 0.1,
                        top: 0.7,
                        width: 0.5,
                        height: 0.04,
                    }],
                    extra_pages: vec![PdfPageRectsDto {
                        page_index: 2,
                        rects: vec![NormalizedRectDto {
                            left: 0.1,
                            top: 0.1,
                            width: 0.4,
                            height: 0.04,
                        }],
                    }],
                },
            },
            Some(0.25),
            "PDF cross-page quote".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#ffeb3b".into()),
            },
        )
        .await
        .expect("create local pdf highlight");
    assert_eq!(
        runtime
            .list_highlights(pdf.id.clone(), None, Some(2))
            .await
            .unwrap(),
        vec![hl.clone()]
    );

    let recolored = runtime
        .change_highlight_appearance(
            pdf.id.clone(),
            hl.id.clone(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::WavyUnderline,
                color: Some("#4caf50".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(recolored.appearance.style, HighlightStyleDto::WavyUnderline);
    assert_eq!(recolored.appearance.color.as_deref(), Some("#4CAF50FF"));

    sink.clear();
    let mismatch = runtime
        .create_highlight(
            epub.id.clone(),
            HighlightLocatorDto::Pdf {
                page_index: 0,
                target: PdfSelectionTargetDto {
                    rects: vec![NormalizedRectDto {
                        left: 0.1,
                        top: 0.1,
                        width: 0.4,
                        height: 0.04,
                    }],
                    extra_pages: vec![],
                },
            },
            None,
            "Wrong book type".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Strikethrough,
                color: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(mismatch.code, ErrorCode::BookLocatorFormatMismatch.code());
    assert_eq!(sink.events().len(), 1);
    assert_eq!(
        sink.events()[0].code,
        ErrorCode::BookLocatorFormatMismatch.code()
    );

    sink.clear();
    let bad_cfi = runtime
        .create_highlight(
            epub.id,
            HighlightLocatorDto::Epub {
                spine_index: Some(0),
                href: "EPUB/chapter1.xhtml".into(),
                target: EpubRangeTargetDto {
                    cfi: "not-a-cfi".into(),
                },
            },
            None,
            "Invalid CFI".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Strikethrough,
                color: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(bad_cfi.code, ErrorCode::BookInvalidEpubCfi.code());
    assert_eq!(sink.events().len(), 1);

    runtime.delete_highlight(pdf.id.clone(), hl.id).await.unwrap();
    assert!(
        runtime
            .list_highlights(pdf.id, None, None)
            .await
            .unwrap()
            .is_empty()
    );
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

    let emitted = sink.runtime_states();
    let summary: Vec<(AppLocale, AppTheme)> =
        emitted.iter().map(|s| (s.locale, s.theme)).collect();
    assert_eq!(
        summary,
        vec![
            (AppLocale::Zh, AppTheme::Default),
            (AppLocale::Zh, AppTheme::Blue),
            (AppLocale::En, AppTheme::Blue),
        ]
    );
}
