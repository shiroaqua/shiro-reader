use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, RwLock},
};

use bytes::Bytes;
use pdfium_render::prelude::Pdfium;
use serde::{Deserialize, Serialize};
use shiro_core::{
    application::library::{
        book::{
            commands::{
                AddBookmarkCommand, AddHighlightCommand, ArchiveBooksCommand,
                ChangeBookmarkLabelCommand, ClearBookmarkLabelCommand, EditBookMetadataCommand,
                MoveBooksToGroupCommand, PurgeArchivedBooksCommand, RemoveBookmarkCommand,
                RemoveHighlightCommand, RenameBookCommand, RestoreBookCommand,
                RestyleHighlightCommand,
            },
            dto::{
                BookFileDescriptor, BookNavigationOutput, BookSyncState, BookmarkLocatorDto,
                HighlightAppearanceDto, HighlightLocatorDto,
            },
            queries::{GetBookCoverQuery, GetBookFileDescriptorQuery, GetBookNavigationQuery},
        },
        group::commands::{
            ArchiveGroupCommand, CreateGroupCommand, DissolveGroupCommand, MoveGroupCommand,
            PurgeArchivedGroupsCommand, RenameGroupCommand, RestoreGroupCommand,
        },
        ports::CoverByteStream,
        tag::commands::{
            BindBookTagCommand, DefineTagCommand, MoveTagCommand, RecolorTagCommand,
            RenameTagCommand, UnbindBookTagCommand, UndefineTagCommand,
        },
    },
    domain::library::book::value_objects::{BookId, BookType},
    infrastructure::db::pool::checkpoint_library_wal,
};
use shiro_error_catalog::{AppLocale, CommandErrorPayload, ErrorCode, PairedClientError};
use tokio::{io::AsyncRead, sync::Mutex as AsyncMutex};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditableBookMetadata {
    pub subtitle: String,
    pub authors: Vec<String>,
    pub publisher: String,
    pub published_date: String,
    pub language: String,
    pub description: String,
    pub identifier: String,
}

use crate::{
    config::{
        AppTheme, ClientConfig, ConfigStore, PlatformCapabilities, clamp_import_concurrency,
    },
    dto::{
        BootstrapStateDto, ImportPanelSnapshotDto, StartupDiagnostic, StartupPhase,
        UndefineTagStrategyDto, UpdateSettingsRequest,
    },
    epub_reader::{
        EpubSessionId, OpenEpubResponseDto,
        byte_source::BookByteSource,
        session::{EpubSessionManager, InsertSessionError, SessionGuardToken},
        zip_index::ZipIndex,
    },
    error_sink::{ErrorDispatcher, ErrorSink},
    import_manager::{EnqueueImportItem, ImportManager, ImportSourceOpener, StdFsSourceOpener},
    library_scheduler::{
        ClientLocalLibrary, LibraryRegion, LibrarySchedulerHandle, SharedWireFrame,
        WireLibraryRegion, open_client_local_library,
    },
    local_import::{ImportProgressCallback, ImportTarget, ImportedBookInfo, import_reader_into_local},
    reader_config::{
        CustomFontFormat, ReaderConfigStore, ReaderProfileDto, ReaderProfilePatchDto,
        ReaderSettingsSnapshotDto,
    },
    reader_fonts::{
        SystemFontFamilyDto, delete_custom_font as delete_stored_custom_font,
        import_custom_font_bytes as import_stored_custom_font_bytes,
        import_custom_font_from_reader as import_stored_custom_font_from_reader,
        list_system_fonts as list_host_system_fonts,
        read_custom_font_bytes as read_stored_custom_font_bytes,
    },
    tag_value::TagValueType,
};

enum ActiveRuntimeState {
    Ready(Arc<ClientLocalLibrary>),
    StartupFailed {
        diagnostic: StartupDiagnostic,
        config_corrupted: bool,
    },
    ShutDown,
}

struct RuntimeInner {
    config: ClientConfig,
    state: ActiveRuntimeState,
}

/// Local client runtime orchestrating startup lifecycle, settings persistence,
/// localized error dispatch, and local library operations.
pub struct ClientRuntime {
    config_store: ConfigStore,
    reader_config: ReaderConfigStore,
    capabilities: PlatformCapabilities,
    pdfium: Option<Arc<Mutex<Pdfium>>>,
    error_dispatcher: Arc<ErrorDispatcher>,
    lifecycle_lock: AsyncMutex<()>,
    inner: RwLock<RuntimeInner>,
    import_manager: OnceLock<ImportManager>,
    library_scheduler: LibrarySchedulerHandle,
    epub_sessions: EpubSessionManager,
}

impl ClientRuntime {
    /// Initializes the client runtime from disk without ever panicking or silently wiping bad data.
    pub async fn initialize(
        config_dir: impl Into<PathBuf>,
        capabilities: PlatformCapabilities,
        detected_locale: AppLocale,
        pdfium: Option<Arc<Mutex<Pdfium>>>,
        error_sink: Arc<dyn ErrorSink>,
    ) -> Arc<Self> {
        Self::initialize_with_source_opener(
            config_dir,
            capabilities,
            detected_locale,
            pdfium,
            error_sink,
            Arc::new(StdFsSourceOpener),
        )
        .await
    }

    /// Initializes the client runtime with a host-provided [`ImportSourceOpener`] (e.g. Tauri
    /// file/URI opener on desktop and mobile).
    pub async fn initialize_with_source_opener(
        config_dir: impl Into<PathBuf>,
        capabilities: PlatformCapabilities,
        detected_locale: AppLocale,
        pdfium: Option<Arc<Mutex<Pdfium>>>,
        error_sink: Arc<dyn ErrorSink>,
        source_opener: Arc<dyn ImportSourceOpener>,
    ) -> Arc<Self> {
        let config_dir = config_dir.into();
        let config_store = ConfigStore::new(&config_dir);
        let reader_config =
            ReaderConfigStore::load_or_default(&config_dir, !capabilities.can_enumerate_system_fonts);
        let error_dispatcher = Arc::new(ErrorDispatcher::new(detected_locale, error_sink));

        let (inner, initial_attached) = match config_store.load() {
            Err(err) => {
                error!(error = %err, "client config load failed");
                let paired = error_dispatcher.dispatch_startup(ErrorCode::ConfigInvalid);
                let diagnostic = diagnostic_from_paired(
                    &paired,
                    Some(err.reason),
                    Some(err.path.display().to_string()),
                );
                (
                    RuntimeInner {
                        config: ClientConfig::initial(detected_locale),
                        state: ActiveRuntimeState::StartupFailed {
                            diagnostic,
                            config_corrupted: true,
                        },
                    },
                    None,
                )
            }
            Ok(maybe_cfg) => {
                let is_first_launch = maybe_cfg.is_none();
                let config = maybe_cfg.unwrap_or_else(|| ClientConfig::initial(detected_locale));
                error_dispatcher.set_locale(config.locale);
                let effective_root = config.effective_local_root(&capabilities);
                match open_client_local_library(effective_root.clone(), pdfium.clone()).await {
                    Ok((library, attached)) => {
                        if is_first_launch {
                            let _ = config_store.save_atomic(&config);
                        }
                        info!(root = %effective_root.display(), "local library initialized");
                        (
                            RuntimeInner {
                                config,
                                state: ActiveRuntimeState::Ready(Arc::new(library)),
                            },
                            Some(attached),
                        )
                    }
                    Err(err) => {
                        let code = classify_local_startup_error(&err);
                        error!(root = %effective_root.display(), error = %err, "local library startup failed");
                        let paired = error_dispatcher.dispatch_startup(code);
                        let diagnostic = diagnostic_from_paired(
                            &paired,
                            Some(err.to_string()),
                            Some(effective_root.display().to_string()),
                        );
                        (
                            RuntimeInner {
                                config,
                                state: ActiveRuntimeState::StartupFailed {
                                    diagnostic,
                                    config_corrupted: false,
                                },
                            },
                            None,
                        )
                    }
                }
            }
        };

        let initial_concurrency = inner.config.import_concurrency;
        let initial_locale = error_dispatcher.locale();
        let can_import_books = capabilities.can_import_books;
        let retain_completed_imports = capabilities.retain_completed_imports;
        let library_scheduler = LibrarySchedulerHandle::new(initial_attached);

        let runtime = Arc::new(Self {
            config_store,
            reader_config,
            capabilities,
            pdfium,
            error_dispatcher,
            lifecycle_lock: AsyncMutex::new(()),
            inner: RwLock::new(inner),
            import_manager: OnceLock::new(),
            library_scheduler,
            epub_sessions: EpubSessionManager::new(),
        });

        let weak_for_imports = Arc::downgrade(&runtime);
        let import_manager = ImportManager::new(
            initial_concurrency,
            initial_locale,
            can_import_books,
            retain_completed_imports,
            Arc::clone(&runtime.error_dispatcher),
            source_opener,
            Arc::new(move || {
                weak_for_imports
                    .upgrade()
                    .ok_or(ErrorCode::RuntimeNotReady)
                    .and_then(|rt| rt.ready_import_target())
            }),
        );
        let _ = runtime.import_manager.set(import_manager);

        runtime
    }

    pub fn import_manager(&self) -> &ImportManager {
        self.import_manager
            .get()
            .expect("import_manager initialized during ClientRuntime::initialize")
    }

    pub fn library_scheduler(&self) -> &LibrarySchedulerHandle {
        &self.library_scheduler
    }

    #[doc(hidden)]
    pub fn debug_ready_library(&self) -> Option<Arc<ClientLocalLibrary>> {
        self.ready_library().ok()
    }

    pub async fn connect_library_session(
        &self,
        window_label: impl Into<String>,
        channel: tauri::ipc::Channel<SharedWireFrame>,
    ) -> Result<(), CommandErrorPayload> {
        self.library_scheduler.connect(window_label, channel).await;
        Ok(())
    }

    pub async fn subscribe_library_region(
        &self,
        window_label: impl Into<String>,
        wire_region: WireLibraryRegion,
    ) -> Result<(), CommandErrorPayload> {
        let region = LibraryRegion::try_from(wire_region)
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        self.library_scheduler.subscribe(window_label, region).await;
        Ok(())
    }

    pub async fn unsubscribe_library_region(
        &self,
        window_label: impl Into<String>,
        wire_region: WireLibraryRegion,
    ) -> Result<(), CommandErrorPayload> {
        let region = LibraryRegion::try_from(wire_region)
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        self.library_scheduler
            .unsubscribe(window_label, region)
            .await;
        Ok(())
    }

    pub fn capabilities(&self) -> &PlatformCapabilities {
        &self.capabilities
    }

    pub fn error_dispatcher(&self) -> &Arc<ErrorDispatcher> {
        &self.error_dispatcher
    }

    pub fn locale(&self) -> AppLocale {
        self.error_dispatcher.locale()
    }

    pub fn bootstrap_state(&self) -> BootstrapStateDto {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        let configured_root = guard.config.effective_local_root(&self.capabilities);
        let (phase, active_library_root, startup_error) = match &guard.state {
            ActiveRuntimeState::Ready(library) => (
                StartupPhase::Ready,
                Some(library.root_dir().display().to_string()),
                None,
            ),
            ActiveRuntimeState::StartupFailed { diagnostic, .. } => (
                StartupPhase::StartupFailed,
                None,
                Some(diagnostic.clone()),
            ),
            ActiveRuntimeState::ShutDown => (StartupPhase::StartupFailed, None, None),
        };

        let pending_restart = matches!(guard.state, ActiveRuntimeState::Ready(_))
            && active_library_root.as_deref() != Some(configured_root.to_string_lossy().as_ref());

        BootstrapStateDto {
            phase,
            pending_restart,
            locale: guard.config.locale,
            theme: guard.config.theme,
            configured_library_root: configured_root.display().to_string(),
            default_library_root: self.capabilities.default_library_root.display().to_string(),
            can_pick_library_dir: self.capabilities.can_pick_library_dir,
            can_import_books: self.capabilities.can_import_books,
            cover_url_base: self.capabilities.cover_url_base.clone(),
            startup_error,
            buffered_errors: self.error_dispatcher.buffered_snapshot(),
        }
    }

    /// Immediately updates the active UI & Rust error locale and persists it unless `settings.json`
    /// is currently marked corrupted.
    pub fn set_locale(&self, locale: AppLocale) -> Result<BootstrapStateDto, CommandErrorPayload> {
        self.error_dispatcher.set_locale(locale);
        self.import_manager().relocalize_errors(locale);

        let config_to_save = {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            guard.config.locale = locale;
            let config_corrupted = matches!(
                guard.state,
                ActiveRuntimeState::StartupFailed {
                    config_corrupted: true,
                    ..
                }
            );
            if let ActiveRuntimeState::StartupFailed { diagnostic, .. } = &mut guard.state {
                relocalize_diagnostic(diagnostic, locale);
            }
            (!config_corrupted).then(|| guard.config.clone())
        };

        if let Some(config) = config_to_save
            && let Err(err) = self.config_store.save_atomic(&config)
        {
            error!(error = %err, "failed to persist locale change");
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(state)
    }

    /// Immediately updates the UI color theme and persists it unless `settings.json` is currently
    /// marked corrupted.
    pub fn set_theme(&self, theme: AppTheme) -> Result<BootstrapStateDto, CommandErrorPayload> {
        let config_to_save = {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            guard.config.theme = theme;
            let config_corrupted = matches!(
                guard.state,
                ActiveRuntimeState::StartupFailed {
                    config_corrupted: true,
                    ..
                }
            );
            (!config_corrupted).then(|| guard.config.clone())
        };

        if let Some(config) = config_to_save
            && let Err(err) = self.config_store.save_atomic(&config)
        {
            error!(error = %err, "failed to persist theme change");
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(state)
    }

    /// Updates persisted client settings; changing `local_library_root` takes effect after restart.
    pub async fn update_settings(
        &self,
        request: UpdateSettingsRequest,
    ) -> Result<BootstrapStateDto, CommandErrorPayload> {
        let _lifecycle = self.lifecycle_lock.lock().await;

        let mut next_config = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            if matches!(
                guard.state,
                ActiveRuntimeState::StartupFailed {
                    config_corrupted: true,
                    ..
                }
            ) {
                return Err(self
                    .error_dispatcher
                    .dispatch_operation(ErrorCode::ConfigInvalid));
            }
            guard.config.clone()
        };

        if let Some(locale) = request.locale {
            next_config.locale = locale;
        }

        if let Some(root_raw) = request.local_library_root {
            if !self.capabilities.can_pick_library_dir {
                return Err(self
                    .error_dispatcher
                    .dispatch_operation(ErrorCode::FolderPickerNotImplemented));
            }
            let trimmed = root_raw.trim();
            if trimmed.is_empty() {
                next_config.local_library_root = None;
            } else {
                next_config.local_library_root = Some(PathBuf::from(trimmed));
            }
        }

        if let Err(err) = self.config_store.save_atomic(&next_config) {
            error!(error = %err, "failed to persist updated settings");
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let applied_locale = request.locale;
        {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            guard.config = next_config;
            if let Some(locale) = applied_locale
                && let ActiveRuntimeState::StartupFailed { diagnostic, .. } = &mut guard.state
            {
                relocalize_diagnostic(diagnostic, locale);
            }
        }
        if let Some(locale) = applied_locale {
            self.error_dispatcher.set_locale(locale);
            self.import_manager().relocalize_errors(locale);
        }

        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(state)
    }

    /// Resets a corrupted `settings.json` back to default configuration (preserving any in-memory
    /// locale/theme selection made on the recovery screen) and opens the default local library.
    pub async fn reset_corrupted_settings(&self) -> Result<BootstrapStateDto, CommandErrorPayload> {
        let _lifecycle = self.lifecycle_lock.lock().await;

        let next_config = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            if !matches!(
                guard.state,
                ActiveRuntimeState::StartupFailed {
                    config_corrupted: true,
                    ..
                }
            ) {
                return Err(self
                    .error_dispatcher
                    .dispatch_operation(ErrorCode::RuntimeNotReady));
            }
            let mut cfg = ClientConfig::initial(guard.config.locale);
            cfg.theme = guard.config.theme;
            cfg
        };

        let effective_root = next_config.effective_local_root(&self.capabilities);
        let (library, attached) =
            match open_client_local_library(effective_root.clone(), self.pdfium.clone()).await {
                Ok((lib, attached)) => (Arc::new(lib), attached),
                Err(err) => {
                    let code = classify_local_startup_error(&err);
                    warn!(
                        root = %effective_root.display(),
                        error = %err,
                        "reset corrupted settings failed to open default local library"
                    );
                    return Err(self.error_dispatcher.dispatch_operation(code));
                }
            };

        if let Err(err) = self.config_store.save_atomic(&next_config) {
            error!(error = %err, "failed to save reset client config");
            drop(attached);
            drop(library);
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let applied_locale = next_config.locale;
        let prev_ready = {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            guard.config = next_config;
            let prev = std::mem::replace(&mut guard.state, ActiveRuntimeState::Ready(library));
            self.epub_sessions.clear_all();
            match prev {
                ActiveRuntimeState::Ready(old_lib) => Some(old_lib),
                _ => None,
            }
        };
        if let Some(old_lib) = prev_ready {
            self.detach_and_close_ready_library(old_lib).await;
        }
        self.library_scheduler.attach_library(attached).await;
        self.error_dispatcher.set_locale(applied_locale);
        self.import_manager().relocalize_errors(applied_locale);
        self.error_dispatcher.clear_buffer();

        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(state)
    }

    /// Recovers from a broken/corrupted local library root on desktop by validating and opening
    /// a user-chosen replacement directory before persisting the repaired configuration.
    pub async fn repair_local_library_root(
        &self,
        new_root: impl Into<PathBuf>,
    ) -> Result<BootstrapStateDto, CommandErrorPayload> {
        let new_root = new_root.into();
        let _lifecycle = self.lifecycle_lock.lock().await;

        if !self.capabilities.can_pick_library_dir {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::FolderPickerNotImplemented));
        }

        let mut next_config = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            if !matches!(guard.state, ActiveRuntimeState::StartupFailed { .. }) {
                return Err(self
                    .error_dispatcher
                    .dispatch_operation(ErrorCode::RuntimeNotReady));
            }
            guard.config.clone()
        };

        let (library, attached) =
            match open_client_local_library(new_root.clone(), self.pdfium.clone()).await {
                Ok((lib, attached)) => (Arc::new(lib), attached),
                Err(err) => {
                    let code = classify_local_startup_error(&err);
                    warn!(root = %new_root.display(), error = %err, "repair local library root failed");
                    return Err(self.error_dispatcher.dispatch_operation(code));
                }
            };

        next_config.local_library_root = Some(new_root);

        if let Err(err) = self.config_store.save_atomic(&next_config) {
            error!(error = %err, "failed to save repaired library root");
            drop(attached);
            drop(library);
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let prev_ready = {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            guard.config = next_config;
            let prev = std::mem::replace(&mut guard.state, ActiveRuntimeState::Ready(library));
            self.epub_sessions.clear_all();
            match prev {
                ActiveRuntimeState::Ready(old_lib) => Some(old_lib),
                _ => None,
            }
        };
        if let Some(old_lib) = prev_ready {
            self.detach_and_close_ready_library(old_lib).await;
        }
        self.library_scheduler.attach_library(attached).await;
        self.error_dispatcher.clear_buffer();

        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(state)
    }

    /// Retries opening the configured local library root from failure states.
    pub async fn retry_startup(&self) -> Result<BootstrapStateDto, CommandErrorPayload> {
        let _lifecycle = self.lifecycle_lock.lock().await;

        let config_corrupted = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            match &guard.state {
                ActiveRuntimeState::StartupFailed {
                    config_corrupted, ..
                } => *config_corrupted,
                ActiveRuntimeState::Ready(_) | ActiveRuntimeState::ShutDown => {
                    return Ok(self.bootstrap_state());
                }
            }
        };

        let mut persist_recovered_default = false;
        if config_corrupted {
            match self.config_store.load() {
                Ok(Some(cfg)) => {
                    self.error_dispatcher.set_locale(cfg.locale);
                    self.import_manager().relocalize_errors(cfg.locale);
                    let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
                    guard.config = cfg;
                }
                Ok(None) => {
                    let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
                    let mut fresh = ClientConfig::initial(guard.config.locale);
                    fresh.theme = guard.config.theme;
                    guard.config = fresh;
                    persist_recovered_default = true;
                }
                Err(_) => {
                    return Err(self
                        .error_dispatcher
                        .dispatch_operation(ErrorCode::ConfigInvalid));
                }
            }
        }

        let config_snapshot = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            guard.config.clone()
        };

        let target_root = config_snapshot.effective_local_root(&self.capabilities);
        match open_client_local_library(target_root.clone(), self.pdfium.clone()).await {
            Ok((library, attached)) => {
                if persist_recovered_default || !self.config_store.exists() {
                    let _ = self.config_store.save_atomic(&config_snapshot);
                }
                let prev_ready = {
                    let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
                    let prev = std::mem::replace(
                        &mut guard.state,
                        ActiveRuntimeState::Ready(Arc::new(library)),
                    );
                    self.epub_sessions.clear_all();
                    match prev {
                        ActiveRuntimeState::Ready(old_lib) => Some(old_lib),
                        _ => None,
                    }
                };
                if let Some(old_lib) = prev_ready {
                    self.detach_and_close_ready_library(old_lib).await;
                }
                self.library_scheduler.attach_library(attached).await;
                self.error_dispatcher.clear_buffer();
                let state = self.bootstrap_state();
                self.error_dispatcher.emit_runtime_state(&state);
                Ok(state)
            }
            Err(err) => {
                let code = classify_local_startup_error(&err);
                let paired = self.error_dispatcher.dispatch_startup(code);
                let diagnostic = diagnostic_from_paired(
                    &paired,
                    Some(err.to_string()),
                    Some(target_root.display().to_string()),
                );
                {
                    let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
                    guard.state = ActiveRuntimeState::StartupFailed {
                        diagnostic,
                        config_corrupted: false,
                    };
                    self.epub_sessions.clear_all();
                }
                Err(paired.command)
            }
        }
    }

    /// Releases the active local SQLite pool and then flushes/truncates the WAL before shutdown.
    pub async fn shutdown(&self) {
        let _lifecycle = self.lifecycle_lock.lock().await;
        self.import_manager().abort_all_and_drain().await;
        let prev_ready = {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            let prev = std::mem::replace(&mut guard.state, ActiveRuntimeState::ShutDown);
            self.epub_sessions.clear_all();
            match prev {
                ActiveRuntimeState::Ready(lib) => Some(lib),
                _ => None,
            }
        };
        if let Some(old_lib) = prev_ready {
            self.detach_and_close_ready_library(old_lib).await;
        } else {
            self.library_scheduler.detach_library().await;
        }
    }

    async fn detach_and_close_ready_library(&self, old_lib: Arc<ClientLocalLibrary>) {
        self.library_scheduler.detach_library().await;
        let db_path = old_lib.db_path().to_path_buf();
        Self::drop_library_arc(old_lib).await;
        if let Err(err) = checkpoint_library_wal(&db_path).await {
            warn!(error = %err, "WAL checkpoint failed");
        }
    }

    async fn drop_library_arc(mut lib: Arc<ClientLocalLibrary>) {
        for _ in 0..50 {
            match Arc::try_unwrap(lib) {
                Ok(owned) => {
                    drop(owned);
                    return;
                }
                Err(shared) => {
                    lib = shared;
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                }
            }
        }
        drop(lib);
    }

    fn require_ready_library(&self) -> Result<Arc<ClientLocalLibrary>, CommandErrorPayload> {
        self.ready_library()
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))
    }

    fn require_ready_library_with_session_token(
        &self,
    ) -> Result<(Arc<ClientLocalLibrary>, SessionGuardToken), CommandErrorPayload> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        let library = Self::ready_library_from_state(&guard.state)
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        let token = self.epub_sessions.snapshot_token();
        Ok((library, token))
    }

    pub fn ensure_library_ready(&self, operation_id: &str) -> Result<(), CommandErrorPayload> {
        self.ready_library().map(|_| ()).map_err(|code| {
            self.error_dispatcher
                .dispatch(code, operation_id, None)
                .command
        })
    }

    fn ready_library(&self) -> Result<Arc<ClientLocalLibrary>, ErrorCode> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        Self::ready_library_from_state(&guard.state)
    }

    fn ready_library_from_state(
        state: &ActiveRuntimeState,
    ) -> Result<Arc<ClientLocalLibrary>, ErrorCode> {
        match state {
            ActiveRuntimeState::Ready(lib) => Ok(Arc::clone(lib)),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => {
                Err(ErrorCode::RuntimeNotReady)
            }
        }
    }

    // -------------------------------------------------------------------------
    // Bookshelf & Trash Operations
    // -------------------------------------------------------------------------

    pub async fn get_book_navigation(
        &self,
        id: String,
    ) -> Result<BookNavigationOutput, CommandErrorPayload> {
        self.require_ready_library()?
            .book_query_service()
            .get_book_navigation(GetBookNavigationQuery { id })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn edit_book_metadata(
        &self,
        id: String,
        metadata: EditableBookMetadata,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .edit_book_metadata(EditBookMetadataCommand {
                id,
                subtitle: metadata.subtitle,
                authors: metadata.authors,
                publisher: metadata.publisher,
                published_date: metadata.published_date,
                language: metadata.language,
                description: metadata.description,
                identifier: metadata.identifier,
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn add_bookmark(
        &self,
        id: String,
        book_id: String,
        locator: BookmarkLocatorDto,
        progression: Option<f64>,
        label: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .add_bookmark(AddBookmarkCommand::with_id(
                id,
                book_id,
                locator,
                progression,
                label,
            ))
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn change_bookmark_label(
        &self,
        book_id: String,
        bookmark_id: String,
        label: String,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .change_bookmark_label(ChangeBookmarkLabelCommand {
                book_id,
                bookmark_id,
                label,
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn clear_bookmark_label(
        &self,
        book_id: String,
        bookmark_id: String,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .clear_bookmark_label(ClearBookmarkLabelCommand {
                book_id,
                bookmark_id,
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn remove_bookmark(
        &self,
        book_id: String,
        bookmark_id: String,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .remove_bookmark(RemoveBookmarkCommand {
                book_id,
                bookmark_id,
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn add_highlight(
        &self,
        id: String,
        book_id: String,
        locator: HighlightLocatorDto,
        progression: Option<f64>,
        quote: String,
        appearance: HighlightAppearanceDto,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .add_highlight(AddHighlightCommand::with_id(
                id,
                book_id,
                locator,
                progression,
                quote,
                appearance,
            ))
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn restyle_highlight(
        &self,
        book_id: String,
        highlight_id: String,
        appearance: HighlightAppearanceDto,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .restyle_highlight(RestyleHighlightCommand {
                book_id,
                highlight_id,
                appearance,
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn remove_highlight(
        &self,
        book_id: String,
        highlight_id: String,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .remove_highlight(RemoveHighlightCommand {
                book_id,
                highlight_id,
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn rename_book(&self, id: String, title: String) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .rename_book(RenameBookCommand { id, title })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn archive_books(&self, ids: Vec<String>) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .archive_books(ArchiveBooksCommand { ids: ids.clone() })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })?;
        self.epub_sessions.evict_books(&ids);
        Ok(())
    }

    /// Restores archived books one by one on a best-effort basis, emitting one localized
    /// `shiro://error` event per failed item with matching `operation_id`/`item_id`.
    pub async fn restore_books(&self, ids: Vec<String>) -> Result<(), CommandErrorPayload> {
        let lib = self.require_ready_library()?;
        let op = Uuid::new_v4().to_string();
        let service = lib.book_command_service();

        for id in ids {
            if let Err(err) = service
                .restore_book(RestoreBookCommand { id: id.clone() })
                .await
            {
                let _ = self
                    .error_dispatcher
                    .dispatch(ErrorCode::from(&err), op.clone(), Some(id));
            }
        }

        Ok(())
    }

    pub async fn purge_archived_books(
        &self,
        ids: Vec<String>,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .purge_archived_books(PurgeArchivedBooksCommand { ids: ids.clone() })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })?;
        self.epub_sessions.evict_books(&ids);
        Ok(())
    }

    // -------------------------------------------------------------------------
    // EPUB Reader Operations
    // -------------------------------------------------------------------------

    pub async fn get_book_file_descriptor(
        &self,
        book_id: &str,
    ) -> Result<BookFileDescriptor, CommandErrorPayload> {
        let lib = self.require_ready_library()?;
        self.resolve_book_file_descriptor(&lib, book_id).await
    }

    async fn resolve_book_file_descriptor(
        &self,
        lib: &ClientLocalLibrary,
        book_id: &str,
    ) -> Result<BookFileDescriptor, CommandErrorPayload> {
        lib.book_query_service()
            .get_book_file_descriptor(GetBookFileDescriptorQuery {
                id: book_id.to_owned(),
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub(crate) fn ensure_book_has_local_file(
        &self,
        descriptor: &BookFileDescriptor,
    ) -> Result<(), CommandErrorPayload> {
        if descriptor.has_local_file {
            return Ok(());
        }
        let code = match descriptor.sync_state {
            BookSyncState::CloudSynced => ErrorCode::BookFileNotDownloaded,
            BookSyncState::LocalOnly => ErrorCode::BookFileNotFound,
        };
        Err(self.error_dispatcher.dispatch_operation(code))
    }

    async fn resolve_epub_byte_source(
        &self,
        lib: &ClientLocalLibrary,
        book_id: &str,
    ) -> Result<(BookByteSource, blake3::Hash, u64), CommandErrorPayload> {
        let descriptor = self.resolve_book_file_descriptor(lib, book_id).await?;
        self.ensure_book_has_local_file(&descriptor)?;
        if descriptor.book_type != BookType::EPUB {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ReaderUnsupportedFormat));
        }
        let source = BookByteSource::Local {
            book_files: Arc::clone(lib.book_file_service()),
            hash: descriptor.file_hash,
            total_size: descriptor.file_size,
            sync_state: descriptor.sync_state,
        };
        Ok((source, descriptor.file_hash, descriptor.file_size))
    }

    pub async fn open_epub(
        &self,
        book_id: String,
    ) -> Result<OpenEpubResponseDto, CommandErrorPayload> {
        const MAX_EVICTION_RETRIES: usize = 2;

        let (library, mut session_token) = self.require_ready_library_with_session_token()?;
        let _ = BookId::parse(&book_id)
            .map_err(|_| self.error_dispatcher.dispatch_operation(ErrorCode::BookInvalidId))?;
        let (mut source, mut hash, mut file_size) =
            self.resolve_epub_byte_source(&library, &book_id).await?;
        let mut index = Arc::new(
            ZipIndex::parse(&source)
                .await
                .map_err(|code| self.error_dispatcher.dispatch_operation(code))?,
        );
        let mut entries = index.export_entry_sizes();

        for attempt in 0..=MAX_EVICTION_RETRIES {
            match self.epub_sessions.try_insert(
                session_token,
                book_id.clone(),
                source.clone(),
                Arc::clone(&index),
            ) {
                Ok(session) => {
                    return Ok(OpenEpubResponseDto {
                        session_id: session.session_id,
                        book_id,
                        file_size,
                        entries,
                    });
                }
                Err(InsertSessionError::LifecycleChanged) => {
                    let code = self
                        .ready_library()
                        .err()
                        .unwrap_or(ErrorCode::RuntimeNotReady);
                    return Err(self.error_dispatcher.dispatch_operation(code));
                }
                Err(InsertSessionError::EvictionOccurred) => {
                    if attempt == MAX_EVICTION_RETRIES {
                        return Err(self
                            .error_dispatcher
                            .dispatch_operation(ErrorCode::RuntimeNotReady));
                    }
                    let (next_library, next_token) =
                        self.require_ready_library_with_session_token()?;
                    let (next_source, next_hash, next_size) =
                        self.resolve_epub_byte_source(&next_library, &book_id).await?;
                    if next_hash != hash || next_size != file_size {
                        source = next_source;
                        hash = next_hash;
                        file_size = next_size;
                        index = Arc::new(
                            ZipIndex::parse(&source)
                                .await
                                .map_err(|code| self.error_dispatcher.dispatch_operation(code))?,
                        );
                        entries = index.export_entry_sizes();
                    }
                    session_token = next_token;
                }
            }
        }
        unreachable!("loop always returns within MAX_EVICTION_RETRIES")
    }

    pub fn ensure_reader_ready(&self) -> Result<(), CommandErrorPayload> {
        self.require_ready_library().map(|_| ())
    }

    pub fn validate_reader_open_target(
        &self,
        book_id: &str,
        book_hash: Option<&str>,
    ) -> Result<Option<String>, CommandErrorPayload> {
        let _library = self.require_ready_library()?;
        let _ = BookId::parse(book_id)
            .map_err(|_| self.error_dispatcher.dispatch_operation(ErrorCode::BookInvalidId))?;
        match book_hash {
            Some(raw) => {
                let normalized = crate::reader_config::normalize_book_hash(raw)
                    .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
                Ok(Some(normalized))
            }
            None => Ok(None),
        }
    }

    pub async fn attach_or_open_epub(
        &self,
        book_id: String,
        session_id: Option<EpubSessionId>,
    ) -> Result<OpenEpubResponseDto, CommandErrorPayload> {
        let library = self.require_ready_library()?;
        let _ = BookId::parse(&book_id)
            .map_err(|_| self.error_dispatcher.dispatch_operation(ErrorCode::BookInvalidId))?;
        let descriptor = self.resolve_book_file_descriptor(&library, &book_id).await?;
        self.ensure_book_has_local_file(&descriptor)?;
        if descriptor.book_type != BookType::EPUB {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ReaderUnsupportedFormat));
        }

        if let Some(sid) = session_id
            && let Some(session) = self.epub_sessions.get(sid)
            && session.book_id.as_ref() == book_id.as_str()
        {
            return Ok(OpenEpubResponseDto {
                session_id: session.session_id,
                book_id,
                file_size: session.source.total_size(),
                entries: session.index.export_entry_sizes(),
            });
        }

        self.open_epub(book_id).await
    }

    pub async fn read_epub_entry(
        &self,
        session_id: EpubSessionId,
        path: &str,
    ) -> Result<Bytes, CommandErrorPayload> {
        let Some(session) = self.epub_sessions.get(session_id) else {
            return Err(self
                .error_dispatcher
                .command_only(ErrorCode::ReaderSessionNotFound));
        };
        session
            .index
            .read_entry(&session.source, path)
            .await
            .map_err(|code| self.error_dispatcher.command_only(code))
    }

    pub async fn close_epub(&self, session_id: EpubSessionId) -> Result<(), CommandErrorPayload> {
        self.epub_sessions.remove(session_id);
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Reader Preferences & Fonts
    // -------------------------------------------------------------------------

    fn reader_font_url_base(&self) -> String {
        self.capabilities.font_url_base.clone()
    }

    fn reader_can_enumerate_system_fonts(&self) -> bool {
        self.capabilities.can_enumerate_system_fonts
    }

    pub fn get_reader_settings(&self) -> ReaderSettingsSnapshotDto {
        self.reader_config.snapshot(
            self.reader_font_url_base(),
            self.reader_can_enumerate_system_fonts(),
        )
    }

    pub fn update_reader_global_settings(
        &self,
        settings: ReaderProfileDto,
    ) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
        self.reader_config
            .update_global(
                settings,
                self.reader_font_url_base(),
                self.reader_can_enumerate_system_fonts(),
            )
            .map_err(|err| {
                warn!(error = %err, "failed to save global reader settings");
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::ConfigSaveFailed)
            })
    }

    pub fn set_reader_book_override(
        &self,
        book_hash: String,
        patch: ReaderProfilePatchDto,
    ) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
        self.reader_config
            .set_book_override(
                &book_hash,
                patch,
                self.reader_font_url_base(),
                self.reader_can_enumerate_system_fonts(),
            )
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))
    }

    pub fn reset_reader_book_override(
        &self,
        book_hash: String,
    ) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
        self.reader_config
            .reset_book_override(
                &book_hash,
                self.reader_font_url_base(),
                self.reader_can_enumerate_system_fonts(),
            )
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))
    }

    pub async fn list_system_fonts(&self) -> Vec<SystemFontFamilyDto> {
        list_host_system_fonts(self.reader_can_enumerate_system_fonts()).await
    }

    pub fn import_custom_font_bytes(
        &self,
        file_name: String,
        bytes: Vec<u8>,
    ) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
        import_stored_custom_font_bytes(&self.reader_config, &file_name, &bytes)
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        Ok(self.get_reader_settings())
    }

    pub async fn import_custom_font_stream<R: AsyncRead + Unpin>(
        &self,
        file_name: String,
        reader: R,
        expected_size: Option<u64>,
    ) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
        import_stored_custom_font_from_reader(
            &self.reader_config,
            &file_name,
            reader,
            expected_size,
        )
        .await
        .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        Ok(self.get_reader_settings())
    }

    pub async fn read_custom_font(
        &self,
        font_id: &str,
    ) -> Result<(Vec<u8>, CustomFontFormat), ErrorCode> {
        read_stored_custom_font_bytes(&self.reader_config, font_id).await
    }

    pub fn delete_custom_font(
        &self,
        font_id: String,
    ) -> Result<ReaderSettingsSnapshotDto, CommandErrorPayload> {
        delete_stored_custom_font(&self.reader_config, &font_id)
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        Ok(self.get_reader_settings())
    }

    pub async fn get_cover_stream(
        &self,
        book_id: String,
    ) -> Result<(CoverByteStream, String), ErrorCode> {
        self.ready_library()?
            .book_query_service()
            .get_cover(GetBookCoverQuery { id: book_id })
            .await
            .map_err(|err| ErrorCode::from(&err))
    }

    /// Updates import concurrency (`1..=16`), persists it in `settings.json`, and dynamically
    /// resizes the active import worker pool.
    pub async fn set_import_concurrency(
        &self,
        concurrency: usize,
    ) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
        let clamped = clamp_import_concurrency(concurrency);
        let config_to_save = {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            guard.config.import_concurrency = clamped;
            let config_corrupted = matches!(
                guard.state,
                ActiveRuntimeState::StartupFailed {
                    config_corrupted: true,
                    ..
                }
            );
            (!config_corrupted).then(|| guard.config.clone())
        };

        if let Some(config) = config_to_save
            && let Err(err) = self.config_store.save_atomic(&config)
        {
            error!(error = %err, "failed to persist import concurrency change");
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        Ok(self.import_manager().set_concurrency(clamped).await)
    }

    pub fn import_snapshot(&self) -> ImportPanelSnapshotDto {
        self.import_manager().snapshot()
    }

    pub async fn import_enqueue(
        &self,
        items: Vec<EnqueueImportItem>,
    ) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
        self.import_manager().enqueue(items).await
    }

    pub async fn import_enqueue_paths(
        &self,
        paths: Vec<PathBuf>,
    ) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
        self.import_manager().enqueue_paths(paths).await
    }

    pub async fn import_retry_task(
        &self,
        task_id: u64,
    ) -> Result<ImportPanelSnapshotDto, CommandErrorPayload> {
        self.import_manager().retry_task(task_id).await
    }

    pub async fn import_cancel_task(&self, task_id: u64) -> ImportPanelSnapshotDto {
        self.import_manager().cancel_task(task_id).await
    }

    pub async fn import_cancel_all(&self) -> ImportPanelSnapshotDto {
        self.import_manager().cancel_all_remaining().await
    }

    pub async fn import_dismiss_task(&self, task_id: u64) -> ImportPanelSnapshotDto {
        self.import_manager().dismiss_task(task_id).await
    }

    pub async fn import_dismiss_failed(&self) -> ImportPanelSnapshotDto {
        self.import_manager().dismiss_failed().await
    }

    pub async fn import_clear_completed(&self) -> ImportPanelSnapshotDto {
        self.import_manager().clear_completed().await
    }

    fn ready_import_target(&self) -> Result<ImportTarget, ErrorCode> {
        self.ready_library().map(ImportTarget)
    }

    /// Streams a single book source into the active local library under `operation_id`.
    ///
    /// Emits a localized per-item error event on failure (except on expected cancellation).
    pub async fn import_stream<R>(
        &self,
        operation_id: &str,
        file_name: &str,
        reader: R,
        cancel_flag: Option<&CancellationToken>,
        on_progress: Option<ImportProgressCallback<'_>>,
    ) -> Result<ImportedBookInfo, CommandErrorPayload>
    where
        R: AsyncRead + Unpin + Send,
    {
        let result = match self.ready_library() {
            Ok(lib) => {
                import_reader_into_local(&lib, file_name, reader, cancel_flag, on_progress).await
            }
            Err(code) => Err(code),
        };

        match result {
            Ok(book) => Ok(book),
            Err(ErrorCode::ImportCancelled) => {
                let paired = PairedClientError::new(
                    ErrorCode::ImportCancelled,
                    self.locale(),
                    operation_id,
                    Some(file_name.to_owned()),
                );
                Err(paired.command)
            }
            Err(code) => Err(self
                .error_dispatcher
                .dispatch(code, operation_id, Some(file_name.to_owned()))
                .command),
        }
    }

    // -------------------------------------------------------------------------
    // Tag Tree & Book-Tag Binding Operations
    // -------------------------------------------------------------------------

    pub async fn define_tag(
        &self,
        id: String,
        name: String,
        parent_id: Option<String>,
        color: String,
        value_type: TagValueType,
    ) -> Result<(), CommandErrorPayload> {
        let (allows_value, value_regex) = value_type.to_value_rule();
        self.require_ready_library()?
            .tag_command_service()
            .define_tag(DefineTagCommand::with_id(
                id,
                name,
                parent_id,
                color,
                allows_value,
                value_regex,
            ))
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn rename_tag(&self, id: String, name: String) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .tag_command_service()
            .rename_tag(RenameTagCommand { id, name })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn recolor_tag(
        &self,
        id: String,
        color: String,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .tag_command_service()
            .recolor_tag(RecolorTagCommand { id, color })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn move_tag(
        &self,
        id: String,
        parent_id: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .tag_command_service()
            .move_tag(MoveTagCommand { id, parent_id })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn undefine_tag(
        &self,
        id: String,
        strategy: UndefineTagStrategyDto,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .tag_command_service()
            .undefine_tag(UndefineTagCommand {
                id,
                strategy: strategy.into(),
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn bind_book_tag(
        &self,
        book_id: String,
        tag_id: String,
        value: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .tag_command_service()
            .bind_book_tag(BindBookTagCommand {
                book_id,
                tag_id,
                value,
            })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn unbind_book_tag(
        &self,
        book_id: String,
        tag_id: String,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .tag_command_service()
            .unbind_book_tag(UnbindBookTagCommand { book_id, tag_id })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    // -------------------------------------------------------------------------
    // Book Group Operations
    // -------------------------------------------------------------------------

    pub async fn create_group(
        &self,
        id: String,
        name: String,
        parent_id: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .group_command_service()
            .create_group(CreateGroupCommand::with_id(id, name, parent_id))
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn rename_group(
        &self,
        id: String,
        name: String,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .group_command_service()
            .rename_group(RenameGroupCommand { id, name })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn move_group(
        &self,
        id: String,
        parent_id: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .group_command_service()
            .move_group(MoveGroupCommand { id, parent_id })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn dissolve_group(&self, id: String) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .group_command_service()
            .dissolve_group(DissolveGroupCommand { id })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }

    pub async fn archive_group(&self, id: String) -> Result<Vec<String>, CommandErrorPayload> {
        let book_ids = self
            .require_ready_library()?
            .group_command_service()
            .archive_group(ArchiveGroupCommand { id })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })?;
        let book_id_strings: Vec<String> = book_ids.into_iter().map(|id| id.to_string()).collect();
        if !book_id_strings.is_empty() {
            self.epub_sessions.evict_books(&book_id_strings);
        }
        Ok(book_id_strings)
    }

    /// Restores top-level archived groups one by one on a best-effort basis, emitting one
    /// localized `shiro://error` event per failed item with matching `operation_id`/`item_id`.
    pub async fn restore_groups(&self, ids: Vec<String>) -> Result<(), CommandErrorPayload> {
        let lib = self.require_ready_library()?;
        let op = Uuid::new_v4().to_string();
        let service = lib.group_command_service();

        for id in ids {
            if let Err(err) = service
                .restore_group(RestoreGroupCommand { id: id.clone() })
                .await
            {
                let _ = self
                    .error_dispatcher
                    .dispatch(ErrorCode::from(&err), op.clone(), Some(id));
            }
        }

        Ok(())
    }

    pub async fn purge_archived_groups(
        &self,
        ids: Vec<String>,
    ) -> Result<Vec<String>, CommandErrorPayload> {
        let book_ids = self
            .require_ready_library()?
            .group_command_service()
            .purge_archived_groups(PurgeArchivedGroupsCommand { ids })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })?;
        let book_id_strings: Vec<String> = book_ids.into_iter().map(|id| id.to_string()).collect();
        if !book_id_strings.is_empty() {
            self.epub_sessions.evict_books(&book_id_strings);
        }
        Ok(book_id_strings)
    }

    pub async fn move_books_to_group(
        &self,
        book_ids: Vec<String>,
        group_id: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        self.require_ready_library()?
            .book_command_service()
            .move_books_to_group(MoveBooksToGroupCommand { book_ids, group_id })
            .await
            .map_err(|err| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::from(&err))
            })
    }
}

fn diagnostic_from_paired(
    paired: &PairedClientError,
    detail: Option<String>,
    path: Option<String>,
) -> StartupDiagnostic {
    StartupDiagnostic {
        error_id: paired.event.error_id.clone(),
        code: paired.event.code,
        key: paired.event.key.clone(),
        message: paired.event.message.clone(),
        detail,
        path,
    }
}

fn relocalize_diagnostic(diagnostic: &mut StartupDiagnostic, locale: AppLocale) {
    if let Some(code) = ErrorCode::from_code(diagnostic.code) {
        diagnostic.message = code.localize(locale).to_owned();
    }
}

fn classify_local_startup_error(err: &anyhow::Error) -> ErrorCode {
    let text = format!("{err:#}").to_ascii_lowercase();
    if text.contains("corrupted")
        || text.contains("not a valid sqlite")
        || text.contains("database disk image is malformed")
        || text.contains("file is not a database")
        || text.contains("malformed database schema")
    {
        ErrorCode::LocalDatabaseCorrupted
    } else if text.contains("not a directory")
        || text.contains("not writable")
        || text.contains("cannot be empty")
        || text.contains("permission denied")
        || text.contains("read-only")
    {
        ErrorCode::LocalRootInvalid
    } else {
        ErrorCode::LocalStartupFailed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_local_startup_error_detects_native_sqlite_corruption() {
        for msg in [
            "sqlite error: database disk image is malformed",
            "failed to run migrations: file is not a database",
            "malformed database schema (books) - near syntax error",
            "library.db is not a valid SQLite database",
        ] {
            let err = anyhow::anyhow!(msg);
            assert_eq!(
                classify_local_startup_error(&err),
                ErrorCode::LocalDatabaseCorrupted,
                "expected corruption classification for: {msg}"
            );
        }

        assert_eq!(
            classify_local_startup_error(&anyhow::anyhow!("permission denied")),
            ErrorCode::LocalRootInvalid
        );
        assert_eq!(
            classify_local_startup_error(&anyhow::anyhow!("unexpected startup error")),
            ErrorCode::LocalStartupFailed
        );
    }
}
