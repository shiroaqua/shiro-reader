mod commands;
pub mod config;
pub mod cover;
pub mod dto;
pub mod epub_reader;
pub mod error_sink;
mod font_protocol;
pub mod import_manager;
pub mod library_scheduler;
pub mod local_import;
pub mod pdfium;
pub mod reader_config;
pub mod reader_fonts;
pub mod reader_windows;
pub mod runtime;
pub mod tag_value;

#[cfg(test)]
extern crate self as shiro_reader_client_lib;

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
pub(crate) mod test_support;

use std::{
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use shiro_error_catalog::{AppLocale, ErrorCode, ErrorEventPayload};
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tauri_plugin_dialog::FilePath;

use crate::{
    config::{ClientLogLevel, ConfigStore, PlatformCapabilities},
    dto::{BootstrapStateDto, ImportPanelSnapshotDto, StartupPhase},
    error_sink::ErrorSink,
    import_manager::{ImportSourceLocator, ImportSourceOpener, OpenImportSourceFuture},
    pdfium::PdfiumHandle,
    runtime::ClientRuntime,
};

/// Tauri event name carrying Rust-localized client error notifications.
pub const ERROR_EVENT_NAME: &str = "shiro://error";

/// Tauri event name carrying asynchronous runtime state transitions.
pub const RUNTIME_STATE_EVENT_NAME: &str = "shiro://runtime-state";

/// Tauri event name carrying concurrent import queue snapshots.
pub const IMPORT_STATE_EVENT_NAME: &str = "shiro://import-state";

/// Tauri event name carrying local reader settings and custom font manifest updates.
pub const READER_SETTINGS_EVENT_NAME: &str = "shiro://reader-settings";

/// Tauri event name carrying bounded book eviction notifications.
pub const BOOK_EVICTION_EVENT_NAME: &str = "shiro://book-eviction";

/// Tauri event name carrying sync connection status snapshots.
pub const SYNC_STATE_EVENT_NAME: &str = "shiro://sync-state";

/// Tauri event name carrying side-channel client notifications.
pub const CLIENT_NOTIFICATION_EVENT_NAME: &str = "shiro://client-notification";

pub struct ClientAppState {
    pub runtime: Arc<ClientRuntime>,
    pub reader_windows: Arc<reader_windows::ReaderWindowCoordinator>,
}

impl ClientAppState {
    pub fn new(runtime: Arc<ClientRuntime>) -> Self {
        Self {
            runtime,
            reader_windows: Arc::new(reader_windows::ReaderWindowCoordinator::new()),
        }
    }
}

struct TauriSourceOpener {
    app: AppHandle,
}

impl ImportSourceOpener for TauriSourceOpener {
    fn open_source(&self, locator: &ImportSourceLocator) -> OpenImportSourceFuture {
        let app = self.app.clone();
        let locator = locator.clone();
        Box::pin(async move {
            let file_path = match locator {
                ImportSourceLocator::Path(path) => FilePath::Path(path),
                ImportSourceLocator::Uri(uri) => {
                    let parsed = url::Url::parse(&uri).map_err(|_| ErrorCode::ImportReadFailed)?;
                    FilePath::Url(parsed)
                }
            };
            tokio::task::spawn_blocking(move || {
                commands::open_book_source(&app, file_path)
                    .map(|(reader, size)| (Pin::from(reader), size))
                    .map_err(|err| {
                        tracing::warn!(error = %err, "failed to open import book source");
                        ErrorCode::ImportReadFailed
                    })
            })
            .await
            .map_err(|_| ErrorCode::ImportReadFailed)?
        })
    }
}

struct TauriErrorSink {
    app: AppHandle,
}

impl ErrorSink for TauriErrorSink {
    fn emit_error(&self, event: &ErrorEventPayload) {
        let _ = self.app.emit(ERROR_EVENT_NAME, event);
    }

    fn emit_runtime_state(&self, state: &BootstrapStateDto) {
        let _ = self.app.emit(RUNTIME_STATE_EVENT_NAME, state);
        if state.phase != StartupPhase::Ready
            && let Some(app_state) = self.app.try_state::<ClientAppState>()
        {
            app_state
                .reader_windows
                .close_all_windows_sync(&self.app, &app_state.runtime);
        }
    }

    fn emit_import_state(&self, snapshot: &ImportPanelSnapshotDto) {
        let _ = self.app.emit(IMPORT_STATE_EVENT_NAME, snapshot);
    }
}

fn detect_system_locale() -> AppLocale {
    tauri_plugin_os::locale()
        .as_deref()
        .map(AppLocale::detect_from_tag)
        .unwrap_or(AppLocale::En)
}

#[cfg(desktop)]
pub(crate) fn localized_app_title(locale: AppLocale) -> &'static str {
    match locale {
        AppLocale::Zh => "白读",
        AppLocale::En => "ShiroReader",
    }
}

pub(crate) fn sync_window_title(app: &AppHandle, locale: AppLocale) {
    #[cfg(desktop)]
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_title(localized_app_title(locale));
    }
    #[cfg(not(desktop))]
    let _ = (app, locale);
}

fn build_client_env_filter(
    capabilities: &PlatformCapabilities,
    configured_level: Option<ClientLogLevel>,
    rust_log: Option<&str>,
) -> tracing_subscriber::EnvFilter {
    if !capabilities.can_configure_log_level {
        return tracing_subscriber::EnvFilter::new(ClientLogLevel::compile_default().as_str());
    }

    if let Some(raw) = rust_log.map(str::trim).filter(|raw| !raw.is_empty())
        && let Ok(filter) = tracing_subscriber::EnvFilter::try_new(raw)
    {
        return filter;
    }

    let level = configured_level.unwrap_or_else(ClientLogLevel::compile_default);
    tracing_subscriber::EnvFilter::new(level.as_str())
}

fn init_client_logging(config_dir: &Path, capabilities: &PlatformCapabilities) {
    let (configured_level, rust_log) = if capabilities.can_configure_log_level {
        let configured = ConfigStore::new(config_dir)
            .load()
            .ok()
            .flatten()
            .and_then(|cfg| cfg.log_level);
        let env_filter = std::env::var(tracing_subscriber::EnvFilter::DEFAULT_ENV).ok();
        (configured, env_filter)
    } else {
        (None, None)
    };

    let filter = build_client_env_filter(capabilities, configured_level, rust_log.as_deref());
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = match tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_os::init())
        .register_asynchronous_uri_scheme_protocol("shiro-cover", |ctx, request, responder| {
            let runtime = Arc::clone(&ctx.app_handle().state::<ClientAppState>().runtime);
            let path = request.uri().path().to_owned();
            tauri::async_runtime::spawn(async move {
                let response = cover::handle_cover_request(&runtime, &path).await;
                responder.respond(response);
            });
        })
        .register_asynchronous_uri_scheme_protocol("shiro-font", |ctx, request, responder| {
            let runtime = Arc::clone(&ctx.app_handle().state::<ClientAppState>().runtime);
            let method = request.method().clone();
            let path = request.uri().path().to_owned();
            tauri::async_runtime::spawn(async move {
                let response = font_protocol::handle_font_request(&runtime, &method, &path).await;
                responder.respond(response);
            });
        })
        .setup(|app| {
            let handle = app.handle();

            // Keep client settings separate from library data on every platform.
            let config_dir = handle
                .path()
                .app_config_dir()
                .or_else(|_| handle.path().app_data_dir())
                .unwrap_or_else(|_| PathBuf::from("config"));

            let default_library_root = handle
                .path()
                .app_local_data_dir()
                .or_else(|_| handle.path().app_data_dir())
                .map(|dir| dir.join("library"))
                .unwrap_or_else(|_| PathBuf::from("library"));

            let capabilities = PlatformCapabilities::current_host(default_library_root);
            init_client_logging(&config_dir, &capabilities);

            let resource_dir = handle.path().resource_dir().ok();
            let pdfium = PdfiumHandle::spawn_bundled(resource_dir.as_deref());
            let detected_locale = detect_system_locale();
            let sink = Arc::new(TauriErrorSink {
                app: handle.clone(),
            });
            let source_opener = Arc::new(TauriSourceOpener {
                app: handle.clone(),
            });

            let runtime = tauri::async_runtime::block_on(
                ClientRuntime::initialize_with_source_opener(
                    config_dir,
                    capabilities,
                    detected_locale,
                    pdfium,
                    sink,
                    source_opener,
                ),
            );

            let initial_locale = runtime.bootstrap_state().locale;
            sync_window_title(handle, initial_locale);
            let app_state = ClientAppState::new(runtime);
            let evict_app = handle.clone();
            let evict_windows = Arc::clone(&app_state.reader_windows);
            let evict_runtime = Arc::clone(&app_state.runtime);
            let mut eviction_rx = tauri::async_runtime::block_on(
                app_state
                    .runtime
                    .library_scheduler()
                    .subscribe_book_evictions(),
            );
            tauri::async_runtime::spawn(async move {
                while let Some(notice) = eviction_rx.recv().await {
                    evict_windows
                        .evict_notice_with_host(&evict_app, &evict_runtime, &notice)
                        .await;
                    let _ = evict_app.emit(
                        BOOK_EVICTION_EVENT_NAME,
                        crate::dto::BookEvictionNoticeDto::from(&notice),
                    );
                }
            });
            let notify_app = handle.clone();
            let mut notification_rx = tauri::async_runtime::block_on(
                app_state
                    .runtime
                    .library_scheduler()
                    .subscribe_notifications(),
            );
            tauri::async_runtime::spawn(async move {
                while let Some(event) = notification_rx.recv().await {
                    if let crate::library_scheduler::WireClientNotificationEvent::SyncStatusUpdated(
                        ref status,
                    ) = event
                    {
                        let _ = notify_app.emit(SYNC_STATE_EVENT_NAME, status);
                    }
                    let _ = notify_app.emit(CLIENT_NOTIFICATION_EVENT_NAME, &event);
                }
            });
            app.manage(app_state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_state,
            commands::reset_corrupted_settings,
            commands::update_settings,
            commands::set_app_locale,
            commands::set_app_theme,
            commands::pick_library_dir,
            commands::repair_local_library_root,
            commands::retry_startup,
            commands::exit_app,
            commands::trigger_long_press_haptic,
            commands::library_session_connect,
            commands::library_subscribe,
            commands::library_unsubscribe,
            commands::book_rename,
            commands::books_archive,
            commands::archived_books_restore,
            commands::archived_books_purge,
            commands::book_navigation,
            commands::book_metadata_edit,
            commands::book_bookmark_add,
            commands::book_bookmark_label_change,
            commands::book_bookmark_label_clear,
            commands::book_bookmark_remove,
            commands::book_highlight_add,
            commands::book_highlight_restyle,
            commands::book_highlight_remove,
            commands::epub_open,
            commands::epub_attach_or_open,
            commands::epub_read_entry,
            commands::epub_close,
            commands::reader_get_settings,
            commands::reader_update_global_settings,
            commands::reader_set_book_override,
            commands::reader_reset_book_override,
            commands::reader_list_system_fonts,
            commands::reader_pick_and_import_font,
            commands::reader_delete_custom_font,
            commands::reader_read_custom_font,
            commands::reader_open_book,
            commands::reader_get_window_snapshot,
            commands::reader_activate_tab,
            commands::reader_reorder_tabs,
            commands::reader_close_tab,
            commands::reader_update_tab_state,
            commands::reader_report_tab_strip_metrics,
            commands::reader_move_tab_to_window,
            commands::reader_tear_off_tab,
            commands::reader_drag_start,
            commands::reader_drag_over,
            commands::reader_drag_commit,
            commands::reader_drag_cancel,
            commands::reader_open_external_url,
            commands::tag_define,
            commands::tag_rename,
            commands::tag_recolor,
            commands::tag_move,
            commands::tag_undefine,
            commands::book_tag_bind,
            commands::book_tag_unbind,
            commands::group_create,
            commands::group_rename,
            commands::group_move,
            commands::group_dissolve,
            commands::group_archive,
            commands::archived_groups_restore,
            commands::archived_groups_purge,
            commands::books_move_to_group,
            commands::merge_books,
            commands::merge_groups,
            commands::merge_tags,
            commands::conflict_inbox_list,
            commands::conflict_inbox_dismiss,
            commands::sync_discover_server,
            commands::sync_login,
            commands::sync_logout,
            commands::sync_switch_workspace,
            commands::sync_trigger_now,
            commands::sync_get_status,
            commands::reader_get_local_resume,
            commands::reader_query_cross_device_progress,
            commands::reader_record_telemetry,
            commands::reader_flush_book_close,
            commands::import_get_state,
            commands::import_pick_and_enqueue,
            commands::import_enqueue_paths,
            commands::import_retry_task,
            commands::import_cancel_task,
            commands::import_cancel_all,
            commands::import_dismiss_task,
            commands::import_dismiss_errors,
            commands::import_set_concurrency,
            commands::import_clear_completed,
        ])
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let state = window.app_handle().state::<ClientAppState>();
                state.runtime.library_scheduler().remove_window(window.label());
            }
            #[cfg(desktop)]
            {
                let label = window.label().to_owned();
                let state = window.app_handle().state::<ClientAppState>();
                match event {
                    tauri::WindowEvent::Focused(true) => {
                        state.reader_windows.on_window_focused(&label);
                    }
                    tauri::WindowEvent::Destroyed => {
                        state.reader_windows.on_window_destroyed(
                            window.app_handle(),
                            &label,
                            &state.runtime,
                        );
                    }
                    tauri::WindowEvent::CloseRequested { .. } if label == "main" => {
                        state
                            .reader_windows
                            .close_all_windows_sync(window.app_handle(), &state.runtime);
                    }
                    _ => {}
                }
            }
        })
        .build(tauri::generate_context!())
    {
        Ok(app) => app,
        Err(err) => {
            tracing::error!(error = %err, "failed to build ShiroReader client");
            return;
        }
    };

    fn handle_run_event(app_handle: &AppHandle, event: RunEvent) {
        if let RunEvent::Exit = event {
            let state = app_handle.state::<ClientAppState>();
            state
                .reader_windows
                .close_all_windows_sync(app_handle, &state.runtime);
            tauri::async_runtime::block_on(state.runtime.shutdown());
        }
    }

    #[cfg(target_os = "android")]
    {
        use std::io::Write;

        let exit_code = app.run_return(handle_run_event);
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();

        // Tauri's `App::run` finishes with `std::process::exit` inside `tao` on
        // Android, running libc `atexit` C++ static destructors (including
        // `libhwui`'s `CommonPool` mutex) while HWUI worker threads are still
        // waiting on it, causing a Bionic FORTIFY SIGABRT crash. At this point
        // `RunEvent::Exit` and Tauri's `cleanup_before_exit()` have already
        // completed, so terminate via `_exit` directly.
        unsafe extern "C" {
            fn _exit(status: std::ffi::c_int) -> !;
        }
        unsafe { _exit(exit_code) };
    }

    #[cfg(not(target_os = "android"))]
    {
        app.run(handle_run_event);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Cursor,
        path::PathBuf,
        sync::Arc,
    };

    use shiro_error_catalog::AppLocale;

    use tauri::http::Method;

    use crate::{
        build_client_env_filter,
        config::{ClientLogLevel, PlatformCapabilities},
        cover::handle_cover_request,
        dto::StartupPhase,
        error_sink::NoopErrorSink,
        font_protocol::handle_font_request,
        runtime::ClientRuntime,
        test_support::{OTF_MAGIC, TTF_MAGIC, minimal_sfnt, smoke_cover_epub},
    };

    #[tokio::test]
    async fn cover_protocol_handles_bad_paths_and_uninitialized_runtime_without_panicking() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(config_dir.join("settings.json"), b"{corrupted-json").unwrap();

        let runtime = ClientRuntime::initialize(
            &config_dir,
            PlatformCapabilities::current_host(tmp.path().join("library")),
            AppLocale::En,
            None,
            Arc::new(NoopErrorSink),
        )
        .await;
        assert_eq!(
            runtime.bootstrap_state().phase,
            StartupPhase::StartupFailed
        );

        for bad_path in ["/", "/book/", "/book/a/b", "/other/123"] {
            let resp = handle_cover_request(&runtime, bad_path).await;
            assert_eq!(resp.status(), 404, "path={bad_path}");
        }

        let resp = handle_cover_request(&runtime, "/book/valid-id").await;
        assert_eq!(resp.status(), 503);
    }

    #[tokio::test]
    async fn cover_protocol_serves_imported_epub_cover_and_404_for_missing_book() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = ClientRuntime::initialize(
            tmp.path().join("config"),
            PlatformCapabilities::current_host(tmp.path().join("library")),
            AppLocale::En,
            None,
            Arc::new(NoopErrorSink),
        )
        .await;

        let epub_bytes = smoke_cover_epub();

        let book = runtime
            .import_stream(
                "op-cover-test",
                "Smoke EPUB.epub",
                Cursor::new(epub_bytes),
                None,
                None,
            )
            .await
            .expect("import epub");

        let resp = handle_cover_request(&runtime, &format!("/book/{}", book.id)).await;
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers().get("content-type").unwrap(), "image/png");
        assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
        assert!(resp.body().starts_with(b"\x89PNG\r\n\x1a\n"));

        let missing =
            handle_cover_request(&runtime, "/book/00000000-0000-0000-0000-000000000000").await;
        assert_eq!(missing.status(), 404);
    }

    #[test]
    fn client_env_filter_respects_platform_capabilities_and_precedence() {
        let desktop_caps = PlatformCapabilities {
            can_pick_library_dir: true,
            can_configure_log_level: true,
            can_import_books: true,
            retain_completed_imports: false,
            default_library_root: PathBuf::from("library"),
            cover_url_base: "http://shiro-cover.localhost/book/".to_owned(),
            font_url_base: "shiro-font://localhost/font/".to_owned(),
            can_enumerate_system_fonts: true,
        };
        let mobile_caps = PlatformCapabilities {
            can_pick_library_dir: false,
            can_configure_log_level: false,
            can_import_books: true,
            retain_completed_imports: true,
            default_library_root: PathBuf::from("library"),
            cover_url_base: "http://shiro-cover.localhost/book/".to_owned(),
            font_url_base: "http://shiro-font.localhost/font/".to_owned(),
            can_enumerate_system_fonts: false,
        };

        assert_eq!(
            build_client_env_filter(&desktop_caps, None, None).to_string(),
            ClientLogLevel::compile_default().as_str()
        );
        assert_eq!(
            build_client_env_filter(&desktop_caps, Some(ClientLogLevel::Warn), None).to_string(),
            "warn"
        );
        assert_eq!(
            build_client_env_filter(
                &desktop_caps,
                Some(ClientLogLevel::Warn),
                Some("shiro_reader_client_lib=trace"),
            )
            .to_string(),
            "shiro_reader_client_lib=trace"
        );
        assert_eq!(
            build_client_env_filter(&desktop_caps, Some(ClientLogLevel::Error), Some("   "))
                .to_string(),
            "error"
        );
        assert_eq!(
            build_client_env_filter(
                &desktop_caps,
                Some(ClientLogLevel::Error),
                Some("invalid[directive"),
            )
            .to_string(),
            "error"
        );

        assert_eq!(
            build_client_env_filter(
                &mobile_caps,
                Some(ClientLogLevel::Trace),
                Some("error"),
            )
            .to_string(),
            ClientLogLevel::compile_default().as_str()
        );
    }

    #[tokio::test]
    async fn font_protocol_serves_registered_fonts_with_cors_and_rejects_unknown_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = ClientRuntime::initialize(
            tmp.path().join("config"),
            PlatformCapabilities::current_host(tmp.path().join("library")),
            AppLocale::En,
            None,
            Arc::new(NoopErrorSink),
        )
        .await;

        let ttf_bytes = minimal_sfnt(TTF_MAGIC, "Shiro Protocol Font");
        let snapshot = runtime
            .import_custom_font_bytes("protocol.ttf".to_owned(), ttf_bytes.clone())
            .expect("import test font");
        assert_eq!(snapshot.custom_fonts.len(), 1);
        let font_id = snapshot.custom_fonts[0].font_id.clone();

        let otf_bytes = minimal_sfnt(OTF_MAGIC, "Shiro Protocol OTF");
        let otf_snapshot = runtime
            .import_custom_font_bytes("protocol.otf".to_owned(), otf_bytes.clone())
            .expect("import test otf font");
        let otf_id = otf_snapshot
            .custom_fonts
            .iter()
            .find(|f| f.family_name == "Shiro Protocol OTF")
            .expect("otf entry")
            .font_id
            .clone();

        let ok_resp = handle_font_request(&runtime, &Method::GET, &format!("/font/{font_id}")).await;
        assert_eq!(ok_resp.status(), 200);
        assert_eq!(ok_resp.headers().get("content-type").unwrap(), "font/ttf");
        assert_eq!(
            ok_resp.headers().get("access-control-allow-origin").unwrap(),
            "*"
        );
        assert_eq!(
            ok_resp.headers().get("cache-control").unwrap(),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(ok_resp.body(), &ttf_bytes);
        assert_eq!(
            ok_resp.headers().get("content-length").unwrap(),
            &ttf_bytes.len().to_string()
        );

        let head_resp =
            handle_font_request(&runtime, &Method::HEAD, &format!("/font/{font_id}")).await;
        assert_eq!(head_resp.status(), 200);
        assert_eq!(
            head_resp.headers().get("content-length").unwrap(),
            &ttf_bytes.len().to_string()
        );
        assert!(head_resp.body().is_empty());

        let opt_resp =
            handle_font_request(&runtime, &Method::OPTIONS, &format!("/font/{font_id}")).await;
        assert_eq!(opt_resp.status(), 204);
        assert_eq!(
            opt_resp.headers().get("access-control-allow-origin").unwrap(),
            "*"
        );
        assert_eq!(
            opt_resp.headers().get("access-control-allow-methods").unwrap(),
            "GET, HEAD, OPTIONS"
        );

        let otf_resp = handle_font_request(&runtime, &Method::GET, &format!("/font/{otf_id}")).await;
        assert_eq!(otf_resp.status(), 200);
        assert_eq!(otf_resp.headers().get("content-type").unwrap(), "font/otf");
        assert_eq!(otf_resp.body(), &otf_bytes);

        for disallowed in [Method::POST, Method::PUT, Method::DELETE] {
            let method_resp =
                handle_font_request(&runtime, &disallowed, &format!("/font/{font_id}")).await;
            assert_eq!(method_resp.status(), 405, "method={disallowed}");
        }

        let missing_id = "0".repeat(64);
        for bad_path in [
            "/",
            "/font/",
            "/font/not-hex",
            "/font/../secret",
            &format!("/font/{missing_id}"),
        ] {
            let resp = handle_font_request(&runtime, &Method::GET, bad_path).await;
            assert_eq!(resp.status(), 404, "bad_path={bad_path}");
        }
    }
}
