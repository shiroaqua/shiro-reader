use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shiro_error_catalog::ErrorEventPayload;
use specta_typescript::Typescript;
use tauri_specta::{Builder, collect_commands, collect_events};

use crate::{
    commands,
    dto::{BookEvictionNoticeDto, BootstrapStateDto, ImportPanelSnapshotDto, SyncStatusDto},
    library_scheduler::WireClientNotificationEvent,
    reader_config::ReaderSettingsSnapshotDto,
    reader_windows::{ReaderWindowSnapshotDto, TabDropPreviewEventDto},
};

/// Transparent event wrapper exposing [`ErrorEventPayload`] on `"shiro://error"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(transparent)]
#[specta(transparent)]
#[tauri_specta(event_name = "shiro://error")]
pub struct ShiroErrorEvent(pub ErrorEventPayload);

/// Builds the `tauri-specta` builder registering all IPC commands and events.
pub fn build_specta_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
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
            commands::sync_notify_network_online,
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
        .events(collect_events![
            ShiroErrorEvent,
            BootstrapStateDto,
            ImportPanelSnapshotDto,
            ReaderSettingsSnapshotDto,
            BookEvictionNoticeDto,
            SyncStatusDto,
            WireClientNotificationEvent,
            ReaderWindowSnapshotDto,
            TabDropPreviewEventDto,
        ])
        .dangerously_cast_bigints_to_number()
        .semantic_types(specta_typescript::semantic::Configuration::empty().enable_lossless_floats())
}

/// Returns the canonical path of the committed frontend TypeScript bindings file.
pub fn default_bindings_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/packages/shared/src/api/bindings.ts")
}

/// Exports TypeScript bindings to `path` using the repository's configured exporter.
pub fn export_typescript_bindings_to(path: impl AsRef<Path>) -> Result<(), specta_typescript::Error> {
    build_specta_builder().export(
        Typescript::default()
            .header("// This file is auto-generated by tauri-specta. Do not edit manually.\n"),
        path,
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::NamedTempFile;

    use super::{default_bindings_path, export_typescript_bindings_to};

    #[test]
    fn typescript_bindings_are_up_to_date() {
        let tmp = NamedTempFile::new().unwrap();
        export_typescript_bindings_to(tmp.path()).unwrap();
        let generated = fs::read_to_string(tmp.path()).unwrap();
        let target_path = default_bindings_path();

        if std::env::var_os("SHIRO_UPDATE_BINDINGS").is_some() {
            if let Some(parent) = target_path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&target_path, &generated).unwrap();
            return;
        }

        let committed = fs::read_to_string(&target_path).unwrap_or_else(|err| {
            panic!(
                "Failed to read {}: {err}. Run `SHIRO_UPDATE_BINDINGS=1 cargo test -p shiro-reader-client --lib typescript_bindings_are_up_to_date` to generate it.",
                target_path.display()
            )
        });
        assert_eq!(
            committed,
            generated,
            "{} is out of date. Run `SHIRO_UPDATE_BINDINGS=1 cargo test -p shiro-reader-client --lib typescript_bindings_are_up_to_date`.",
            target_path.display()
        );
    }
}
