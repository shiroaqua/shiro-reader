use std::{io, path::PathBuf};

use shiro_domain::{BookId, BookmarkId, CommandId, GroupId, SpanId, TagId};
use shiro_error_catalog::{AppLocale, CommandErrorPayload, ErrorCode};
#[cfg(target_os = "android")]
use tauri::Manager;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_fs::{FsExt, OpenOptions};
use tokio::io::AsyncRead;
use uuid::Uuid;

use crate::{
    ClientAppState,
    config::{AppTheme, PersistedWorkspaceSelection},
    dto::{
        BookLatestPositionDto, BookNavigationOutput, BookmarkLocatorDto, BootstrapStateDto,
        ConflictInboxItemDto, CrossDeviceProgressPromptDto, DirtyBookMetadataPatchDto,
        HighlightAppearanceDto, HighlightLocatorDto, ImportPanelSnapshotDto, LoginInputDto,
        ManualMergeBooksDto, ManualMergeGroupsDto, ManualMergeTagsDto, NavigationLocatorDto,
        ServerDiscoveryDto, SyncStatusDto, TagValueRuleDto, TelemetryEventInputDto,
        UndefineTagStrategyDto, UpdateSettingsRequest,
    },
    epub_reader::{EpubSessionId, OpenEpubResponseDto},
    import_manager::{EnqueueImportItem, ImportSourceLocator},
    library_scheduler::{SharedWireFrame, WireLibraryRegion},
    reader_config::{ReaderProfileDto, ReaderProfilePatchDto, ReaderSettingsSnapshotDto},
    reader_fonts::SystemFontFamilyDto,
    reader_windows::{ReaderWindowHost, ReaderWindowSnapshotDto, TabStateUpdate},
};

fn parse_command_id(raw: &str, invalid_code: ErrorCode) -> Result<CommandId, ErrorCode> {
    let uuid = uuid::Uuid::parse_str(raw).map_err(|_| invalid_code)?;
    if uuid.get_version_num() != 7 {
        return Err(invalid_code);
    }
    Ok(CommandId::from_uuid(uuid))
}

fn parse_cmd_for_state(
    state: &ClientAppState,
    raw: &str,
    invalid_code: ErrorCode,
) -> Result<CommandId, CommandErrorPayload> {
    parse_command_id(raw, invalid_code)
        .map_err(|code| state.runtime.error_dispatcher().command_only(code))
}

fn parse_uuid_id<T>(
    state: &ClientAppState,
    raw: &str,
    invalid_code: ErrorCode,
    wrap: fn(Uuid) -> T,
) -> Result<T, CommandErrorPayload> {
    Uuid::parse_str(raw)
        .map(wrap)
        .map_err(|_| state.runtime.error_dispatcher().command_only(invalid_code))
}

fn parse_opt_uuid_id<T>(
    state: &ClientAppState,
    raw: Option<String>,
    invalid_code: ErrorCode,
    wrap: fn(Uuid) -> T,
) -> Result<Option<T>, CommandErrorPayload> {
    raw.map(|value| parse_uuid_id(state, &value, invalid_code, wrap))
        .transpose()
}

fn parse_uuid_ids<T>(
    state: &ClientAppState,
    raw_ids: Vec<String>,
    invalid_code: ErrorCode,
    wrap: fn(Uuid) -> T,
) -> Result<Vec<T>, CommandErrorPayload> {
    raw_ids
        .into_iter()
        .map(|value| parse_uuid_id(state, &value, invalid_code, wrap))
        .collect()
}

pub(crate) trait CommandEventHost: ReaderWindowHost {
    fn emit_reader_settings(&self, snapshot: &ReaderSettingsSnapshotDto);
}

impl CommandEventHost for AppHandle {
    fn emit_reader_settings(&self, snapshot: &ReaderSettingsSnapshotDto) {
        let _ = self.emit(crate::READER_SETTINGS_EVENT_NAME, snapshot);
    }
}

// -----------------------------------------------------------------------------
// Lifecycle, Settings & Platform Commands
// -----------------------------------------------------------------------------

#[tauri::command]
pub fn get_bootstrap_state(app: AppHandle, state: State<'_, ClientAppState>) -> BootstrapStateDto {
    let snapshot = state.runtime.bootstrap_state();
    sync_android_status_bar(&app, snapshot.theme);
    snapshot
}

#[tauri::command]
pub async fn reset_corrupted_settings(
    app: AppHandle,
    state: State<'_, ClientAppState>,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let snapshot = state.runtime.reset_corrupted_settings().await?;
    crate::sync_window_title(&app, snapshot.locale);
    sync_android_status_bar(&app, snapshot.theme);
    Ok(snapshot)
}

#[tauri::command]
pub async fn update_settings(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    request: UpdateSettingsRequest,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let snapshot = update_settings_with_host(&app, &state, request).await?;
    crate::sync_window_title(&app, snapshot.locale);
    Ok(snapshot)
}

pub(crate) async fn update_settings_with_host<H: ReaderWindowHost>(
    host: &H,
    state: &ClientAppState,
    request: UpdateSettingsRequest,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let snapshot = state.runtime.update_settings(request).await?;
    if snapshot.pending_restart {
        state
            .reader_windows
            .close_all_windows_async_with_host(host, &state.runtime)
            .await;
    }
    Ok(snapshot)
}

#[tauri::command]
pub fn set_app_locale(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    locale: AppLocale,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let snapshot = state.runtime.set_locale(locale)?;
    crate::sync_window_title(&app, snapshot.locale);
    Ok(snapshot)
}

#[tauri::command]
pub fn set_app_theme(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    theme: AppTheme,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let snapshot = state.runtime.set_theme(theme)?;
    sync_android_status_bar(&app, snapshot.theme);
    Ok(snapshot)
}

#[cfg(target_os = "android")]
fn sync_android_status_bar(app: &AppHandle, theme: AppTheme) {
    use jni::objects::JValue;

    let Some(webview) = app.get_webview_window("main") else {
        return;
    };
    // Keep these values aligned with the per-theme --background in styles.css.
    let color = match theme {
        AppTheme::Default => "#f9fafc",
        AppTheme::Pink => "#fff7fa",
        AppTheme::Green => "#f3fdf9",
        AppTheme::Blue => "#f4fbff",
        AppTheme::Yellow => "#fefaf1",
    }
    .to_owned();

    if let Err(error) = webview.with_webview(move |webview| {
        webview.jni_handle().exec(move |env, activity, _| {
            let result = (|| {
                let window = env
                    .call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?
                    .l()?;
                let java_color = env.new_string(color)?;
                let color = env
                    .call_static_method(
                        "android/graphics/Color",
                        "parseColor",
                        "(Ljava/lang/String;)I",
                        &[JValue::Object(&java_color)],
                    )?
                    .i()?;
                env.call_method(&window, "setStatusBarColor", "(I)V", &[JValue::Int(color)])?;
                let decor_view = env
                    .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?
                    .l()?;
                env.call_method(
                    &decor_view,
                    "setBackgroundColor",
                    "(I)V",
                    &[JValue::Int(color)],
                )?;
                Ok::<(), jni::errors::Error>(())
            })();

            if let Err(error) = result {
                tracing::warn!(?error, "failed to synchronize Android status bar color");
            }
        });
    }) {
        tracing::warn!(
            ?error,
            "failed to access Android WebView for status bar color"
        );
    }
}

#[cfg(not(target_os = "android"))]
fn sync_android_status_bar(_app: &AppHandle, _theme: AppTheme) {}

#[tauri::command]
pub async fn pick_library_dir(
    app: AppHandle,
    state: State<'_, ClientAppState>,
) -> Result<Option<String>, CommandErrorPayload> {
    if !state.runtime.capabilities().can_pick_library_dir {
        return Err(state
            .runtime
            .error_dispatcher()
            .dispatch_operation(ErrorCode::FolderPickerNotImplemented));
    }

    #[cfg(desktop)]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.dialog().file().pick_folder(move |folder| {
            let _ = tx.send(folder);
        });
        let picked = rx.await.ok().flatten();
        Ok(picked.map(|fp| match fp {
            FilePath::Path(path) => path.display().to_string(),
            FilePath::Url(url) => url.to_string(),
        }))
    }

    #[cfg(not(desktop))]
    {
        let _ = app;
        Err(state
            .runtime
            .error_dispatcher()
            .dispatch_operation(ErrorCode::FolderPickerNotImplemented))
    }
}

#[tauri::command]
pub async fn repair_local_library_root(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    path: String,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    repair_local_library_root_with_host(&app, &state, path).await
}

pub(crate) async fn repair_local_library_root_with_host<H: ReaderWindowHost>(
    host: &H,
    state: &ClientAppState,
    path: String,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let snapshot = state
        .runtime
        .repair_local_library_root(PathBuf::from(path))
        .await?;
    state
        .reader_windows
        .close_all_windows_async_with_host(host, &state.runtime)
        .await;
    Ok(snapshot)
}

#[tauri::command]
pub async fn retry_startup(
    state: State<'_, ClientAppState>,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    state.runtime.retry_startup().await
}

#[tauri::command]
pub fn exit_app(app: AppHandle, state: State<'_, ClientAppState>) {
    state
        .reader_windows
        .close_all_windows_sync(&app, &state.runtime);
    app.exit(0);
}

#[tauri::command]
pub fn trigger_long_press_haptic(app: AppHandle) {
    perform_android_long_press_haptic(&app);
}

#[cfg(target_os = "android")]
fn perform_android_long_press_haptic(app: &AppHandle) {
    use jni::objects::JValue;

    // android.view.HapticFeedbackConstants.LONG_PRESS = 0
    // android.view.HapticFeedbackConstants.FLAG_IGNORE_VIEW_SETTING = 1
    const HAPTIC_FEEDBACK_LONG_PRESS: jni::sys::jint = 0;
    const HAPTIC_FEEDBACK_FLAG_IGNORE_VIEW_SETTING: jni::sys::jint = 1;

    let Some(webview) = app.get_webview_window("main") else {
        return;
    };

    if let Err(error) = webview.with_webview(move |webview| {
        webview.jni_handle().exec(move |env, activity, _| {
            let result = (|| {
                let window = env
                    .call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?
                    .l()?;
                if window.is_null() {
                    return Ok::<(), jni::errors::Error>(());
                }
                let decor_view = env
                    .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])?
                    .l()?;
                if decor_view.is_null() {
                    return Ok::<(), jni::errors::Error>(());
                }
                let _ = env
                    .call_method(
                        &decor_view,
                        "performHapticFeedback",
                        "(II)Z",
                        &[
                            JValue::Int(HAPTIC_FEEDBACK_LONG_PRESS),
                            JValue::Int(HAPTIC_FEEDBACK_FLAG_IGNORE_VIEW_SETTING),
                        ],
                    )?
                    .z()?;
                Ok::<(), jni::errors::Error>(())
            })();

            if let Err(error) = result {
                tracing::warn!(?error, "failed to trigger Android long-press haptic feedback");
                let _ = env.exception_clear();
            }
        });
    }) {
        tracing::warn!(
            ?error,
            "failed to access Android WebView for long-press haptic feedback"
        );
    }
}

#[cfg(not(target_os = "android"))]
fn perform_android_long_press_haptic(_app: &AppHandle) {}

// -----------------------------------------------------------------------------
// Reactive Library Session & Bookshelf/Trash Write Commands
// -----------------------------------------------------------------------------

#[tauri::command]
pub async fn library_session_connect(
    window: tauri::WebviewWindow,
    state: State<'_, ClientAppState>,
    channel: tauri::ipc::Channel<SharedWireFrame>,
) -> Result<(), CommandErrorPayload> {
    state
        .runtime
        .connect_library_session(window.label(), channel)
        .await
}

#[tauri::command]
pub async fn library_subscribe(
    window: tauri::WebviewWindow,
    state: State<'_, ClientAppState>,
    region: WireLibraryRegion,
) -> Result<(), CommandErrorPayload> {
    state
        .runtime
        .subscribe_library_region(window.label(), region)
        .await
}

#[tauri::command]
pub async fn library_unsubscribe(
    window: tauri::WebviewWindow,
    state: State<'_, ClientAppState>,
    region: WireLibraryRegion,
) -> Result<(), CommandErrorPayload> {
    state
        .runtime
        .unsubscribe_library_region(window.label(), region)
        .await
}

#[tauri::command]
pub async fn book_rename(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    title: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookInvalidId)?;
    let book_id = parse_uuid_id(&state, &id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state.runtime.rename_book_with_cmd(cmd_id, book_id, title).await
}

#[tauri::command]
pub async fn books_archive(
    state: State<'_, ClientAppState>,
    command_id: String,
    ids: Vec<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookInvalidId)?;
    let book_ids = parse_uuid_ids(&state, ids, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state
        .runtime
        .archive_books_with_cmd(cmd_id, book_ids, true)
        .await
}

#[tauri::command]
pub async fn archived_books_restore(
    state: State<'_, ClientAppState>,
    command_id: String,
    ids: Vec<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookInvalidId)?;
    let book_ids = parse_uuid_ids(&state, ids, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state
        .runtime
        .archive_books_with_cmd(cmd_id, book_ids, false)
        .await
}

#[tauri::command]
pub async fn archived_books_purge(
    state: State<'_, ClientAppState>,
    command_id: String,
    ids: Vec<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookInvalidId)?;
    let book_ids = parse_uuid_ids(&state, ids, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state.runtime.purge_books_with_cmd(cmd_id, book_ids).await
}

#[tauri::command]
pub async fn book_navigation(
    state: State<'_, ClientAppState>,
    id: String,
) -> Result<BookNavigationOutput, CommandErrorPayload> {
    state.runtime.get_book_navigation(id).await
}

#[tauri::command]
pub async fn book_metadata_edit(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    patch: DirtyBookMetadataPatchDto,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookInvalidId)?;
    let book_id = parse_uuid_id(&state, &id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state
        .runtime
        .edit_book_metadata_patch(cmd_id, book_id, patch)
        .await
}

// -----------------------------------------------------------------------------
// Bookmarks & Highlights IPC Commands
// -----------------------------------------------------------------------------

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn book_bookmark_add(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    book_id: String,
    locator: BookmarkLocatorDto,
    progression: Option<f64>,
    label: Option<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookmarkInvalidId)?;
    let bookmark_id =
        parse_uuid_id(&state, &id, ErrorCode::BookmarkInvalidId, BookmarkId::from_uuid)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state
        .runtime
        .add_bookmark_with_cmd(cmd_id, bookmark_id, book_id, locator, progression, label)
        .await
}

#[tauri::command]
pub async fn book_bookmark_label_change(
    state: State<'_, ClientAppState>,
    command_id: String,
    book_id: String,
    bookmark_id: String,
    label: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookmarkInvalidId)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    let bookmark_id = parse_uuid_id(
        &state,
        &bookmark_id,
        ErrorCode::BookmarkInvalidId,
        BookmarkId::from_uuid,
    )?;
    state
        .runtime
        .update_bookmark_label_with_cmd(cmd_id, book_id, bookmark_id, Some(label))
        .await
}

#[tauri::command]
pub async fn book_bookmark_label_clear(
    state: State<'_, ClientAppState>,
    command_id: String,
    book_id: String,
    bookmark_id: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookmarkInvalidId)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    let bookmark_id = parse_uuid_id(
        &state,
        &bookmark_id,
        ErrorCode::BookmarkInvalidId,
        BookmarkId::from_uuid,
    )?;
    state
        .runtime
        .update_bookmark_label_with_cmd(cmd_id, book_id, bookmark_id, None)
        .await
}

#[tauri::command]
pub async fn book_bookmark_remove(
    state: State<'_, ClientAppState>,
    command_id: String,
    book_id: String,
    bookmark_id: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookmarkInvalidId)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    let bookmark_id = parse_uuid_id(
        &state,
        &bookmark_id,
        ErrorCode::BookmarkInvalidId,
        BookmarkId::from_uuid,
    )?;
    state
        .runtime
        .remove_bookmark_with_cmd(cmd_id, book_id, bookmark_id)
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn book_highlight_add(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    book_id: String,
    locator: HighlightLocatorDto,
    progression: Option<f64>,
    quote: String,
    appearance: HighlightAppearanceDto,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::HighlightInvalidId)?;
    let span_id = parse_uuid_id(&state, &id, ErrorCode::HighlightInvalidId, SpanId::from_uuid)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state
        .runtime
        .add_highlight_with_cmd(cmd_id, span_id, book_id, locator, progression, quote, appearance)
        .await
}

#[tauri::command]
pub async fn book_highlight_restyle(
    state: State<'_, ClientAppState>,
    command_id: String,
    book_id: String,
    highlight_id: String,
    appearance: HighlightAppearanceDto,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::HighlightInvalidId)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    let span_id = parse_uuid_id(
        &state,
        &highlight_id,
        ErrorCode::HighlightInvalidId,
        SpanId::from_uuid,
    )?;
    state
        .runtime
        .restyle_highlight_with_cmd(cmd_id, book_id, span_id, appearance)
        .await
}

#[tauri::command]
pub async fn book_highlight_remove(
    state: State<'_, ClientAppState>,
    command_id: String,
    book_id: String,
    highlight_id: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::HighlightInvalidId)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    let span_id = parse_uuid_id(
        &state,
        &highlight_id,
        ErrorCode::HighlightInvalidId,
        SpanId::from_uuid,
    )?;
    state
        .runtime
        .remove_highlight_with_cmd(cmd_id, book_id, span_id)
        .await
}

// -----------------------------------------------------------------------------
// EPUB Reader Binary IPC Commands
// -----------------------------------------------------------------------------

#[tauri::command]
pub async fn epub_open(
    state: State<'_, ClientAppState>,
    book_id: String,
) -> Result<OpenEpubResponseDto, CommandErrorPayload> {
    state.runtime.open_epub(book_id).await
}

#[tauri::command]
pub async fn epub_attach_or_open(
    state: State<'_, ClientAppState>,
    book_id: String,
    session_id: Option<EpubSessionId>,
) -> Result<OpenEpubResponseDto, CommandErrorPayload> {
    state.runtime.attach_or_open_epub(book_id, session_id).await
}

#[tauri::command]
pub async fn epub_read_entry(
    state: State<'_, ClientAppState>,
    session_id: EpubSessionId,
    path: String,
) -> Result<tauri::ipc::Response, CommandErrorPayload> {
    let bytes = state.runtime.read_epub_entry(session_id, &path).await?;
    Ok(tauri::ipc::Response::new(Vec::from(bytes)))
}

#[tauri::command]
pub async fn epub_close(
    state: State<'_, ClientAppState>,
    session_id: EpubSessionId,
) -> Result<(), CommandErrorPayload> {
    state.runtime.close_epub(session_id).await
}

// -----------------------------------------------------------------------------
// Pure-Local Reader Settings & Custom Font Commands
// -----------------------------------------------------------------------------

fn emit_reader_settings_snapshot(app: &AppHandle, snapshot: &ReaderSettingsSnapshotDto) {
    let _ = app.emit(crate::READER_SETTINGS_EVENT_NAME, snapshot);
}

#[tauri::command]
pub fn reader_get_settings(state: State<'_, ClientAppState>) -> ReaderSettingsSnapshotDto {
    state.runtime.get_reader_settings()
}

#[tauri::command]
pub fn reader_update_global_settings(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    settings: ReaderProfileDto,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    reader_update_global_settings_with_host(&app, &state, settings)
}

pub(crate) fn reader_update_global_settings_with_host<H: CommandEventHost>(
    host: &H,
    state: &ClientAppState,
    settings: ReaderProfileDto,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    let snapshot = state.runtime.update_reader_global_settings(settings)?;
    host.emit_reader_settings(&snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub fn reader_set_book_override(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    book_hash: String,
    patch: ReaderProfilePatchDto,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    reader_set_book_override_with_host(&app, &state, book_hash, patch)
}

pub(crate) fn reader_set_book_override_with_host<H: CommandEventHost>(
    host: &H,
    state: &ClientAppState,
    book_hash: String,
    patch: ReaderProfilePatchDto,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    let snapshot = state
        .runtime
        .set_reader_book_override(book_hash, patch)?;
    host.emit_reader_settings(&snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub fn reader_reset_book_override(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    book_hash: String,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    reader_reset_book_override_with_host(&app, &state, book_hash)
}

pub(crate) fn reader_reset_book_override_with_host<H: CommandEventHost>(
    host: &H,
    state: &ClientAppState,
    book_hash: String,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    let snapshot = state.runtime.reset_reader_book_override(book_hash)?;
    host.emit_reader_settings(&snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn reader_list_system_fonts(
    state: State<'_, ClientAppState>,
) -> Result<Vec<SystemFontFamilyDto>, CommandErrorPayload> {
    Ok(state.runtime.list_system_fonts().await)
}

async fn pick_font_file(app: &AppHandle) -> Option<FilePath> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dialog = app.dialog().file();

    // Avoid restrictive extension filters on Android SAF where OEM pickers may gray out .ttf/.otf.
    #[cfg(not(target_os = "android"))]
    let dialog = dialog.add_filter("Fonts (TTF, OTF)", &["ttf", "otf"]);

    dialog.pick_file(move |file| {
        let _ = tx.send(file);
    });
    rx.await.ok().flatten()
}

#[tauri::command]
pub async fn reader_pick_and_import_font(
    app: AppHandle,
    state: State<'_, ClientAppState>,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    let Some(file_path) = pick_font_file(&app).await else {
        return Ok(state.runtime.get_reader_settings());
    };

    let file_name = extract_file_name(&file_path);
    let app_for_open = app.clone();
    let (reader, expected_size) = tokio::task::spawn_blocking(move || {
        open_book_source(&app_for_open, file_path)
    })
    .await
    .map_err(|_| {
        state
            .runtime
            .error_dispatcher()
            .dispatch_operation(ErrorCode::ImportReadFailed)
    })?
    .map_err(|_| {
        state
            .runtime
            .error_dispatcher()
            .dispatch_operation(ErrorCode::ImportReadFailed)
    })?;

    let snapshot = state
        .runtime
        .import_custom_font_stream(file_name, reader, expected_size)
        .await?;
    emit_reader_settings_snapshot(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub fn reader_delete_custom_font(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    font_id: String,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    reader_delete_custom_font_with_host(&app, &state, font_id)
}

pub(crate) fn reader_delete_custom_font_with_host<H: CommandEventHost>(
    host: &H,
    state: &ClientAppState,
    font_id: String,
) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
    let snapshot = state.runtime.delete_custom_font(font_id)?;
    host.emit_reader_settings(&snapshot);
    Ok(snapshot)
}

#[tauri::command]
pub async fn reader_read_custom_font(
    state: State<'_, ClientAppState>,
    font_id: String,
) -> Result<tauri::ipc::Response, CommandErrorPayload> {
    let (bytes, _format) = state
        .runtime
        .read_custom_font(&font_id)
        .await
        .map_err(|code| state.runtime.error_dispatcher().command_only(code))?;
    Ok(tauri::ipc::Response::new(bytes))
}

// -----------------------------------------------------------------------------
// Desktop Multi-Window Reader Coordinator Commands
// -----------------------------------------------------------------------------

#[tauri::command]
pub async fn reader_open_book(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    book_id: String,
    book_hash: Option<String>,
    title: Option<String>,
    format: Option<String>,
    new_window: bool,
) -> Result<ReaderWindowSnapshotDto, CommandErrorPayload> {
    state
        .reader_windows
        .open_book(
            &app,
            &state.runtime,
            book_id,
            book_hash,
            title,
            format,
            new_window,
        )
        .await
}

#[tauri::command]
pub fn reader_get_window_snapshot(
    state: State<'_, ClientAppState>,
    window_id: String,
) -> Result<ReaderWindowSnapshotDto, CommandErrorPayload> {
    state
        .reader_windows
        .get_window_snapshot(&state.runtime, &window_id)
}

#[tauri::command]
pub fn reader_activate_tab(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    window_id: String,
    tab_id: String,
) -> Result<ReaderWindowSnapshotDto, CommandErrorPayload> {
    state
        .reader_windows
        .activate_tab(&app, &state.runtime, &window_id, &tab_id)
}

#[tauri::command]
pub fn reader_reorder_tabs(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    window_id: String,
    tab_ids: Vec<String>,
) -> Result<ReaderWindowSnapshotDto, CommandErrorPayload> {
    state
        .reader_windows
        .reorder_tabs(&app, &state.runtime, &window_id, &tab_ids)
}

#[tauri::command]
pub async fn reader_close_tab(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    window_id: String,
    tab_id: String,
) -> Result<ReaderWindowSnapshotDto, CommandErrorPayload> {
    state
        .reader_windows
        .close_tab(&app, &state.runtime, &window_id, &tab_id)
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn reader_update_tab_state(
    state: State<'_, ClientAppState>,
    window_id: String,
    tab_id: String,
    session_id: Option<EpubSessionId>,
    current_locator: Option<NavigationLocatorDto>,
    fraction: Option<f64>,
    translation_mode: Option<String>,
    target_language: Option<String>,
) {
    state.reader_windows.update_tab_state(
        &state.runtime,
        &window_id,
        &tab_id,
        TabStateUpdate {
            session_id,
            current_locator,
            fraction,
            translation_mode,
            target_language,
        },
    );
}

#[tauri::command]
pub fn reader_report_tab_strip_metrics(
    state: State<'_, ClientAppState>,
    window_id: String,
    height_px: f64,
    drag_width_px: f64,
) {
    state
        .reader_windows
        .report_tab_strip_metrics(&window_id, height_px, drag_width_px);
}

#[tauri::command]
pub fn reader_move_tab_to_window(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    source_window_id: String,
    tab_id: String,
    target_window_id: String,
    target_index: Option<usize>,
) -> Result<ReaderWindowSnapshotDto, CommandErrorPayload> {
    state.reader_windows.move_tab_to_window(
        &app,
        &state.runtime,
        &source_window_id,
        &tab_id,
        &target_window_id,
        target_index,
    )
}

#[tauri::command]
pub async fn reader_tear_off_tab(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    source_window_id: String,
    tab_id: String,
    screen_x: Option<f64>,
    screen_y: Option<f64>,
) -> Result<ReaderWindowSnapshotDto, CommandErrorPayload> {
    state.reader_windows.tear_off_tab(
        &app,
        &state.runtime,
        &source_window_id,
        &tab_id,
        screen_x,
        screen_y,
    )
}

#[tauri::command]
pub fn reader_drag_start(
    state: State<'_, ClientAppState>,
    window_id: String,
    tab_id: String,
) {
    state.reader_windows.drag_start(&window_id, &tab_id);
}

#[tauri::command]
pub fn reader_drag_over(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    window_id: String,
    client_x: f64,
    client_y: f64,
) {
    state
        .reader_windows
        .drag_over(&app, &window_id, client_x, client_y);
}

#[tauri::command]
pub async fn reader_drag_commit(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    window_id: String,
    client_x: f64,
    client_y: f64,
) -> Result<(), CommandErrorPayload> {
    state
        .reader_windows
        .drag_commit(&app, &state.runtime, &window_id, client_x, client_y)
}

#[tauri::command]
pub fn reader_drag_cancel(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    window_id: String,
) {
    state.reader_windows.drag_cancel(&app, &window_id);
}

// -----------------------------------------------------------------------------
// Tag Tree & Book-Tag Binding Write Commands
// -----------------------------------------------------------------------------

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn tag_define(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    name: String,
    parent_id: Option<String>,
    color: String,
    value_rule: TagValueRuleDto,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::TagInvalidId)?;
    let tag_id = parse_uuid_id(&state, &id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    let parent_id = parse_opt_uuid_id(&state, parent_id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    state
        .runtime
        .define_tag_with_cmd(cmd_id, tag_id, name, parent_id, color, value_rule)
        .await
}

#[tauri::command]
pub async fn tag_rename(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    name: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::TagInvalidId)?;
    let tag_id = parse_uuid_id(&state, &id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    state.runtime.rename_tag_with_cmd(cmd_id, tag_id, name).await
}

#[tauri::command]
pub async fn tag_recolor(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    color: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::TagInvalidId)?;
    let tag_id = parse_uuid_id(&state, &id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    state
        .runtime
        .recolor_tag_with_cmd(cmd_id, tag_id, color)
        .await
}

#[tauri::command]
pub async fn tag_move(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    parent_id: Option<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::TagInvalidId)?;
    let tag_id = parse_uuid_id(&state, &id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    let parent_id = parse_opt_uuid_id(&state, parent_id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    state
        .runtime
        .move_tag_with_cmd(cmd_id, tag_id, parent_id)
        .await
}

#[tauri::command]
pub async fn tag_undefine(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    strategy: UndefineTagStrategyDto,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::TagInvalidId)?;
    let tag_id = parse_uuid_id(&state, &id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    state
        .runtime
        .undefine_tag_with_cmd(cmd_id, tag_id, strategy)
        .await
}

#[tauri::command]
pub async fn book_tag_bind(
    state: State<'_, ClientAppState>,
    command_id: String,
    book_id: String,
    tag_id: String,
    value: Option<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::TagInvalidId)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    let tag_id = parse_uuid_id(&state, &tag_id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    state
        .runtime
        .bind_book_tag_with_cmd(cmd_id, book_id, tag_id, value)
        .await
}

#[tauri::command]
pub async fn book_tag_unbind(
    state: State<'_, ClientAppState>,
    command_id: String,
    book_id: String,
    tag_id: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::TagInvalidId)?;
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    let tag_id = parse_uuid_id(&state, &tag_id, ErrorCode::TagInvalidId, TagId::from_uuid)?;
    state
        .runtime
        .unbind_book_tag_with_cmd(cmd_id, book_id, tag_id)
        .await
}

// -----------------------------------------------------------------------------
// Book Group IPC Commands
// -----------------------------------------------------------------------------

#[tauri::command]
pub async fn group_create(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    name: String,
    parent_id: Option<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::GroupInvalidId)?;
    let group_id = parse_uuid_id(&state, &id, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    let parent_id =
        parse_opt_uuid_id(&state, parent_id, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    state
        .runtime
        .create_group_with_cmd(cmd_id, group_id, name, parent_id)
        .await
}

#[tauri::command]
pub async fn group_rename(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    name: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::GroupInvalidId)?;
    let group_id = parse_uuid_id(&state, &id, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    state
        .runtime
        .rename_group_with_cmd(cmd_id, group_id, name)
        .await
}

#[tauri::command]
pub async fn group_move(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
    parent_id: Option<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::GroupInvalidId)?;
    let group_id = parse_uuid_id(&state, &id, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    let parent_id =
        parse_opt_uuid_id(&state, parent_id, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    state
        .runtime
        .move_group_with_cmd(cmd_id, group_id, parent_id)
        .await
}

#[tauri::command]
pub async fn group_dissolve(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::GroupInvalidId)?;
    let group_id = parse_uuid_id(&state, &id, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    state.runtime.dissolve_group_with_cmd(cmd_id, group_id).await
}

#[tauri::command]
pub async fn group_archive(
    state: State<'_, ClientAppState>,
    command_id: String,
    id: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::GroupInvalidId)?;
    let group_id = parse_uuid_id(&state, &id, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    state
        .runtime
        .archive_group_with_cmd(cmd_id, group_id, true)
        .await
}

#[tauri::command]
pub async fn archived_groups_restore(
    state: State<'_, ClientAppState>,
    command_id: String,
    ids: Vec<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::GroupInvalidId)?;
    let group_ids = parse_uuid_ids(&state, ids, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    if group_ids.is_empty() {
        state.runtime.ensure_library_ready(&command_id)?;
        return Ok(());
    }
    for (idx, group_id) in group_ids.into_iter().enumerate() {
        let item_cmd_id = if idx == 0 {
            cmd_id
        } else {
            CommandId::from_uuid(Uuid::now_v7())
        };
        state
            .runtime
            .archive_group_with_cmd(item_cmd_id, group_id, false)
            .await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn archived_groups_purge(
    state: State<'_, ClientAppState>,
    command_id: String,
    ids: Vec<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::GroupInvalidId)?;
    let group_ids = parse_uuid_ids(&state, ids, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    state
        .runtime
        .purge_archived_groups_with_cmd(cmd_id, group_ids)
        .await
}

#[tauri::command]
pub async fn books_move_to_group(
    state: State<'_, ClientAppState>,
    command_id: String,
    book_ids: Vec<String>,
    group_id: Option<String>,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::BookInvalidId)?;
    let book_ids = parse_uuid_ids(&state, book_ids, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    let group_id =
        parse_opt_uuid_id(&state, group_id, ErrorCode::GroupInvalidId, GroupId::from_uuid)?;
    state
        .runtime
        .move_books_to_group_with_cmd(cmd_id, book_ids, group_id)
        .await
}

// -----------------------------------------------------------------------------
// Manual Merge, Conflict Inbox, Sync, Workspace & Telemetry IPC Commands
// -----------------------------------------------------------------------------

#[tauri::command]
pub async fn merge_books(
    state: State<'_, ClientAppState>,
    input: ManualMergeBooksDto,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &input.command_id, ErrorCode::BookInvalidId)?;
    state.runtime.merge_books(cmd_id, input).await
}

#[tauri::command]
pub async fn merge_groups(
    state: State<'_, ClientAppState>,
    input: ManualMergeGroupsDto,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &input.command_id, ErrorCode::GroupInvalidId)?;
    state.runtime.merge_groups(cmd_id, input).await
}

#[tauri::command]
pub async fn merge_tags(
    state: State<'_, ClientAppState>,
    input: ManualMergeTagsDto,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &input.command_id, ErrorCode::TagInvalidId)?;
    state.runtime.merge_tags(cmd_id, input).await
}

#[tauri::command]
pub async fn conflict_inbox_list(
    state: State<'_, ClientAppState>,
) -> Result<Vec<ConflictInboxItemDto>, CommandErrorPayload> {
    state.runtime.list_conflict_inbox().await
}

#[tauri::command]
pub async fn conflict_inbox_dismiss(
    state: State<'_, ClientAppState>,
    command_id: String,
    target_cmd_id: String,
) -> Result<(), CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::ConfigInvalid)?;
    let target_id = parse_uuid_id(
        &state,
        &target_cmd_id,
        ErrorCode::ConfigInvalid,
        CommandId::from_uuid,
    )?;
    state
        .runtime
        .dismiss_conflict_inbox_item(cmd_id, target_id)
        .await
}

#[tauri::command]
pub async fn sync_discover_server(
    state: State<'_, ClientAppState>,
    server_url: String,
) -> Result<ServerDiscoveryDto, CommandErrorPayload> {
    state.runtime.discover_server(server_url).await
}

#[tauri::command]
pub async fn sync_login(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    command_id: String,
    input: LoginInputDto,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::ConfigInvalid)?;
    let bootstrap = state.runtime.login_and_bind_workspace(cmd_id, input).await?;
    state
        .reader_windows
        .close_all_windows_sync(&app, &state.runtime);
    Ok(bootstrap)
}

#[tauri::command]
pub async fn sync_logout(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    command_id: String,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::ConfigInvalid)?;
    let bootstrap = state.runtime.logout_to_local_workspace(cmd_id).await?;
    state
        .reader_windows
        .close_all_windows_sync(&app, &state.runtime);
    Ok(bootstrap)
}

#[tauri::command]
pub async fn sync_switch_workspace(
    app: AppHandle,
    state: State<'_, ClientAppState>,
    command_id: String,
    target: PersistedWorkspaceSelection,
) -> Result<BootstrapStateDto, CommandErrorPayload> {
    let cmd_id = parse_cmd_for_state(&state, &command_id, ErrorCode::ConfigInvalid)?;
    let bootstrap = state.runtime.switch_workspace(cmd_id, target).await?;
    state
        .reader_windows
        .close_all_windows_sync(&app, &state.runtime);
    Ok(bootstrap)
}

#[tauri::command]
pub async fn sync_trigger_now(
    state: State<'_, ClientAppState>,
) -> Result<(), CommandErrorPayload> {
    state.runtime.trigger_sync_now().await
}

#[tauri::command]
pub fn sync_get_status(state: State<'_, ClientAppState>) -> SyncStatusDto {
    state.runtime.sync_status()
}

#[tauri::command]
pub async fn reader_get_local_resume(
    state: State<'_, ClientAppState>,
    book_id: String,
) -> Result<Option<BookLatestPositionDto>, CommandErrorPayload> {
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state.runtime.get_local_book_resume(book_id).await
}

#[tauri::command]
pub async fn reader_query_cross_device_progress(
    state: State<'_, ClientAppState>,
    book_id: String,
) -> Result<Option<CrossDeviceProgressPromptDto>, CommandErrorPayload> {
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state.runtime.query_cross_device_progress(book_id).await
}

#[tauri::command]
pub async fn reader_record_telemetry(
    state: State<'_, ClientAppState>,
    input: TelemetryEventInputDto,
) -> Result<(), CommandErrorPayload> {
    state.runtime.record_telemetry_event(input).await
}

#[tauri::command]
pub async fn reader_flush_book_close(
    state: State<'_, ClientAppState>,
    book_id: String,
    tail: TelemetryEventInputDto,
) -> Result<(), CommandErrorPayload> {
    let book_id = parse_uuid_id(&state, &book_id, ErrorCode::BookInvalidId, BookId::from_uuid)?;
    state.runtime.flush_book_close_telemetry(book_id, tail).await
}

// -----------------------------------------------------------------------------
// Concurrent Local Book Import Queue Commands (Desktop Paths + SAF URIs)
// -----------------------------------------------------------------------------

#[tauri::command]
pub fn import_get_state(state: State<'_, ClientAppState>) -> ImportPanelSnapshotDto {
    state.runtime.import_snapshot()
}

#[tauri::command]
pub async fn import_pick_and_enqueue(
    app: AppHandle,
    state: State<'_, ClientAppState>,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    if !state.runtime.capabilities().can_import_books {
        return Err(state
            .runtime
            .error_dispatcher()
            .dispatch_operation(ErrorCode::ImportNotSupportedOnPlatform));
    }

    let operation_id = Uuid::new_v4().to_string();
    state.runtime.ensure_library_ready(&operation_id)?;

    let Some(selected_files) = pick_book_files(&app).await.filter(|list| !list.is_empty()) else {
        return Ok(state.runtime.import_snapshot());
    };

    let items: Vec<EnqueueImportItem> = selected_files
        .into_iter()
        .map(|file_path| {
            let file_name = extract_file_name(&file_path);
            match file_path {
                FilePath::Path(path) => {
                    let total_bytes = std::fs::metadata(&path).ok().map(|meta| meta.len());
                    EnqueueImportItem {
                        file_name,
                        total_bytes,
                        locator: ImportSourceLocator::Path(path),
                    }
                }
                FilePath::Url(url) => EnqueueImportItem {
                    file_name,
                    total_bytes: None,
                    locator: ImportSourceLocator::Uri(url.to_string()),
                },
            }
        })
        .collect();

    state.runtime.import_enqueue(items).await
}

#[tauri::command]
pub async fn import_enqueue_paths(
    state: State<'_, ClientAppState>,
    paths: Vec<String>,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    let path_bufs = paths.into_iter().map(PathBuf::from).collect();
    state.runtime.import_enqueue_paths(path_bufs).await
}

#[tauri::command]
pub async fn import_retry_task(
    state: State<'_, ClientAppState>,
    task_id: u64,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    state.runtime.import_retry_task(task_id).await
}

#[tauri::command]
pub async fn import_cancel_task(
    state: State<'_, ClientAppState>,
    task_id: u64,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    Ok(state.runtime.import_cancel_task(task_id).await)
}

#[tauri::command]
pub async fn import_cancel_all(
    state: State<'_, ClientAppState>,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    Ok(state.runtime.import_cancel_all().await)
}

#[tauri::command]
pub async fn import_dismiss_task(
    state: State<'_, ClientAppState>,
    task_id: u64,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    Ok(state.runtime.import_dismiss_task(task_id).await)
}

#[tauri::command]
pub async fn import_dismiss_errors(
    state: State<'_, ClientAppState>,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    Ok(state.runtime.import_dismiss_failed().await)
}

#[tauri::command]
pub async fn import_set_concurrency(
    state: State<'_, ClientAppState>,
    concurrency: usize,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    state.runtime.set_import_concurrency(concurrency).await
}

#[tauri::command]
pub async fn import_clear_completed(
    state: State<'_, ClientAppState>,
) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
    Ok(state.runtime.import_clear_completed().await)
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn has_unsafe_external_url_char(value: &str) -> bool {
    value.chars().any(|ch| {
        ch.is_control()
            || ch.is_whitespace()
            || is_bidi_control(ch)
            || matches!(ch, '"' | '<' | '>' | '`' | '\\')
    })
}

fn decode_percent_strict_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%' {
            let hi = hex_val(*bytes.get(i + 1)?)?;
            let lo = hex_val(*bytes.get(i + 2)?)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(byte);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded
        .chars()
        .any(|ch| ch == '\0' || ch.is_control() || is_bidi_control(ch))
    {
        return None;
    }
    Some(decoded)
}

fn is_valid_mailto_recipients(raw_recipients: &str) -> bool {
    let Some(decoded) = decode_percent_strict_utf8(raw_recipients) else {
        return false;
    };
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.split(',').all(|raw_addr| {
        let addr = raw_addr.trim();
        let Some(at) = addr.find('@') else {
            return false;
        };
        !addr.is_empty()
            && at > 0
            && addr.rfind('@') == Some(at)
            && at + 1 < addr.len()
            && !addr.chars().any(|ch| {
                ch.is_whitespace()
                    || ch.is_control()
                    || is_bidi_control(ch)
                    || matches!(ch, '/' | '\\' | '"' | '<' | '>' | '`')
            })
    })
}

pub(crate) fn validate_external_url(raw_url: &str) -> Result<url::Url, &'static str> {
    const MAX_EXTERNAL_URL_LEN: usize = 4096;
    let trimmed = raw_url.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_EXTERNAL_URL_LEN
        || has_unsafe_external_url_char(trimmed)
    {
        return Err("external URL is empty, too long, or contains unsafe characters");
    }
    if decode_percent_strict_utf8(trimmed).is_none() {
        return Err("external URL contains invalid or unsafe percent-encoded bytes");
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "invalid external URL")?;
    if parsed.as_str().len() > MAX_EXTERNAL_URL_LEN || has_unsafe_external_url_char(parsed.as_str())
    {
        return Err("external URL contains unsafe characters");
    }
    match parsed.scheme() {
        "http" | "https" => {
            if !parsed.has_host() || !parsed.username().is_empty() || parsed.password().is_some() {
                return Err("HTTP(S) external URL must include a host without credentials");
            }
            if parsed.port() == Some(0) {
                return Err("HTTP(S) external URL port must be non-zero");
            }
            Ok(parsed)
        }
        "mailto" => {
            if !parsed.cannot_be_a_base() || !is_valid_mailto_recipients(parsed.path()) {
                return Err("mailto external URL must include a valid recipient");
            }
            Ok(parsed)
        }
        _ => Err("unsupported external URL scheme"),
    }
}

#[cfg(target_os = "linux")]
fn spawn_and_check_external_launcher(mut cmd: std::process::Command) -> io::Result<()> {
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // Always wait on the child in a background thread so no <defunct> zombie persists.
        let _ = tx.send(child.wait());
    });

    match rx.recv_timeout(std::time::Duration::from_millis(1500)) {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(io::Error::other(format!(
            "external URL launcher exited with status {status}"
        ))),
        Ok(Err(err)) => Err(err),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(()),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(io::Error::other(
            "external URL launcher monitor exited unexpectedly",
        )),
    }
}

#[cfg(target_os = "windows")]
fn open_external_url_windows(url: &str) -> io::Result<()> {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr};

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    let operation: Vec<u16> = OsStr::new("open").encode_wide().chain(Some(0)).collect();
    let target: Vec<u16> = OsStr::new(url).encode_wide().chain(Some(0)).collect();
    // SW_SHOWNORMAL = 1; ShellExecuteW returns > 32 on success.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            1,
        )
    };
    if result > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "ShellExecuteW failed with code {result}"
        )))
    }
}

#[tauri::command]
pub async fn reader_open_external_url(
    state: State<'_, ClientAppState>,
    url: String,
) -> Result<(), CommandErrorPayload> {
    let parsed = validate_external_url(&url).map_err(|_| {
        state
            .runtime
            .error_dispatcher()
            .command_only(ErrorCode::CommonInternalServerError)
    })?;
    let target = parsed.as_str().to_owned();

    let launch_result = tauri::async_runtime::spawn_blocking(move || -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            let mut cmd = std::process::Command::new("xdg-open");
            cmd.arg(&target);
            spawn_and_check_external_launcher(cmd)
        }

        #[cfg(target_os = "windows")]
        {
            open_external_url_windows(&target)
        }

        #[cfg(target_os = "android")]
        {
            let _ = target;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Android uses ShiroReaderAndroidBridge.openExternalUrl",
            ))
        }

        #[cfg(not(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "android"
        )))]
        {
            let _ = target;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "external browser launch unsupported on this target",
            ))
        }
    })
    .await;

    match launch_result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) | Err(_) => Err(state
            .runtime
            .error_dispatcher()
            .command_only(ErrorCode::CommonInternalServerError)),
    }
}

pub(crate) type OpenedBookSource = (Box<dyn AsyncRead + Unpin + Send>, Option<u64>);

pub(crate) fn open_book_source(
    app: &AppHandle,
    file_path: FilePath,
) -> io::Result<OpenedBookSource> {
    let mut options = OpenOptions::new();
    options.read(true);
    let file = app.fs().open(file_path, options)?;
    opened_book_source_from_std_file(file)
}

pub(crate) fn opened_book_source_from_std_file(file: std::fs::File) -> io::Result<OpenedBookSource> {
    let metadata = file.metadata()?;

    #[cfg(target_os = "android")]
    {
        use std::os::unix::fs::FileTypeExt;

        if metadata.file_type().is_fifo() {
            let pipe = tokio::net::unix::pipe::Receiver::from_file(file)?;
            return Ok((Box::new(pipe), None));
        }
    }

    let bytes = Some(metadata.len()).filter(|&len| len > 0);
    Ok((Box::new(tokio::fs::File::from_std(file)), bytes))
}

async fn pick_book_files(app: &AppHandle) -> Option<Vec<FilePath>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dialog = app.dialog().file();

    // Avoid restrictive extension filters on Android SAF where OEM pickers may disable .epub.
    #[cfg(not(target_os = "android"))]
    let dialog = dialog.add_filter("E-Books (PDF, EPUB)", &["pdf", "epub"]);

    dialog.pick_files(move |files| {
        let _ = tx.send(files);
    });
    rx.await.ok().flatten()
}

pub(crate) fn extract_file_name(file_path: &FilePath) -> String {
    match file_path {
        FilePath::Path(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "book".to_owned()),
        FilePath::Url(url) => extract_file_name_from_uri(url.as_str()),
    }
}

pub(crate) fn extract_file_name_from_uri(raw_uri: &str) -> String {
    if let Some((_, query_and_frag)) = raw_uri.split_once('?') {
        let query = query_and_frag.split('#').next().unwrap_or(query_and_frag);
        for pair in query.split('&') {
            if let Some((key, value)) = pair.split_once('=')
                && matches!(
                    key.to_ascii_lowercase().as_str(),
                    "displayname" | "display_name" | "filename" | "name"
                )
            {
                let decoded = percent_decode_utf8(value);
                if let Some(candidate) = decoded
                    .rsplit(['/', '\\', ':'])
                    .find(|part| !part.trim().is_empty())
                {
                    return candidate.to_owned();
                }
            }
        }
    }

    let without_query = raw_uri.split(['?', '#']).next().unwrap_or(raw_uri);
    let last_segment = without_query.rsplit('/').next().unwrap_or(without_query);
    let decoded = percent_decode_utf8(last_segment);
    decoded
        .rsplit(['/', '\\', ':'])
        .find(|part| !part.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "book".to_owned())
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b'%'
            && let (Some(&hi_byte), Some(&lo_byte)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(hi), Some(lo)) = (hex_val(hi_byte), hex_val(lo_byte))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(byte);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{extract_file_name_from_uri, validate_external_url};

    #[test]
    fn validates_external_url_schemes_and_rejects_unsafe_inputs() {
        assert!(validate_external_url("https://example.com/docs?q=1#top").is_ok());
        assert!(validate_external_url("http://example.org").is_ok());
        assert!(validate_external_url("mailto:reader@example.com").is_ok());
        assert!(
            validate_external_url("mailto:reader@example.com?subject=Hello%20World").is_ok()
        );

        assert!(validate_external_url("").is_err());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("file:///etc/passwd").is_err());
        assert!(validate_external_url("data:text/html,<script>1</script>").is_err());
        assert!(validate_external_url("https://").is_err());
        assert!(validate_external_url("mailto:").is_err());
        assert!(validate_external_url("https://example.com/\nfoo").is_err());
        assert!(validate_external_url("https://example.com/\u{202E}evil").is_err());
        assert!(validate_external_url("mailto:a@b.com\" /a \"\\\\attacker\\share\\payload").is_err());
        assert!(validate_external_url("mailto:a@b.com /arg").is_err());
        assert!(validate_external_url("mailto:a@b.com<script>").is_err());
        assert!(validate_external_url("mailto:a@b.com`cmd`").is_err());
        assert!(validate_external_url("mailto:a@b.com\u{202E}").is_err());
        assert!(validate_external_url(&format!("https://example.com/{}", "a".repeat(4100))).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn external_launcher_reaps_child_and_reports_nonzero_exit() {
        let mut ok_cmd = std::process::Command::new("sh");
        ok_cmd.args(["-c", "exit 0"]);
        assert!(super::spawn_and_check_external_launcher(ok_cmd).is_ok());

        let mut fail_cmd = std::process::Command::new("sh");
        fail_cmd.args(["-c", "exit 3"]);
        assert!(super::spawn_and_check_external_launcher(fail_cmd).is_err());
    }

    #[test]
    fn extracts_file_names_from_android_saf_and_utf8_uris() {
        assert_eq!(
            extract_file_name_from_uri(
                "content://com.android.externalstorage.documents/document/primary%3ADownload%2Fsmoke_pattern.pdf"
            ),
            "smoke_pattern.pdf"
        );
        assert_eq!(
            extract_file_name_from_uri(
                "content://com.android.providers.downloads.documents/document/msf%3A100001"
            ),
            "100001"
        );
        assert_eq!(
            extract_file_name_from_uri(
                "content://com.android.providers.downloads.documents/document/msf%3A100001?displayName=My%20Novel.epub"
            ),
            "My Novel.epub"
        );
        assert_eq!(
            extract_file_name_from_uri(
                "content://example/document/primary%3A%E4%B8%AD%E6%96%87%20Book.epub"
            ),
            "中文 Book.epub"
        );
    }

    #[test]
    fn external_url_rejects_authority_spoofing_percent_control_injection_and_malformed_mailto() {
        for blocked in [
            "https://trusted.com@evil.example/login",
            "https://user:pass@evil.example/",
            "https://example.com:0/",
            "https://example.com/%00",
            "https://example.com/%0d%0aSet-Cookie:x",
            "https://example.com/%E2%80%AEevil",
            "https://example.com/%C0%AFetc",
            "mailto:#fragment",
            "mailto:?subject=only",
            "mailto://evil.example/path",
            "mailto:not-an-email",
            "mailto:victim@example.com%0D%0Abcc:attacker@evil.example",
        ] {
            assert!(
                validate_external_url(blocked).is_err(),
                "expected validate_external_url to reject {blocked}"
            );
        }
    }

    #[tokio::test]
    async fn open_book_source_filters_zero_byte_lengths_and_streams_non_empty_files() {
        use std::fs;
        use tokio::io::AsyncReadExt;

        let tmp = tempfile::tempdir().unwrap();
        let empty_path = tmp.path().join("empty.epub");
        let non_empty_path = tmp.path().join("payload.epub");
        fs::write(&empty_path, b"").unwrap();
        fs::write(&non_empty_path, b"hello-shiro-bytes").unwrap();

        let (mut empty_reader, empty_len) =
            super::opened_book_source_from_std_file(fs::File::open(&empty_path).unwrap()).unwrap();
        assert_eq!(
            empty_len, None,
            "zero-byte length must be filtered to None"
        );
        let mut empty_buf = Vec::new();
        empty_reader.read_to_end(&mut empty_buf).await.unwrap();
        assert!(empty_buf.is_empty());

        let (mut reader, reported_len) =
            super::opened_book_source_from_std_file(fs::File::open(&non_empty_path).unwrap())
                .unwrap();
        assert_eq!(reported_len, Some(17));
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).await.unwrap();
        assert_eq!(buf, b"hello-shiro-bytes");
    }

    mod coordinator_and_command_side_effects {
        use std::{
            collections::HashMap,
            fs,
            io::Cursor,
            sync::{Arc, Mutex},
        };

        use shiro_domain::{BookId, CommandId, GroupId};
        use shiro_error_catalog::{AppLocale, CommandErrorPayload, ErrorCode};
        use uuid::Uuid;

        use crate::{
            ClientAppState,
            commands::{
                CommandEventHost, parse_command_id, reader_delete_custom_font_with_host,
                reader_reset_book_override_with_host, reader_set_book_override_with_host,
                reader_update_global_settings_with_host, repair_local_library_root_with_host,
                update_settings_with_host,
            },
            dto::{StartupPhase, UpdateSettingsRequest},
            error_sink::NoopErrorSink,
            reader_config::{
                ReaderProfilePatchDto, ReaderSettingsSnapshotDto, ReaderSurfacePreset,
                ReaderTypographyPatchDto,
            },
            reader_windows::{
                ReaderWindowCoordinator, ReaderWindowHost, ReaderWindowSnapshotDto,
                TabDropPreviewEventDto, TabStateUpdate, WindowHitRect,
            },
            runtime::ClientRuntime,
            test_support::{
                TTF_MAGIC, ZipMethod, build_minimal_epub, desktop_caps, minimal_sfnt,
                smoke_cover_epub, smoke_pattern_pdf,
            },
        };

        type CreateHook = Box<dyn FnOnce(&ReaderWindowCoordinator) + Send>;

        #[derive(Default)]
        struct FakeWindowHost {
            open_labels: Mutex<HashMap<String, (f64, f64, f64)>>,
            closed_labels: Mutex<Vec<String>>,
            window_states: Mutex<Vec<(String, ReaderWindowSnapshotDto)>>,
            drop_previews: Mutex<Vec<(String, TabDropPreviewEventDto)>>,
            reader_settings: Mutex<Vec<ReaderSettingsSnapshotDto>>,
            next_create_hook: Mutex<Option<CreateHook>>,
        }

        impl FakeWindowHost {
            fn set_window_geometry(&self, label: &str, x: f64, y: f64, width: f64) {
                self.open_labels
                    .lock()
                    .unwrap()
                    .insert(label.to_owned(), (x, y, width));
            }

            fn closed_labels(&self) -> Vec<String> {
                self.closed_labels.lock().unwrap().clone()
            }

            fn window_states(&self) -> Vec<(String, ReaderWindowSnapshotDto)> {
                self.window_states.lock().unwrap().clone()
            }

            fn drop_previews(&self) -> Vec<(String, TabDropPreviewEventDto)> {
                self.drop_previews.lock().unwrap().clone()
            }

            fn reader_settings(&self) -> Vec<ReaderSettingsSnapshotDto> {
                self.reader_settings.lock().unwrap().clone()
            }

            fn clear_events(&self) {
                self.window_states.lock().unwrap().clear();
                self.drop_previews.lock().unwrap().clear();
                self.reader_settings.lock().unwrap().clear();
            }

            fn arm_create_hook<F>(&self, hook: F)
            where
                F: FnOnce(&ReaderWindowCoordinator) + Send + 'static,
            {
                *self.next_create_hook.lock().unwrap() = Some(Box::new(hook));
            }
        }

        impl ReaderWindowHost for FakeWindowHost {
            fn emit_window_state(&self, window_label: &str, snapshot: &ReaderWindowSnapshotDto) {
                self.window_states
                    .lock()
                    .unwrap()
                    .push((window_label.to_owned(), snapshot.clone()));
            }

            fn emit_drop_preview(&self, window_label: &str, preview: TabDropPreviewEventDto) {
                self.drop_previews
                    .lock()
                    .unwrap()
                    .push((window_label.to_owned(), preview));
            }

            fn focus_existing_window(
                &self,
                window_label: &str,
                _title: &str,
                _position_phys: Option<(i32, i32)>,
            ) -> bool {
                self.open_labels.lock().unwrap().contains_key(window_label)
            }

            fn create_new_window(
                &self,
                coordinator: &ReaderWindowCoordinator,
                _runtime: &ClientRuntime,
                _window_id: &str,
                window_label: &str,
                _title: &str,
                _position_phys: Option<(i32, i32)>,
            ) -> Result<(), CommandErrorPayload> {
                self.open_labels
                    .lock()
                    .unwrap()
                    .insert(window_label.to_owned(), (0.0, 0.0, 1120.0));
                if let Some(hook) = self.next_create_hook.lock().unwrap().take() {
                    hook(coordinator);
                }
                Ok(())
            }

            fn close_window_labels(&self, labels: &[String]) {
                let mut open = self.open_labels.lock().unwrap();
                let mut closed = self.closed_labels.lock().unwrap();
                for label in labels {
                    open.remove(label);
                    closed.push(label.clone());
                }
            }

            fn set_window_title(&self, _window_label: &str, _title: &str) {}

            fn focus_and_title_window(&self, _window_label: &str, _title: Option<&str>) {}

            fn move_single_tab_window(
                &self,
                _window_label: &str,
                _screen_x: Option<f64>,
                _screen_y: Option<f64>,
                _fallback_scale: f64,
            ) {
            }

            fn window_scale_factor(&self, _window_label: &str) -> Option<f64> {
                Some(1.0)
            }

            fn collect_window_hit_rects(
                &self,
                window_labels: &[(String, String)],
            ) -> HashMap<String, WindowHitRect> {
                let open = self.open_labels.lock().unwrap();
                let mut rects = HashMap::new();
                for (wid, label) in window_labels {
                    if let Some(&(x, y, width)) = open.get(label) {
                        rects.insert(
                            wid.clone(),
                            WindowHitRect {
                                inner_x: x,
                                inner_y: y,
                                inner_width: width,
                                scale_factor: 1.0,
                                is_minimized: false,
                            },
                        );
                    }
                }
                rects
            }

            fn client_to_physical(
                &self,
                source_label: &str,
                client_x: f64,
                client_y: f64,
            ) -> Option<(f64, f64)> {
                let &(x, y, _) = self.open_labels.lock().unwrap().get(source_label)?;
                Some((x + client_x, y + client_y))
            }
        }

        impl CommandEventHost for FakeWindowHost {
            fn emit_reader_settings(&self, snapshot: &ReaderSettingsSnapshotDto) {
                self.reader_settings.lock().unwrap().push(snapshot.clone());
            }
        }

        fn state_with_hit_test(runtime: Arc<ClientRuntime>) -> ClientAppState {
            ClientAppState {
                runtime,
                reader_windows: Arc::new(ReaderWindowCoordinator::with_hit_test_support(true)),
            }
        }

        #[tokio::test]
        async fn open_book_metadata_fallback_non_epub_3103_rejection_and_reset_generation_rollback()
        {
            let tmp = tempfile::tempdir().unwrap();
            let runtime = ClientRuntime::initialize(
                tmp.path().join("config"),
                desktop_caps(tmp.path().join("library")),
                AppLocale::En,
                None,
                Arc::new(NoopErrorSink),
            )
            .await;
            let state = state_with_hit_test(runtime);
            let host = FakeWindowHost::default();

            let epub = state
                .runtime
                .import_stream(
                    "op-epub",
                    "Fallback Title.epub",
                    Cursor::new(smoke_cover_epub()),
                    None,
                    None,
                )
                .await
                .unwrap();
            let pdf = state
                .runtime
                .import_stream(
                    "op-pdf",
                    "Unsupported.pdf",
                    Cursor::new(smoke_pattern_pdf()),
                    None,
                    None,
                )
                .await
                .unwrap();

            // 1. Missing book_id during metadata fallback returns BookNotFound.
            let missing_err = state
                .reader_windows
                .open_book_with_host(
                    &host,
                    &state.runtime,
                    "00000000-0000-0000-0000-000000000000".to_owned(),
                    None,
                    None,
                    None,
                    false,
                )
                .await
                .unwrap_err();
            assert_eq!(missing_err.code, ErrorCode::BookNotFound.code());

            // 2. Non-EPUB book is rejected with 3103 (ReaderUnsupportedFormat) both via fallback and explicit format.
            let pdf_fallback_err = state
                .reader_windows
                .open_book_with_host(
                    &host,
                    &state.runtime,
                    pdf.id.clone(),
                    None,
                    None,
                    None,
                    false,
                )
                .await
                .unwrap_err();
            assert_eq!(pdf_fallback_err.code, 3103);
            assert_eq!(
                pdf_fallback_err.code,
                ErrorCode::ReaderUnsupportedFormat.code()
            );

            let pdf_explicit_err = state
                .reader_windows
                .open_book_with_host(
                    &host,
                    &state.runtime,
                    pdf.id,
                    Some(pdf.file_hash),
                    Some(pdf.title),
                    Some("PDF".to_owned()),
                    true,
                )
                .await
                .unwrap_err();
            assert_eq!(pdf_explicit_err.code, 3103);

            // 3. Archived book returns 2006 (BookNotFound) in reader_open_book, and metadata fallback resolves
            //    book_hash, title, and "EPUB" via O(1) get_book_file_descriptor and emits shiro://reader-window-state.
            {
                let epub_id = BookId::from_uuid(Uuid::parse_str(&epub.id).unwrap());
                state
                    .runtime
                    .archive_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![epub_id], true)
                    .await
                    .unwrap();
                let archived_open_err = state
                    .reader_windows
                    .open_book_with_host(&host, &state.runtime, epub.id.clone(), None, None, None, false)
                    .await
                    .unwrap_err();
                assert_eq!(archived_open_err.code, ErrorCode::BookNotFound.code());
                state
                    .runtime
                    .archive_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![epub_id], false)
                    .await
                    .unwrap();
                host.clear_events();
            }

            let opened = state
                .reader_windows
                .open_book_with_host(
                    &host,
                    &state.runtime,
                    epub.id.clone(),
                    None,
                    None,
                    None,
                    false,
                )
                .await
                .unwrap();
            assert_eq!(opened.tabs.len(), 1);
            assert_eq!(opened.tabs[0].book_hash, epub.file_hash);
            assert_eq!(opened.tabs[0].title, epub.title);
            assert_eq!(opened.tabs[0].format, "EPUB");
            assert_eq!(host.window_states().len(), 1);
            assert_eq!(host.window_states()[0].0, opened.window_label);

            // 4. Concurrent reset_generation advance during create_new_window rolls back open_book and tear_off_tab.
            let epub2_bytes =
                build_minimal_epub("uid-2", "Second EPUB", ZipMethod::Deflated, None);
            let epub2 = state
                .runtime
                .import_stream("op-epub2", "Second.epub", Cursor::new(epub2_bytes), None, None)
                .await
                .unwrap();

            let runtime_for_hook = Arc::clone(&state.runtime);
            host.arm_create_hook(move |coord| {
                let dummy = FakeWindowHost::default();
                coord.close_all_windows_sync_with_host(&dummy, &runtime_for_hook);
            });
            let race_err = state
                .reader_windows
                .open_book_with_host(
                    &host,
                    &state.runtime,
                    epub2.id.clone(),
                    None,
                    None,
                    None,
                    true,
                )
                .await
                .unwrap_err();
            assert_eq!(race_err.code, ErrorCode::RuntimeNotReady.code());
            assert!(
                !host.closed_labels().is_empty(),
                "rolled-back OS window label must be closed"
            );

            // Re-open two tabs in one window and trigger reset_generation mid-tear_off_tab.
            let w1 = state
                .reader_windows
                .open_book_with_host(&host, &state.runtime, epub.id, None, None, None, true)
                .await
                .unwrap();
            state.reader_windows.on_window_focused(&w1.window_label);
            let w1_two = state
                .reader_windows
                .open_book_with_host(&host, &state.runtime, epub2.id, None, None, None, false)
                .await
                .unwrap();
            assert_eq!(w1_two.tabs.len(), 2);
            let tear_tab_id = w1_two.tabs[1].tab_id.clone();

            let runtime_for_tear = Arc::clone(&state.runtime);
            host.closed_labels.lock().unwrap().clear();
            host.arm_create_hook(move |coord| {
                let dummy = FakeWindowHost::default();
                coord.close_all_windows_sync_with_host(&dummy, &runtime_for_tear);
            });
            let tear_err = state
                .reader_windows
                .tear_off_tab_with_host(
                    &host,
                    &state.runtime,
                    &w1_two.window_id,
                    &tear_tab_id,
                    Some(200.0),
                    Some(100.0),
                )
                .unwrap_err();
            assert_eq!(
                tear_err.code,
                ErrorCode::CommonInternalServerError.code()
            );
            assert_eq!(host.closed_labels().len(), 1);
        }

        #[tokio::test]
        async fn command_evictions_close_sessions_and_broadcast_reader_events() {
            let tmp = tempfile::tempdir().unwrap();
            let runtime = ClientRuntime::initialize(
                tmp.path().join("config"),
                desktop_caps(tmp.path().join("library")),
                AppLocale::En,
                None,
                Arc::new(NoopErrorSink),
            )
            .await;
            let state = state_with_hit_test(runtime);
            let host = Arc::new(FakeWindowHost::default());
            let mut eviction_rx = state
                .runtime
                .library_scheduler()
                .subscribe_book_evictions()
                .await;
            let (evict_done_tx, mut evict_done_rx) = tokio::sync::mpsc::unbounded_channel();
            let evict_host = Arc::clone(&host);
            let evict_windows = Arc::clone(&state.reader_windows);
            let evict_runtime = Arc::clone(&state.runtime);
            let evict_task = tokio::spawn(async move {
                while let Some(notice) = eviction_rx.recv().await {
                    evict_windows
                        .evict_notice_with_host(evict_host.as_ref(), &evict_runtime, &notice)
                        .await;
                    let _ = evict_done_tx.send(());
                }
            });

            let epub1 = state
                .runtime
                .import_stream(
                    "op-b1",
                    "BookOne.epub",
                    Cursor::new(smoke_cover_epub()),
                    None,
                    None,
                )
                .await
                .unwrap();
            let epub2 = state
                .runtime
                .import_stream(
                    "op-b2",
                    "BookTwo.epub",
                    Cursor::new(build_minimal_epub(
                        "uid-b2",
                        "Book Two",
                        ZipMethod::Deflated,
                        None,
                    )),
                    None,
                    None,
                )
                .await
                .unwrap();

            // Open Window A (BookOne + BookTwo) and Window B (BookTwo) and attach live EPUB sessions.
            let win_a = state
                .reader_windows
                .open_book_with_host(
                    host.as_ref(),
                    &state.runtime,
                    epub1.id.clone(),
                    None,
                    None,
                    None,
                    true,
                )
                .await
                .unwrap();
            state.reader_windows.on_window_focused(&win_a.window_label);
            let win_a = state
                .reader_windows
                .open_book_with_host(
                    host.as_ref(),
                    &state.runtime,
                    epub2.id.clone(),
                    None,
                    None,
                    None,
                    false,
                )
                .await
                .unwrap();
            let tab_b1 = win_a.tabs[0].tab_id.clone();
            let tab_b2 = win_a.tabs[1].tab_id.clone();

            let win_b = state
                .reader_windows
                .open_book_with_host(
                    host.as_ref(),
                    &state.runtime,
                    epub2.id.clone(),
                    None,
                    None,
                    None,
                    true,
                )
                .await
                .unwrap();

            let sess1 = state
                .runtime
                .open_epub(epub1.id.clone())
                .await
                .unwrap()
                .session_id;
            let sess2 = state
                .runtime
                .open_epub(epub2.id.clone())
                .await
                .unwrap()
                .session_id;
            state.reader_windows.update_tab_state(
                &state.runtime,
                &win_a.window_id,
                &tab_b1,
                TabStateUpdate {
                    session_id: Some(sess1),
                    current_locator: None,
                    fraction: Some(0.25),
                    translation_mode: None,
                    target_language: None,
                },
            );
            state.reader_windows.update_tab_state(
                &state.runtime,
                &win_a.window_id,
                &tab_b2,
                TabStateUpdate {
                    session_id: Some(sess2),
                    current_locator: None,
                    fraction: Some(0.5),
                    translation_mode: None,
                    target_language: None,
                },
            );

            // Exercise shiro://reader-tab-drop-preview broadcast on drag_over and drag_cancel.
            host.set_window_geometry(&win_a.window_label, 0.0, 0.0, 900.0);
            host.set_window_geometry(&win_b.window_label, 1000.0, 0.0, 900.0);
            host.clear_events();
            state.reader_windows.drag_start(&win_a.window_id, &tab_b1);
            state
                .reader_windows
                .drag_over_with_host(host.as_ref(), &win_a.window_id, 1050.0, 20.0);
            let previews = host.drop_previews();
            assert_eq!(previews.len(), 1);
            assert_eq!(previews[0].0, win_b.window_label);
            assert!(previews[0].1.insert_index.is_some());
            assert_eq!(
                previews[0].1.dragging_tab_title.as_deref(),
                Some(epub1.title.as_str())
            );

            state
                .reader_windows
                .drag_cancel_with_host(host.as_ref(), &win_a.window_id);
            let after_cancel_previews = host.drop_previews();
            assert_eq!(after_cancel_previews.len(), 2);
            assert_eq!(after_cancel_previews[1].1.insert_index, None);
            assert_eq!(after_cancel_previews[1].1.dragging_tab_title, None);

            // Start another drag preview from tab_b1 onto win_b, then call archive_books:
            // scheduler eviction must evict tab_b1, close sess1, clear drop preview on win_b, and broadcast window-state!
            state.reader_windows.drag_start(&win_a.window_id, &tab_b1);
            state
                .reader_windows
                .drag_over_with_host(host.as_ref(), &win_a.window_id, 1050.0, 20.0);
            host.clear_events();

            let epub1_id = BookId::from_uuid(Uuid::parse_str(&epub1.id).unwrap());
            state
                .runtime
                .archive_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![epub1_id], true)
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), evict_done_rx.recv())
                .await
                .unwrap()
                .unwrap();

            assert_eq!(
                state
                    .runtime
                    .read_epub_entry(sess1, "mimetype")
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::ReaderSessionNotFound.code()
            );
            assert!(state.runtime.read_epub_entry(sess2, "mimetype").await.is_ok());
            assert!(
                host.drop_previews()
                    .iter()
                    .any(|(lbl, p)| lbl == &win_b.window_label && p.insert_index.is_none()),
                "evict_books must clear active drop preview"
            );
            assert!(
                host.window_states()
                    .iter()
                    .any(|(lbl, s)| lbl == &win_a.window_label && s.tabs.len() == 1),
                "evict_books must broadcast updated shiro://reader-window-state"
            );

            // Restore epub1, open it in its own window with a new session, archive it, then verify
            // purge_archived_books also triggers scheduler eviction for any remaining tab/window!
            state
                .runtime
                .archive_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![epub1_id], false)
                .await
                .unwrap();
            let win_purge = state
                .reader_windows
                .open_book_with_host(
                    host.as_ref(),
                    &state.runtime,
                    epub1.id.clone(),
                    None,
                    None,
                    None,
                    true,
                )
                .await
                .unwrap();
            let sess_purge = state
                .runtime
                .open_epub(epub1.id.clone())
                .await
                .unwrap()
                .session_id;
            state.reader_windows.update_tab_state(
                &state.runtime,
                &win_purge.window_id,
                &win_purge.tabs[0].tab_id,
                TabStateUpdate {
                    session_id: Some(sess_purge),
                    current_locator: None,
                    fraction: None,
                    translation_mode: None,
                    target_language: None,
                },
            );
            host.closed_labels.lock().unwrap().clear();
            state
                .runtime
                .archive_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![epub1_id], true)
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), evict_done_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(host.closed_labels().contains(&win_purge.window_label));
            assert_eq!(
                state
                    .runtime
                    .read_epub_entry(sess_purge, "mimetype")
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::ReaderSessionNotFound.code()
            );

            // Register a stale tab/session and verify purge_archived_books triggers scheduler eviction too.
            let stale_book_tab = state
                .reader_windows
                .register_test_tab_for_eviction(host.as_ref(), epub1.id.clone(), None);
            host.closed_labels.lock().unwrap().clear();

            state
                .runtime
                .purge_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![epub1_id])
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), evict_done_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(host.closed_labels().contains(&stale_book_tab.window_label));

            // archive_group and purge_archived_groups trigger scheduler eviction for open reader windows & EPUB sessions.
            let epub_group_book = state
                .runtime
                .import_stream(
                    "op-cmd-group-evict",
                    "group-evict.epub",
                    Cursor::new(smoke_cover_epub()),
                    None,
                    None,
                )
                .await
                .unwrap();
            let g_evict_id = GroupId::from_uuid(Uuid::now_v7());
            let epub_group_book_id =
                BookId::from_uuid(Uuid::parse_str(&epub_group_book.id).unwrap());
            state
                .runtime
                .create_group_with_cmd(
                    CommandId::from_uuid(Uuid::now_v7()),
                    g_evict_id,
                    "Evict Group".to_owned(),
                    None,
                )
                .await
                .unwrap();
            state
                .runtime
                .move_books_to_group_with_cmd(
                    CommandId::from_uuid(Uuid::now_v7()),
                    vec![epub_group_book_id],
                    Some(g_evict_id),
                )
                .await
                .unwrap();
            let win_group_arch = state
                .reader_windows
                .open_book_with_host(
                    host.as_ref(),
                    &state.runtime,
                    epub_group_book.id.clone(),
                    None,
                    None,
                    None,
                    true,
                )
                .await
                .unwrap();
            let sess_group_arch = state
                .runtime
                .open_epub(epub_group_book.id.clone())
                .await
                .unwrap()
                .session_id;
            state.reader_windows.update_tab_state(
                &state.runtime,
                &win_group_arch.window_id,
                &win_group_arch.tabs[0].tab_id,
                TabStateUpdate {
                    session_id: Some(sess_group_arch),
                    current_locator: None,
                    fraction: None,
                    translation_mode: None,
                    target_language: None,
                },
            );
            host.closed_labels.lock().unwrap().clear();

            state
                .runtime
                .archive_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_evict_id, true)
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), evict_done_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(host.closed_labels().contains(&win_group_arch.window_label));
            assert_eq!(
                state
                    .runtime
                    .read_epub_entry(sess_group_arch, "mimetype")
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::ReaderSessionNotFound.code()
            );

            // Restore group, verify second archive evicts window & session, then verify purge_archived_groups
            // also triggers scheduler eviction for any remaining tab referencing the archived book.
            state
                .runtime
                .archive_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_evict_id, false)
                .await
                .unwrap();
            let win_group_purge = state
                .reader_windows
                .open_book_with_host(
                    host.as_ref(),
                    &state.runtime,
                    epub_group_book.id.clone(),
                    None,
                    None,
                    None,
                    true,
                )
                .await
                .unwrap();
            let sess_group_purge = state
                .runtime
                .open_epub(epub_group_book.id.clone())
                .await
                .unwrap()
                .session_id;
            state.reader_windows.update_tab_state(
                &state.runtime,
                &win_group_purge.window_id,
                &win_group_purge.tabs[0].tab_id,
                TabStateUpdate {
                    session_id: Some(sess_group_purge),
                    current_locator: None,
                    fraction: None,
                    translation_mode: None,
                    target_language: None,
                },
            );
            host.closed_labels.lock().unwrap().clear();
            state
                .runtime
                .archive_group_with_cmd(CommandId::from_uuid(Uuid::now_v7()), g_evict_id, true)
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), evict_done_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(host.closed_labels().contains(&win_group_purge.window_label));
            assert_eq!(
                state
                    .runtime
                    .read_epub_entry(sess_group_purge, "mimetype")
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::ReaderSessionNotFound.code()
            );

            let stale_group_tab = state
                .reader_windows
                .register_test_tab_for_eviction(host.as_ref(), epub_group_book.id, None);
            host.closed_labels.lock().unwrap().clear();

            state
                .runtime
                .purge_archived_groups_with_cmd(
                    CommandId::from_uuid(Uuid::now_v7()),
                    vec![g_evict_id],
                )
                .await
                .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), evict_done_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(host.closed_labels().contains(&stale_group_tab.window_label));

            // Reader settings mutations broadcast shiro://reader-settings snapshots.
            host.clear_events();
            let mut global = state.runtime.get_reader_settings().global;
            global.appearance.surface = ReaderSurfacePreset::SepiaWarm;
            reader_update_global_settings_with_host(host.as_ref(), &state, global).unwrap();
            reader_set_book_override_with_host(
                host.as_ref(),
                &state,
                epub2.file_hash.clone(),
                ReaderProfilePatchDto {
                    typography: Some(ReaderTypographyPatchDto {
                        font_size_px: Some(24.0),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
            reader_reset_book_override_with_host(host.as_ref(), &state, epub2.file_hash).unwrap();

            let font_snap = state
                .runtime
                .import_custom_font_bytes(
                    "cmd-font.ttf".to_owned(),
                    minimal_sfnt(TTF_MAGIC, "Cmd Broadcast Font"),
                )
                .unwrap();
            let font_id = font_snap.custom_fonts[0].font_id.clone();
            reader_delete_custom_font_with_host(host.as_ref(), &state, font_id).unwrap();
            assert_eq!(host.reader_settings().len(), 4);
            assert!(host.reader_settings()[3].custom_fonts.is_empty());

            // update_settings without pending_restart preserves open windows & sessions;
            // update_settings WITH pending_restart closes all windows & sessions!
            host.closed_labels.lock().unwrap().clear();
            let locale_only = update_settings_with_host(
                host.as_ref(),
                &state,
                UpdateSettingsRequest {
                    locale: Some(AppLocale::Zh),
                    local_library_root: None,
                },
            )
            .await
            .unwrap();
            assert!(!locale_only.pending_restart);
            assert!(host.closed_labels().is_empty());
            assert!(state.runtime.read_epub_entry(sess2, "mimetype").await.is_ok());

            let switched = update_settings_with_host(
                host.as_ref(),
                &state,
                UpdateSettingsRequest {
                    locale: None,
                    local_library_root: Some(tmp.path().join("switched_lib").display().to_string()),
                },
            )
            .await
            .unwrap();
            assert!(switched.pending_restart);
            assert!(host.closed_labels().contains(&win_a.window_label));
            assert!(host.closed_labels().contains(&win_b.window_label));
            assert_eq!(
                state
                    .runtime
                    .read_epub_entry(sess2, "mimetype")
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::ReaderSessionNotFound.code()
            );

            // repair_local_library_root_with_host recovers StartupFailed and closes all reader windows.
            let broken_dir = tmp.path().join("broken_lib");
            let broken_db = broken_dir.join("workspaces/local/client.db");
            fs::create_dir_all(broken_db.parent().unwrap()).unwrap();
            fs::write(&broken_db, b"corrupt-sqlite").unwrap();
            let broken_cfg = tmp.path().join("broken_cfg");
            fs::create_dir_all(&broken_cfg).unwrap();
            fs::write(
                broken_cfg.join("settings.json"),
                serde_json::to_vec(&serde_json::json!({
                    "schemaVersion": 1,
                    "locale": "en",
                    "localLibraryRoot": broken_dir,
                }))
                .unwrap(),
            )
            .unwrap();
            let broken_rt = ClientRuntime::initialize(
                broken_cfg,
                desktop_caps(tmp.path().join("default_broken")),
                AppLocale::En,
                None,
                Arc::new(NoopErrorSink),
            )
            .await;
            assert_eq!(broken_rt.bootstrap_state().phase, StartupPhase::StartupFailed);
            let broken_state = state_with_hit_test(broken_rt);
            let gen_before = broken_state
                .reader_windows
                .get_window_snapshot(&broken_state.runtime, "missing");
            assert!(gen_before.is_err());

            let repaired = repair_local_library_root_with_host(
                host.as_ref(),
                &broken_state,
                tmp.path().join("repaired_lib").display().to_string(),
            )
            .await
            .unwrap();
            assert_eq!(repaired.phase, StartupPhase::Ready);
            evict_task.abort();
        }

        #[test]
        fn parse_command_id_enforces_uuid_v7_and_domain_error_codes() {
            let valid_v7 = Uuid::now_v7();
            assert_eq!(
                parse_command_id(&valid_v7.to_string(), ErrorCode::BookInvalidId),
                Ok(CommandId::from_uuid(valid_v7))
            );

            let v4 = Uuid::new_v4();
            assert_eq!(
                parse_command_id(&v4.to_string(), ErrorCode::GroupInvalidId),
                Err(ErrorCode::GroupInvalidId)
            );
            assert_eq!(
                parse_command_id("not-a-uuid", ErrorCode::TagInvalidId),
                Err(ErrorCode::TagInvalidId)
            );
            assert_eq!(
                parse_command_id(&v4.to_string(), ErrorCode::BookmarkInvalidId),
                Err(ErrorCode::BookmarkInvalidId)
            );
            assert_eq!(
                parse_command_id(&v4.to_string(), ErrorCode::HighlightInvalidId),
                Err(ErrorCode::HighlightInvalidId)
            );
            assert_eq!(
                parse_command_id(&v4.to_string(), ErrorCode::ConfigInvalid),
                Err(ErrorCode::ConfigInvalid)
            );
        }
    }
}
