use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    io::Write,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock, RwLock, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use shiro_client_engine::db::{
    ClientReadPool, query_book_detail, query_book_spans, query_conflict_inbox, query_group_tree,
    query_tag_tree,
};
use shiro_client_engine::{
    BookEvictionHandler, BookEvictionNotice, BookEvictionReason, ClientEngineError, ClientLsmStore,
    ClientNotificationEvent, ContentPlaneClient, ContentPlaneLimits,
    LibrarySchedulerActor as EngineLibrarySchedulerActor,
    LibrarySchedulerHandle as EngineLibrarySchedulerHandle, LocalCasStore, RegionKind,
    SqliteDriverConfig, SyncConnectionSnapshot, SyncEngineActor, SyncEngineBootstrap,
    SyncEngineHandle, WorkspaceHandle, WorkspaceState, dag::LocalWriteOutcome,
    default_client_runtime_config, map_footprint_to_regions,
};
use shiro_domain::{
    BookId, BookProgression, BookTitle, BookType, BookmarkId, BookmarkLabel, BookmarkLocator,
    CommandId, ContentHash, DeviceAlias, DeviceId, DeviceModel, DomainError, EpubFragment,
    EpubPointCfi, EpubPointTarget, EpubRangeCfi, EpubResourcePath, FileSize, GroupId, GroupName,
    HighlightAppearance, HighlightColor, HighlightLocator, NavigationLocator, NormalizedRect,
    PdfDestination, PdfPageRects, PdfSelectionTarget, ReadingUnitOffset, RecordId,
    SessionId, SpanId, SpanQuote, TagColor, TagId, TagName, TagValue, TagValueRule, Timestamp,
    UserName,
};
use shiro_error_catalog::{
    AppLocale, CatalogMappedError, CommandErrorPayload, ErrorCode, PairedClientError,
};
use shiro_protocol::{
    BookMetadataFieldPatch, ClientPlatform, LibraryCommand, LocalTelemetryHeader, LoginRequestDto,
    LogoutRequestDto, MonotonicMillis, NonZeroDuration, RefreshTokenRequestDto, TelemetryPayload,
    TzOffsetMinutes, ValidatedRuntimeConfig,
};
use tokio::{
    io::AsyncRead,
    sync::{Mutex as AsyncMutex, mpsc, watch},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use url::Url;
use uuid::Uuid;

use crate::{
    config::{
        AppTheme, ClientConfig, ConfigStore, HostServerProfile, PersistedWorkspaceSelection,
        PlatformCapabilities, clamp_import_concurrency,
    },
    cover::{CoverAssetPayload, MAX_COVER_BYTES, detect_cover_mime, read_cover_file_bounded},
    dto::{
        BookAnchorDto, BookLatestPositionDto, BookNavigationOutput, BookmarkLocatorDto,
        BootstrapStateDto, ConflictInboxItemDto, CrossDeviceProgressPromptDto,
        DirtyBookMetadataPatchDto, EpubNavTargetDto, EpubPointTargetDto, HighlightAppearanceDto,
        HighlightLocatorDto, HighlightStyleDto, ImportPanelSnapshotDto, LinearUnitOutput,
        LoginInputDto, ManualMergeBooksDto, ManualMergeGroupsDto, ManualMergeTagsDto,
        NavigationLocatorDto, PdfDestDto, ServerDiscoveryDto, StartupDiagnostic, StartupPhase,
        SyncStatusDto, TagValueRuleDto, TelemetryEventInputDto, TocNodeOutput,
        UndefineTagStrategyDto,
        UpdateSettingsRequest, WorkspaceBindingDto,
    },
    epub_reader::{
        EpubSessionId, OpenEpubResponseDto,
        byte_source::BookByteSource,
        session::{EpubSessionManager, InsertSessionError, SessionGuardToken},
        zip_index::ZipIndex,
    },
    error_sink::{ErrorDispatcher, ErrorSink},
    import_manager::{
        EnqueueImportItem, ImportManager, ImportSourceOpener, ImportTargetHandle, StdFsSourceOpener,
    },
    library_scheduler::{
        AttachedEnginePool, LibraryRegion, LibrarySchedulerHandle, SharedWireFrame,
        WireClientNotificationEvent, WireLibraryRegion,
    },
    local_import::{
        ImportProgressCallback, ImportTarget, ImportedBookInfo, import_reader_into_target,
    },
    pdfium::{PdfContainerNavigation, PdfTocNode, PdfiumHandle},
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
};

const DEFAULT_SQLITE_READ_POOL_SIZE: NonZeroUsize = match NonZeroUsize::new(4) {
    Some(value) => value,
    None => NonZeroUsize::MIN,
};
const DEFAULT_CAS_TRANSFER_CONCURRENCY: NonZeroUsize = match NonZeroUsize::new(4) {
    Some(value) => value,
    None => NonZeroUsize::MIN,
};
const SYNC_ENGINE_MAILBOX_CAPACITY: NonZeroUsize = match NonZeroUsize::new(256) {
    Some(value) => value,
    None => NonZeroUsize::MIN,
};
const ENGINE_SCHEDULER_MAILBOX_CAPACITY: NonZeroUsize = match NonZeroUsize::new(256) {
    Some(value) => value,
    None => NonZeroUsize::MIN,
};
const ENGINE_NOTIFICATION_CAPACITY: NonZeroUsize = match NonZeroUsize::new(64) {
    Some(value) => value,
    None => NonZeroUsize::MIN,
};
const DIRTY_REGIONS_CHANNEL_CAPACITY: usize = 64;
const DEFAULT_SQLITE_BUSY_TIMEOUT_SECS: u64 = 5;
const DEFAULT_CONTENT_PLANE_TIMEOUT_SECS: u64 = 30;
const PDF_COVER_MAX_WIDTH: u32 = 480;
const PDF_COVER_MAX_HEIGHT: u32 = 720;
const MAX_EPUB_NAV_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_EPUB_NAV_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
const ACCESS_TOKEN_REFRESH_LEAD_MS: i64 = 60_000;
const MIN_POST_REFRESH_COOLDOWN: Duration = Duration::from_secs(30);
const WORKSPACE_LOCAL_META_FILENAME: &str = "workspace_local_meta.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WorkspaceLocalMeta {
    #[serde(default)]
    dismissed_conflicts: BTreeSet<CommandId>,
    #[serde(default)]
    device_model: Option<String>,
    #[serde(default)]
    access_expires_at_ms: Option<i64>,
}

/// Host-local value object describing a book open target using domain primitives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderBookOpenInfo {
    pub title: String,
    pub file_hash: ContentHash,
    pub book_type: BookType,
    pub file_size: FileSize,
    pub is_archived: bool,
}

struct ReadyEngineState {
    library_root: PathBuf,
    workspace_state: WorkspaceState,
    workspace_meta_path: PathBuf,
    sync_engine: SyncEngineHandle,
    sync_status_rx: watch::Receiver<SyncConnectionSnapshot>,
    read_pool: ClientReadPool,
    cas_store: Arc<LocalCasStore>,
    content_client: Option<ContentPlaneClient>,
    runtime_cfg: ValidatedRuntimeConfig,
    engine_scheduler: EngineLibrarySchedulerHandle,
    dirty_regions_tx: mpsc::Sender<Vec<RegionKind>>,
    active_server_url: Option<String>,
    active_session_id: Option<SessionId>,
    dismissed_conflicts_tx: watch::Sender<BTreeSet<CommandId>>,
    access_expires_at_ms: Option<i64>,
    conflict_inbox_count: Arc<AtomicUsize>,
    sync_task: Option<JoinHandle<()>>,
    scheduler_task: Option<JoinHandle<()>>,
    notification_task: Option<JoinHandle<()>>,
    status_refresh_task: Option<JoinHandle<()>>,
}

struct OpenedEngineWorkspace {
    ready: ReadyEngineState,
    attached_pool: AttachedEnginePool,
    import_target: ImportTarget,
    bearer_token: Option<String>,
}

enum ActiveRuntimeState {
    Ready(Box<ReadyEngineState>),
    StartupFailed {
        diagnostic: StartupDiagnostic,
        config_corrupted: bool,
    },
    ShutDown,
}

struct RuntimeInner {
    config: ClientConfig,
    state: ActiveRuntimeState,
    latest_book_locators: HashMap<BookId, NavigationLocator>,
    attached_cas_store: Option<Arc<LocalCasStore>>,
    attached_content_plane: Option<ContentPlaneClient>,
    attached_sync_engine: Option<SyncEngineHandle>,
    attached_lsm_store: Option<Arc<ClientLsmStore>>,
}

/// Client runtime orchestrating workspace lifecycle, settings persistence,
/// localized error dispatch, and `L5: shiro-client-engine` operations.
pub struct ClientRuntime {
    config_store: ConfigStore,
    reader_config: ReaderConfigStore,
    capabilities: PlatformCapabilities,
    pdfium: Option<PdfiumHandle>,
    error_dispatcher: Arc<ErrorDispatcher>,
    lifecycle_lock: AsyncMutex<()>,
    inner: RwLock<RuntimeInner>,
    import_manager: ImportManager,
    import_target_tx: watch::Sender<Option<ImportTarget>>,
    library_scheduler: LibrarySchedulerHandle,
    epub_sessions: Arc<EpubSessionManager>,
    remote_bearer_token: RwLock<Option<String>>,
    self_weak: OnceLock<Weak<Self>>,
    started_at: Instant,
}

impl ClientRuntime {
    /// Initializes the client runtime from disk without ever panicking or silently wiping bad data.
    pub async fn initialize(
        config_dir: impl Into<PathBuf>,
        capabilities: PlatformCapabilities,
        detected_locale: AppLocale,
        pdfium: Option<PdfiumHandle>,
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
        pdfium: Option<PdfiumHandle>,
        error_sink: Arc<dyn ErrorSink>,
        source_opener: Arc<dyn ImportSourceOpener>,
    ) -> Arc<Self> {
        let config_dir = config_dir.into();
        let config_store = ConfigStore::new(&config_dir);
        let reader_config =
            ReaderConfigStore::load_or_default(&config_dir, !capabilities.can_enumerate_system_fonts);
        let error_dispatcher = Arc::new(ErrorDispatcher::new(detected_locale, error_sink));
        let library_scheduler = LibrarySchedulerHandle::new(None);
        let eviction_handler = library_scheduler.eviction_handler();

        let (inner, initial_pool, initial_import_target, initial_bearer_token) =
            match config_store.load() {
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
                            latest_book_locators: HashMap::new(),
                            attached_cas_store: None,
                            attached_content_plane: None,
                            attached_sync_engine: None,
                            attached_lsm_store: None,
                        },
                        None,
                        None,
                        None,
                    )
                }
                Ok(maybe_cfg) => {
                    let is_first_launch = maybe_cfg.is_none();
                    let config = maybe_cfg.unwrap_or_else(|| ClientConfig::initial(detected_locale));
                    error_dispatcher.set_locale(config.locale);
                    let effective_root = config.effective_local_root(&capabilities);
                    match open_engine_workspace(
                        effective_root.clone(),
                        config.active_workspace,
                        &config,
                        pdfium.clone(),
                        eviction_handler,
                        library_scheduler.clone(),
                    )
                    .await
                    {
                        Ok(opened) => {
                            if is_first_launch
                                && let Err(err) = config_store.save_atomic(&config)
                            {
                                warn!(error = %err, "failed to persist initial client config");
                            }
                            info!(root = %effective_root.display(), "client engine workspace initialized");
                            (
                                RuntimeInner {
                                    config,
                                    state: ActiveRuntimeState::Ready(Box::new(opened.ready)),
                                    latest_book_locators: HashMap::new(),
                                    attached_cas_store: None,
                                    attached_content_plane: None,
                                    attached_sync_engine: None,
                                    attached_lsm_store: None,
                                },
                                Some(opened.attached_pool),
                                Some(opened.import_target),
                                opened.bearer_token,
                            )
                        }
                        Err(err) => {
                            let code = classify_local_startup_error(&err);
                            error!(root = %effective_root.display(), error = %err, "workspace startup failed");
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
                                    latest_book_locators: HashMap::new(),
                                    attached_cas_store: None,
                                    attached_content_plane: None,
                                    attached_sync_engine: None,
                                    attached_lsm_store: None,
                                },
                                None,
                                None,
                                None,
                            )
                        }
                    }
                }
            };

        let initial_bridge = match &inner.state {
            ActiveRuntimeState::Ready(ready)
                if ready.workspace_state.bound_identity().is_some() =>
            {
                Some((ready.engine_scheduler.clone(), ready.dirty_regions_tx.clone()))
            }
            ActiveRuntimeState::Ready(_)
            | ActiveRuntimeState::StartupFailed { .. }
            | ActiveRuntimeState::ShutDown => None,
        };
        if let Some(pool) = initial_pool {
            library_scheduler.attach_engine_pool(pool).await;
        }
        if let Some((engine_scheduler, dirty_regions_tx)) = initial_bridge {
            library_scheduler
                .bind_engine_scheduler(engine_scheduler, dirty_regions_tx)
                .await;
        }

        let initial_concurrency = inner.config.import_concurrency;
        let initial_locale = error_dispatcher.locale();
        let can_import_books = capabilities.can_import_books;
        let retain_completed_imports = capabilities.retain_completed_imports;
        let epub_sessions = Arc::new(EpubSessionManager::new());
        let sessions_for_evict = Arc::clone(&epub_sessions);
        let mut eviction_rx = library_scheduler.subscribe_book_evictions().await;
        tokio::spawn(async move {
            while let Some(notice) = eviction_rx.recv().await {
                sessions_for_evict.evict_notice(&notice);
            }
        });

        let (import_target_tx, import_target_rx) = watch::channel(initial_import_target);
        let import_manager = ImportManager::new(
            initial_concurrency,
            initial_locale,
            can_import_books,
            retain_completed_imports,
            Arc::clone(&error_dispatcher),
            source_opener,
            ImportTargetHandle::new(import_target_rx),
        );

        let runtime = Arc::new(Self {
            config_store,
            reader_config,
            capabilities,
            pdfium,
            error_dispatcher,
            lifecycle_lock: AsyncMutex::new(()),
            inner: RwLock::new(inner),
            import_manager,
            import_target_tx,
            library_scheduler,
            epub_sessions,
            remote_bearer_token: RwLock::new(initial_bearer_token),
            self_weak: OnceLock::new(),
            started_at: Instant::now(),
        });
        if runtime.self_weak.set(Arc::downgrade(&runtime)).is_err() {
            warn!("ClientRuntime self_weak already initialized");
        }
        runtime.start_status_and_auth_task_for_ready();
        runtime
    }

    pub fn import_manager(&self) -> &ImportManager {
        &self.import_manager
    }

    pub fn library_scheduler(&self) -> &LibrarySchedulerHandle {
        &self.library_scheduler
    }

    pub(crate) fn epub_sessions(&self) -> Arc<EpubSessionManager> {
        Arc::clone(&self.epub_sessions)
    }

    pub fn attach_cas_store(
        &self,
        cas_store: Arc<LocalCasStore>,
    ) -> Result<(), Arc<LocalCasStore>> {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if guard.attached_cas_store.is_some() {
            return Err(cas_store);
        }
        guard.attached_cas_store = Some(cas_store);
        Ok(())
    }

    pub fn cas_store(&self) -> Option<Arc<LocalCasStore>> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        if let Some(store) = guard.attached_cas_store.as_ref() {
            return Some(Arc::clone(store));
        }
        match &guard.state {
            ActiveRuntimeState::Ready(ready) => Some(Arc::clone(&ready.cas_store)),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => None,
        }
    }

    pub fn attach_content_plane(
        &self,
        content_plane: ContentPlaneClient,
    ) -> Result<(), ContentPlaneClient> {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if guard.attached_content_plane.is_some() {
            return Err(content_plane);
        }
        guard.attached_content_plane = Some(content_plane);
        Ok(())
    }

    pub fn set_remote_bearer_token(&self, bearer_token: Option<String>) {
        let mut guard = self
            .remote_bearer_token
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = bearer_token;
    }

    fn remote_bearer_token(&self) -> Option<String> {
        let guard = self
            .remote_bearer_token
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard.as_ref().filter(|token| !token.is_empty()).cloned()
    }

    pub fn attach_sync_engine(
        &self,
        sync_engine: SyncEngineHandle,
    ) -> Result<(), SyncEngineHandle> {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if guard.attached_sync_engine.is_some() {
            return Err(sync_engine);
        }
        guard.attached_sync_engine = Some(sync_engine);
        Ok(())
    }

    pub fn attach_lsm_store(
        &self,
        lsm_store: Arc<ClientLsmStore>,
    ) -> Result<(), Arc<ClientLsmStore>> {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if guard.attached_lsm_store.is_some() {
            return Err(lsm_store);
        }
        guard.attached_lsm_store = Some(lsm_store);
        Ok(())
    }

    fn device_id(&self) -> DeviceId {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard.config.device_id
    }

    fn active_sync_engine(&self) -> Option<SyncEngineHandle> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        if let Some(engine) = guard.attached_sync_engine.as_ref() {
            return Some(engine.clone());
        }
        match &guard.state {
            ActiveRuntimeState::Ready(ready) => Some(ready.sync_engine.clone()),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => None,
        }
    }

    fn active_content_client(&self) -> Option<ContentPlaneClient> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        if let Some(client) = guard.attached_content_plane.as_ref() {
            return Some(client.clone());
        }
        match &guard.state {
            ActiveRuntimeState::Ready(ready) => ready.content_client.clone(),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => None,
        }
    }

    fn attached_lsm_store(&self) -> Option<Arc<ClientLsmStore>> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard.attached_lsm_store.clone()
    }

    pub fn handle_book_eviction(&self, notice: &BookEvictionNotice) {
        self.epub_sessions.evict_notice(notice);
    }

    /// Force-flushes the closing tail `ProgressSample` (`is_closing_flush: true`) and
    /// `InteractionEventKind::SessionClose` bypassing `PROGRESS_SAMPLE_DEBOUNCE` before an
    /// evicted book's session and reader window/tab are torn down (`Rule G-9(3)` / `Rule D-9(3)`).
    pub async fn flush_evicted_book_tail(
        &self,
        book_id: BookId,
        current_locator: Option<&NavigationLocatorDto>,
        fraction: f64,
        reason: BookEvictionReason,
    ) {
        let Some(sync_engine) = self.active_sync_engine() else {
            return;
        };
        let locator = match current_locator.and_then(navigation_locator_from_dto) {
            Some(loc) => loc,
            None => {
                if let Some(lsm_store) = self.attached_lsm_store() {
                    match tokio::task::spawn_blocking(move || {
                        lsm_store.get_local_book_latest(book_id)
                    })
                    .await
                    {
                        Ok(Ok(Some(latest))) => latest.locator,
                        _ => {
                            self.remove_cached_book_locator(book_id);
                            return;
                        }
                    }
                } else {
                    match self.take_cached_book_locator(book_id) {
                        Some(loc) => loc,
                        None => return,
                    }
                }
            }
        };
        self.remove_cached_book_locator(book_id);
        let wall_time_ms = current_wall_timestamp();
        let mono_ms = u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        let monotonic_ms = MonotonicMillis::new(mono_ms);
        let Ok(tz_offset_min) = current_local_tz_offset() else {
            return;
        };
        let device_id = self.device_id();
        let session_id = SessionId::from_uuid(Uuid::now_v7());
        let progress_header = LocalTelemetryHeader {
            record_id: RecordId::from_uuid(Uuid::now_v7()),
            session_id,
            device_id,
            book_id,
            wall_time_ms,
            monotonic_ms,
            tz_offset_min,
        };
        let close_header = LocalTelemetryHeader {
            record_id: RecordId::from_uuid(Uuid::now_v7()),
            session_id,
            device_id,
            book_id,
            wall_time_ms,
            monotonic_ms,
            tz_offset_min,
        };
        let chapter_index = match current_locator {
            Some(NavigationLocatorDto::Epub { spine_index, .. }) => *spine_index,
            _ => None,
        };
        let clamped = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let Ok(progression) = BookProgression::try_new(clamped) else {
            return;
        };
        let progress_payload = TelemetryPayload::ProgressSample {
            locator,
            progression,
            chapter_index,
            render_mode: shiro_protocol::ReaderRenderMode::Paginated,
            visible_start_offset: None,
            visible_end_offset: None,
            is_closing_flush: true,
        };
        if let Err(err) = sync_engine
            .on_book_closed(book_id, (progress_header, progress_payload), close_header)
            .await
        {
            warn!(
                book_id = %book_id.as_uuid(),
                reason = ?reason,
                error = %err,
                "failed to flush closing tail telemetry for evicted book"
            );
        }
    }

    /// Reads the last local reading position directly from `ks_local_book_latest`
    /// without waiting for any remote network round-trip (`§1.2.4`).
    pub async fn get_local_book_resume(
        &self,
        book_id: BookId,
    ) -> Result<Option<BookLatestPositionDto>, CommandErrorPayload> {
        if let Some(lsm_store) = self.attached_lsm_store() {
            let latest = tokio::task::spawn_blocking(move || {
                lsm_store
                    .get_local_book_latest(book_id)
                    .map_err(ClientEngineError::from)
            })
            .await
            .map_err(|_| {
                self.error_dispatcher
                    .dispatch_operation(ErrorCode::CommonInternalServerError)
            })?
            .map_err(|err| self.dispatch_engine_error(err))?;
            return Ok(latest.as_ref().map(BookLatestPositionDto::from));
        }

        let sync_engine = self.require_sync_engine()?;
        let latest = sync_engine
            .on_book_opened(book_id)
            .await
            .map_err(|err| self.dispatch_engine_error(err))?;
        if let Some(pos) = latest.as_ref() {
            self.cache_book_locator(book_id, pos.locator.clone());
        }
        Ok(latest.as_ref().map(BookLatestPositionDto::from))
    }

    /// Queries remote cross-device reading progress bounded by
    /// `ValidatedRuntimeConfig::cross_device_progress_query_timeout`, silently returning `Ok(None)`
    /// when unbound, offline, or timed out (`Rule D-9(4)`).
    pub async fn query_cross_device_progress(
        &self,
        book_id: BookId,
    ) -> Result<Option<CrossDeviceProgressPromptDto>, CommandErrorPayload> {
        let (sync_engine, timeout_duration) = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            match &guard.state {
                ActiveRuntimeState::Ready(ready) => {
                    if matches!(ready.workspace_state, WorkspaceState::UnboundLocal { .. })
                        && guard.attached_sync_engine.is_none()
                    {
                        return Ok(None);
                    }
                    let engine = guard
                        .attached_sync_engine
                        .clone()
                        .unwrap_or_else(|| ready.sync_engine.clone());
                    (
                        engine,
                        ready.runtime_cfg.cross_device_progress_query_timeout().get(),
                    )
                }
                ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => {
                    return Err(self
                        .error_dispatcher
                        .dispatch_operation(ErrorCode::RuntimeNotReady));
                }
            }
        };

        match tokio::time::timeout(
            timeout_duration,
            sync_engine.query_cross_device_progress(book_id),
        )
        .await
        {
            Ok(Ok(Some(prompt))) => Ok(Some(CrossDeviceProgressPromptDto::from(&prompt))),
            Ok(Ok(None)) => Ok(None),
            Ok(Err(ClientEngineError::WorkspaceNotBound)) => Ok(None),
            Ok(Err(ClientEngineError::Transport { .. })) => Ok(None),
            Err(_elapsed) => Ok(None),
            Ok(Err(err)) => Err(self.dispatch_engine_error(err)),
        }
    }

    pub async fn record_telemetry_event(
        &self,
        input: TelemetryEventInputDto,
    ) -> Result<(), CommandErrorPayload> {
        let sync_engine = self.require_sync_engine()?;
        let book_id = parse_book_id(&self.error_dispatcher, &input.book_id)?;
        let session_id = parse_session_id(&self.error_dispatcher, &input.session_id)?;
        let tz_offset_min = current_local_tz_offset().map_err(|err| {
            self.error_dispatcher
                .dispatch_operation(err.error_code())
        })?;
        if let TelemetryPayload::ProgressSample { locator, .. } = &input.payload {
            self.cache_book_locator(book_id, locator.clone());
        }
        let header = LocalTelemetryHeader {
            record_id: RecordId::from_uuid(Uuid::now_v7()),
            device_id: self.device_id(),
            session_id,
            book_id,
            wall_time_ms: current_wall_timestamp(),
            tz_offset_min,
            monotonic_ms: MonotonicMillis::new(input.monotonic_ms),
        };
        sync_engine
            .record_telemetry(header, input.payload)
            .await
            .map_err(|err| self.dispatch_engine_error(err))
    }

    pub async fn flush_book_close_telemetry(
        &self,
        book_id: BookId,
        tail: TelemetryEventInputDto,
    ) -> Result<(), CommandErrorPayload> {
        let sync_engine = self.require_sync_engine()?;
        let session_id = parse_session_id(&self.error_dispatcher, &tail.session_id)?;
        let tz_offset_min = current_local_tz_offset().map_err(|err| {
            self.error_dispatcher
                .dispatch_operation(err.error_code())
        })?;
        self.remove_cached_book_locator(book_id);
        let wall_time_ms = current_wall_timestamp();
        let monotonic_ms = MonotonicMillis::new(tail.monotonic_ms);
        let device_id = self.device_id();

        let tail_header = LocalTelemetryHeader {
            record_id: RecordId::from_uuid(Uuid::now_v7()),
            device_id,
            session_id,
            book_id,
            wall_time_ms,
            tz_offset_min,
            monotonic_ms,
        };
        let close_header = LocalTelemetryHeader {
            record_id: RecordId::from_uuid(Uuid::now_v7()),
            device_id,
            session_id,
            book_id,
            wall_time_ms,
            tz_offset_min,
            monotonic_ms,
        };
        let payload = match tail.payload {
            TelemetryPayload::ProgressSample {
                locator,
                chapter_index,
                progression,
                visible_start_offset,
                visible_end_offset,
                render_mode,
                ..
            } => TelemetryPayload::ProgressSample {
                locator,
                chapter_index,
                progression,
                visible_start_offset,
                visible_end_offset,
                render_mode,
                is_closing_flush: true,
            },
            other => other,
        };
        sync_engine
            .on_book_closed(book_id, (tail_header, payload), close_header)
            .await
            .map_err(|err| self.dispatch_engine_error(err))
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
        let (
            phase,
            active_library_root,
            startup_error,
            workspace_binding,
            sync_status,
            conflict_inbox_count,
        ) = match &guard.state {
            ActiveRuntimeState::Ready(ready) => {
                let binding = WorkspaceBindingDto::from_workspace_state(
                    &ready.workspace_state,
                    ready.active_server_url.clone(),
                );
                let sync_snapshot = ready.sync_status_rx.borrow().clone();
                let inbox_count = ready.conflict_inbox_count.load(Ordering::Relaxed);
                (
                    StartupPhase::Ready,
                    Some(ready.library_root.display().to_string()),
                    None,
                    binding,
                    SyncStatusDto::from(sync_snapshot),
                    inbox_count,
                )
            }
            ActiveRuntimeState::StartupFailed { diagnostic, .. } => (
                StartupPhase::StartupFailed,
                None,
                Some(diagnostic.clone()),
                workspace_binding_from_config(&guard.config),
                SyncStatusDto::from(SyncConnectionSnapshot::OfflineLocalOnly),
                0,
            ),
            ActiveRuntimeState::ShutDown => (
                StartupPhase::StartupFailed,
                None,
                None,
                workspace_binding_from_config(&guard.config),
                SyncStatusDto::from(SyncConnectionSnapshot::OfflineLocalOnly),
                0,
            ),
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
            workspace_binding,
            sync_status,
            conflict_inbox_count,
        }
    }

    pub fn sync_status(&self) -> SyncStatusDto {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        if let Some(engine) = guard.attached_sync_engine.as_ref() {
            return SyncStatusDto::from(engine.status_receiver().borrow().clone());
        }
        match &guard.state {
            ActiveRuntimeState::Ready(ready) => {
                SyncStatusDto::from(ready.sync_status_rx.borrow().clone())
            }
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => {
                SyncStatusDto::from(SyncConnectionSnapshot::OfflineLocalOnly)
            }
        }
    }

    pub async fn trigger_sync_now(&self) -> Result<(), CommandErrorPayload> {
        let sync_engine = self.require_sync_engine()?;
        self.maybe_refresh_expiring_bound_token().await;
        sync_engine
            .trigger_sync_cycle()
            .await
            .map_err(|err| self.dispatch_engine_error(err))
    }

    pub async fn list_conflict_inbox(
        &self,
    ) -> Result<Vec<ConflictInboxItemDto>, CommandErrorPayload> {
        let read_pool = self.ready_read_pool()?;
        let rows = query_conflict_inbox(&read_pool)
            .await
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let items: Vec<ConflictInboxItemDto> = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            if let ActiveRuntimeState::Ready(ready) = &guard.state {
                let dismissed = ready.dismissed_conflicts_tx.borrow();
                let filtered: Vec<ConflictInboxItemDto> = rows
                    .iter()
                    .filter(|row| !dismissed.contains(&row.command_id))
                    .map(ConflictInboxItemDto::from)
                    .collect();
                ready
                    .conflict_inbox_count
                    .store(filtered.len(), Ordering::Relaxed);
                filtered
            } else {
                rows.iter().map(ConflictInboxItemDto::from).collect()
            }
        };
        Ok(items)
    }

    pub async fn dismiss_conflict_inbox_item(
        &self,
        command_id: CommandId,
        target_cmd_id: CommandId,
    ) -> Result<(), CommandErrorPayload> {
        let _ = command_id;
        let read_pool = self.ready_read_pool()?;
        let rows = query_conflict_inbox(&read_pool)
            .await
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let (filtered, meta_path, dismissed_snapshot) = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            let ActiveRuntimeState::Ready(ready) = &guard.state else {
                return Err(self
                    .error_dispatcher
                    .dispatch_operation(ErrorCode::RuntimeNotReady));
            };
            ready.dismissed_conflicts_tx.send_modify(|dismissed| {
                dismissed.insert(target_cmd_id);
            });
            let dismissed = ready.dismissed_conflicts_tx.borrow();
            let filtered: Vec<ConflictInboxItemDto> = rows
                .iter()
                .filter(|row| !dismissed.contains(&row.command_id))
                .map(ConflictInboxItemDto::from)
                .collect();
            ready
                .conflict_inbox_count
                .store(filtered.len(), Ordering::Relaxed);
            (
                filtered,
                ready.workspace_meta_path.clone(),
                dismissed.clone(),
            )
        };
        if let Err(err) = update_workspace_local_meta(&meta_path, |meta| {
            meta.dismissed_conflicts = dismissed_snapshot;
        }) {
            warn!(
                path = %meta_path.display(),
                error = %err,
                "failed to persist dismissed conflict inbox entry"
            );
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }
        self.library_scheduler
            .publish_notification(WireClientNotificationEvent::ConflictInboxUpdated(filtered))
            .await;
        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Remote Server Discovery, Binding & Workspace Switching (Rule G-2(1))
    // -------------------------------------------------------------------------

    pub async fn discover_server(
        &self,
        server_url: String,
    ) -> Result<ServerDiscoveryDto, CommandErrorPayload> {
        let normalized_url = normalize_server_url(&server_url)
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        let cas_store = self.cas_store_or_open_from_config()?;
        let limits = default_content_plane_limits()
            .map_err(|err| self.dispatch_engine_error(err))?;
        let client = ContentPlaneClient::new(normalized_url.clone(), cas_store, limits)
            .map_err(|err| self.dispatch_engine_error(err))?;
        let system_info = client
            .fetch_system_info()
            .await
            .map_err(|err| self.dispatch_engine_error(err))?;
        Ok(ServerDiscoveryDto {
            server_url: normalized_url,
            system_info,
        })
    }

    pub async fn login_and_bind_workspace(
        &self,
        command_id: CommandId,
        input: LoginInputDto,
    ) -> Result<BootstrapStateDto, CommandErrorPayload> {
        let _ = command_id;
        let _lifecycle = self.lifecycle_lock.lock().await;

        let normalized_url = normalize_server_url(&input.server_url)
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        let username = UserName::parse(input.username)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let device_model = DeviceModel::parse(input.device_model)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let _device_alias = input
            .device_alias
            .map(DeviceAlias::parse)
            .transpose()
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;

        let (mut next_config, was_unbound_local) = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            let was_local = matches!(
                &guard.state,
                ActiveRuntimeState::Ready(ready)
                    if matches!(ready.workspace_state, WorkspaceState::UnboundLocal { .. })
            );
            (guard.config.clone(), was_local)
        };

        let cas_store = self.cas_store_or_open_from_config()?;
        let limits = default_content_plane_limits()
            .map_err(|err| self.dispatch_engine_error(err))?;
        let probe_client = ContentPlaneClient::new(normalized_url.clone(), cas_store, limits)
            .map_err(|err| self.dispatch_engine_error(err))?;
        let sys_info = probe_client
            .fetch_system_info()
            .await
            .map_err(|err| self.dispatch_engine_error(err))?;

        let login_req = LoginRequestDto {
            username,
            password: input.password,
            device_id: next_config.device_id,
            device_model: device_model.clone(),
            platform: current_client_platform(),
        };
        let auth = probe_client
            .login(&login_req)
            .await
            .map_err(|err| self.dispatch_engine_error(err))?;
        if auth.server_id != sys_info.server_id {
            return Err(self.dispatch_engine_error(ClientEngineError::ServerIdMismatch {
                expected: sys_info.server_id,
                actual: auth.server_id,
            }));
        }
        let login_client_exp_ms = resolve_client_token_expires_at_ms(
            &auth.access_token,
            auth.access_expires_at,
            current_wall_timestamp().as_millis(),
        );

        next_config.upsert_server_profile(HostServerProfile {
            server_id: auth.server_id,
            user_id: auth.user_id,
            session_id: auth.session_id,
            server_url: normalized_url,
            access_token: Some(auth.access_token.clone()),
            refresh_token: Some(auth.refresh_token.clone()),
        });
        next_config.active_workspace = PersistedWorkspaceSelection::BoundRemote {
            server_id: auth.server_id,
            user_id: auth.user_id,
        };

        let effective_root = next_config.effective_local_root(&self.capabilities);
        let prev_ready = self.take_ready_state();
        if let Some(old_ready) = prev_ready {
            self.drain_and_shutdown_ready_state(old_ready).await;
        }

        let driver_cfg = default_sqlite_driver_config()
            .map_err(|err| self.dispatch_engine_error(err))?;
        let workspaces_root = effective_root.join("workspaces");
        let bound_workspace = if was_unbound_local {
            let local_ws = WorkspaceHandle::open_local(&workspaces_root, &driver_cfg)
                .await
                .map_err(|err| self.dispatch_engine_error(err))?;
            local_ws
                .upgrade_local_to_bound(&workspaces_root, auth.server_id, auth.user_id, &driver_cfg)
                .await
                .map_err(|err| self.dispatch_engine_error(err))?
        } else {
            WorkspaceHandle::open_bound(
                &workspaces_root,
                auth.server_id,
                auth.user_id,
                &driver_cfg,
            )
            .await
            .map_err(|err| self.dispatch_engine_error(err))?
        };

        if let Err(err) = self.config_store.save_atomic(&next_config) {
            error!(error = %err, "failed to persist bound workspace profile");
            if let Err(cp_err) = bound_workspace.close_and_checkpoint().await {
                warn!(error = %cp_err, "failed to close workspace after config save failure");
            }
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let opened = assemble_engine_workspace(WorkspaceAssemblyInput {
            library_root: effective_root,
            workspace: bound_workspace,
            config: &next_config,
            pdfium: self.pdfium.clone(),
            eviction_handler: self.library_scheduler.eviction_handler(),
            library_scheduler: self.library_scheduler.clone(),
            explicit_device_model: Some(device_model),
            explicit_access_expires_at: Some(Timestamp::from_millis(login_client_exp_ms)),
        })
        .await
        .map_err(|err| self.dispatch_engine_error(err))?;

        if let Err(err) = opened.ready.sync_engine.trigger_sync_cycle().await {
            warn!(error = %err, "failed to trigger initial sync cycle after login");
        }
        self.install_opened_workspace(next_config, opened).await;

        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(state)
    }

    pub async fn logout_to_local_workspace(
        &self,
        command_id: CommandId,
    ) -> Result<BootstrapStateDto, CommandErrorPayload> {
        let _ = command_id;
        let _lifecycle = self.lifecycle_lock.lock().await;

        let (mut next_config, remote_logout_ctx) = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            let logout_ctx = match &guard.state {
                ActiveRuntimeState::Ready(ready) => match (
                    ready.content_client.clone(),
                    ready.active_session_id,
                    self.remote_bearer_token(),
                ) {
                    (Some(client), Some(session_id), Some(token)) => {
                        Some((client, session_id, token))
                    }
                    _ => None,
                },
                ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => None,
            };
            (guard.config.clone(), logout_ctx)
        };

        if let Some((client, session_id, token)) = remote_logout_ctx
            && let Err(err) = client
                .logout(&token, &LogoutRequestDto { session_id })
                .await
        {
            warn!(error = %err, "remote logout request failed; continuing local workspace switch");
        }

        if let PersistedWorkspaceSelection::BoundRemote { server_id, user_id } =
            next_config.active_workspace
            && let Some(profile) = next_config
                .server_profiles
                .iter_mut()
                .find(|p| p.server_id == server_id && p.user_id == user_id)
        {
            profile.access_token = None;
            profile.refresh_token = None;
        }
        next_config.active_workspace = PersistedWorkspaceSelection::UnboundLocal;

        let effective_root = next_config.effective_local_root(&self.capabilities);
        let prev_ready = self.take_ready_state();
        if let Some(old_ready) = prev_ready {
            self.drain_and_shutdown_ready_state(old_ready).await;
        }
        self.set_remote_bearer_token(None);

        if let Err(err) = self.config_store.save_atomic(&next_config) {
            error!(error = %err, "failed to persist logout workspace selection");
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let opened = open_engine_workspace(
            effective_root,
            PersistedWorkspaceSelection::UnboundLocal,
            &next_config,
            self.pdfium.clone(),
            self.library_scheduler.eviction_handler(),
            self.library_scheduler.clone(),
        )
        .await
        .map_err(|err| self.dispatch_engine_error(err))?;

        self.install_opened_workspace(next_config, opened).await;
        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(state)
    }

    pub async fn switch_workspace(
        &self,
        command_id: CommandId,
        target: PersistedWorkspaceSelection,
    ) -> Result<BootstrapStateDto, CommandErrorPayload> {
        let _ = command_id;
        let _lifecycle = self.lifecycle_lock.lock().await;

        let mut next_config = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            guard.config.clone()
        };
        next_config.active_workspace = target;
        let effective_root = next_config.effective_local_root(&self.capabilities);

        let prev_ready = self.take_ready_state();
        if let Some(old_ready) = prev_ready {
            self.drain_and_shutdown_ready_state(old_ready).await;
        }

        let opened = open_engine_workspace(
            effective_root,
            target,
            &next_config,
            self.pdfium.clone(),
            self.library_scheduler.eviction_handler(),
            self.library_scheduler.clone(),
        )
        .await
        .map_err(|err| self.dispatch_engine_error(err))?;

        if let Err(err) = self.config_store.save_atomic(&next_config) {
            error!(error = %err, "failed to persist switched workspace selection");
            self.drain_and_shutdown_ready_state(opened.ready).await;
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        self.install_opened_workspace(next_config, opened).await;
        let state = self.bootstrap_state();
        self.error_dispatcher.emit_runtime_state(&state);
        Ok(state)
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
    /// locale/theme selection made on the recovery screen) and opens the default local workspace.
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
        let opened = match open_engine_workspace(
            effective_root.clone(),
            next_config.active_workspace,
            &next_config,
            self.pdfium.clone(),
            self.library_scheduler.eviction_handler(),
            self.library_scheduler.clone(),
        )
        .await
        {
            Ok(opened) => opened,
            Err(err) => {
                let code = classify_local_startup_error(&err);
                warn!(
                    root = %effective_root.display(),
                    error = %err,
                    "reset corrupted settings failed to open default local workspace"
                );
                return Err(self.error_dispatcher.dispatch_operation(code));
            }
        };

        if let Err(err) = self.config_store.save_atomic(&next_config) {
            error!(error = %err, "failed to save reset client config");
            self.drain_and_shutdown_ready_state(opened.ready).await;
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let applied_locale = next_config.locale;
        let prev_ready = self.take_ready_state();
        if let Some(old_ready) = prev_ready {
            self.drain_and_shutdown_ready_state(old_ready).await;
        }
        self.install_opened_workspace(next_config, opened).await;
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

        let opened = match open_engine_workspace(
            new_root.clone(),
            next_config.active_workspace,
            &next_config,
            self.pdfium.clone(),
            self.library_scheduler.eviction_handler(),
            self.library_scheduler.clone(),
        )
        .await
        {
            Ok(opened) => opened,
            Err(err) => {
                let code = classify_local_startup_error(&err);
                warn!(root = %new_root.display(), error = %err, "repair local library root failed");
                return Err(self.error_dispatcher.dispatch_operation(code));
            }
        };

        next_config.local_library_root = Some(new_root);

        if let Err(err) = self.config_store.save_atomic(&next_config) {
            error!(error = %err, "failed to save repaired library root");
            self.drain_and_shutdown_ready_state(opened.ready).await;
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ConfigSaveFailed));
        }

        let prev_ready = self.take_ready_state();
        if let Some(old_ready) = prev_ready {
            self.drain_and_shutdown_ready_state(old_ready).await;
        }
        self.install_opened_workspace(next_config, opened).await;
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
        match open_engine_workspace(
            target_root.clone(),
            config_snapshot.active_workspace,
            &config_snapshot,
            self.pdfium.clone(),
            self.library_scheduler.eviction_handler(),
            self.library_scheduler.clone(),
        )
        .await
        {
            Ok(opened) => {
                if (persist_recovered_default || !self.config_store.exists())
                    && let Err(err) = self.config_store.save_atomic(&config_snapshot)
                {
                    warn!(error = %err, "failed to persist recovered client config");
                }
                let prev_ready = self.take_ready_state();
                if let Some(old_ready) = prev_ready {
                    self.drain_and_shutdown_ready_state(old_ready).await;
                }
                self.install_opened_workspace(config_snapshot, opened).await;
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
                self.import_target_tx.send_replace(None);
                Err(paired.command)
            }
        }
    }

    /// Drains active import workers, detaches scheduler/read pools, and triggers
    /// `SyncEngineHandle::shutdown()` (`ClientLsmStore::close_and_drain()` + WAL checkpoint).
    pub async fn shutdown(&self) {
        let _lifecycle = self.lifecycle_lock.lock().await;
        self.import_manager().abort_all_and_drain().await;
        self.import_target_tx.send_replace(None);
        let prev_ready = self.take_ready_state();
        if let Some(old_ready) = prev_ready {
            self.drain_and_shutdown_ready_state(old_ready).await;
        } else {
            self.library_scheduler.detach_engine_pool().await;
        }
    }

    fn take_ready_state(&self) -> Option<ReadyEngineState> {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let prev = std::mem::replace(&mut guard.state, ActiveRuntimeState::ShutDown);
        self.epub_sessions.clear_all();
        match prev {
            ActiveRuntimeState::Ready(ready) => Some(*ready),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => None,
        }
    }

    async fn install_opened_workspace(
        &self,
        next_config: ClientConfig,
        opened: OpenedEngineWorkspace,
    ) {
        let remote_bridge = opened
            .ready
            .workspace_state
            .bound_identity()
            .is_some()
            .then(|| {
                (
                    opened.ready.engine_scheduler.clone(),
                    opened.ready.dirty_regions_tx.clone(),
                )
            });
        self.set_remote_bearer_token(opened.bearer_token);
        {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            guard.config = next_config;
            guard.latest_book_locators.clear();
            guard.state = ActiveRuntimeState::Ready(Box::new(opened.ready));
        }
        self.import_target_tx
            .send_replace(Some(opened.import_target));
        self.library_scheduler
            .attach_engine_pool(opened.attached_pool)
            .await;
        if let Some((engine_scheduler, dirty_regions_tx)) = remote_bridge {
            self.library_scheduler
                .bind_engine_scheduler(engine_scheduler, dirty_regions_tx)
                .await;
        }
        self.start_status_and_auth_task_for_ready();
    }

    async fn drain_and_shutdown_ready_state(&self, mut old_ready: ReadyEngineState) {
        self.import_target_tx.send_replace(None);
        self.library_scheduler.detach_engine_pool().await;
        if let Some(task) = old_ready.status_refresh_task.take() {
            task.abort();
        }
        if let Err(err) = old_ready.engine_scheduler.shutdown().await {
            warn!(error = %err, "engine scheduler shutdown failed");
        }
        if let Some(task) = old_ready.notification_task.take() {
            task.abort();
        }
        if let Some(task) = old_ready.scheduler_task.take()
            && let Err(err) = task.await
        {
            warn!(error = %err, "engine scheduler task join failed");
        }
        drop(old_ready.dirty_regions_tx);
        drop(old_ready.read_pool);
        drop(old_ready.content_client);
        drop(old_ready.sync_status_rx);

        if let Err(err) = old_ready.sync_engine.shutdown().await {
            warn!(error = %err, "sync engine shutdown and WAL checkpoint failed");
        }
        drop(old_ready.sync_engine);
        if let Some(task) = old_ready.sync_task.take()
            && let Err(err) = task.await
        {
            warn!(error = %err, "sync engine task join failed");
        }
    }

    fn cache_book_locator(&self, book_id: BookId, locator: NavigationLocator) {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        guard.latest_book_locators.insert(book_id, locator);
    }

    fn take_cached_book_locator(&self, book_id: BookId) -> Option<NavigationLocator> {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        guard.latest_book_locators.remove(&book_id)
    }

    fn remove_cached_book_locator(&self, book_id: BookId) {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        guard.latest_book_locators.remove(&book_id);
    }

    fn start_status_and_auth_task_for_ready(&self) {
        let Some(runtime_weak) = self.self_weak.get().cloned() else {
            return;
        };
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let ActiveRuntimeState::Ready(ready) = &mut guard.state else {
            return;
        };
        if let Some(old) = ready.status_refresh_task.take() {
            old.abort();
        }
        let ctx = StatusAuthTaskCtx {
            runtime_weak,
            library_scheduler: self.library_scheduler.clone(),
            sync_status_rx: ready.sync_status_rx.clone(),
            sync_engine: ready.sync_engine.clone(),
            content_client: ready.content_client.clone(),
            workspace_state: ready.workspace_state.clone(),
            workspace_meta_path: ready.workspace_meta_path.clone(),
            initial_expires_at_ms: ready.access_expires_at_ms,
        };
        ready.status_refresh_task = Some(tokio::spawn(run_status_and_auth_refresh_loop(ctx)));
    }

    fn read_bound_profile_flags(
        &self,
        workspace_state: &WorkspaceState,
    ) -> Option<(bool, bool)> {
        let (server_id, user_id) = workspace_state.bound_identity()?;
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        let profile = guard.config.find_server_profile(server_id, user_id)?;
        Some((profile.access_token.is_some(), profile.refresh_token.is_some()))
    }

    fn read_ready_access_expires_at_ms(
        &self,
        workspace_state: &WorkspaceState,
    ) -> Option<i64> {
        let (server_id, user_id) = workspace_state.bound_identity()?;
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        match &guard.state {
            ActiveRuntimeState::Ready(ready)
                if ready.workspace_state.bound_identity() == Some((server_id, user_id)) =>
            {
                ready.access_expires_at_ms
            }
            ActiveRuntimeState::Ready(_)
            | ActiveRuntimeState::StartupFailed { .. }
            | ActiveRuntimeState::ShutDown => None,
        }
    }

    fn read_bound_refresh_target(
        &self,
        workspace_state: &WorkspaceState,
    ) -> Option<BoundRefreshTarget> {
        let (server_id, user_id) = workspace_state.bound_identity()?;
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard
            .config
            .find_server_profile(server_id, user_id)
            .and_then(|p| p.refresh_token.clone())
            .map(|refresh_token| BoundRefreshTarget {
                server_id,
                user_id,
                device_id: guard.config.device_id,
                refresh_token,
            })
    }

    async fn rotate_and_persist_bound_tokens(
        &self,
        content_client: &ContentPlaneClient,
        sync_engine: &SyncEngineHandle,
        workspace_meta_path: &Path,
        target: BoundRefreshTarget,
    ) -> Result<i64, ClientEngineError> {
        let req = RefreshTokenRequestDto {
            refresh_token: target.refresh_token,
            device_id: target.device_id,
        };
        let pair = content_client.refresh_token(&req).await?;
        let next_exp_ms = resolve_client_token_expires_at_ms(
            &pair.access_token,
            pair.access_expires_at,
            current_wall_timestamp().as_millis(),
        );
        let config_to_save = {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard
                .config
                .find_server_profile(target.server_id, target.user_id)
                .cloned()
            {
                guard.config.upsert_server_profile(HostServerProfile {
                    server_id: pair.server_id,
                    user_id: pair.user_id,
                    session_id: pair.session_id,
                    server_url: existing.server_url,
                    access_token: Some(pair.access_token.clone()),
                    refresh_token: Some(pair.refresh_token.clone()),
                });
            }
            if let ActiveRuntimeState::Ready(ready) = &mut guard.state
                && ready.workspace_state.bound_identity() == Some((target.server_id, target.user_id))
            {
                ready.active_session_id = Some(pair.session_id);
                ready.access_expires_at_ms = Some(next_exp_ms);
            }
            guard.config.clone()
        };
        if let Err(err) = self.config_store.save_atomic(&config_to_save) {
            warn!(error = %err, "failed to persist rotated refresh/access tokens");
        }
        if let Err(err) = update_workspace_local_meta(workspace_meta_path, |meta| {
            meta.access_expires_at_ms = Some(next_exp_ms);
        }) {
            warn!(error = %err, "failed to persist rotated access token expiry");
        }
        self.set_remote_bearer_token(Some(pair.access_token.clone()));
        sync_engine.update_bearer_token(pair.access_token).await?;
        Ok(next_exp_ms)
    }

    async fn maybe_refresh_expiring_bound_token(&self) {
        let maybe_req = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            let ActiveRuntimeState::Ready(ready) = &guard.state else {
                return;
            };
            let Some((server_id, user_id)) = ready.workspace_state.bound_identity() else {
                return;
            };
            let Some(client) = ready.content_client.clone() else {
                return;
            };
            let Some(profile) = guard.config.find_server_profile(server_id, user_id) else {
                return;
            };
            let now_ms = current_wall_timestamp().as_millis();
            let resolved_expires_at_ms = ready.access_expires_at_ms.or_else(|| {
                profile
                    .access_token
                    .as_deref()
                    .and_then(extract_jwt_expires_at_ms)
            });
            let needs_refresh = profile.access_token.is_none()
                || resolved_expires_at_ms.is_none_or(|exp| {
                    now_ms.saturating_add(ACCESS_TOKEN_REFRESH_LEAD_MS) >= exp
                });
            if !needs_refresh {
                return;
            }
            let Some(refresh_token) = profile.refresh_token.clone() else {
                return;
            };
            Some((
                client,
                BoundRefreshTarget {
                    server_id,
                    user_id,
                    device_id: guard.config.device_id,
                    refresh_token,
                },
                ready.sync_engine.clone(),
                ready.workspace_meta_path.clone(),
            ))
        };
        if let Some((client, target, sync_engine, meta_path)) = maybe_req
            && let Err(err) = self
                .rotate_and_persist_bound_tokens(&client, &sync_engine, &meta_path, target)
                .await
        {
            warn!(error = %err, "proactive bound token refresh before sync failed");
        }
    }

    fn cas_store_or_open_from_config(&self) -> Result<Arc<LocalCasStore>, CommandErrorPayload> {
        if let Some(store) = self.cas_store() {
            return Ok(store);
        }
        let root = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            guard.config.effective_local_root(&self.capabilities)
        };
        LocalCasStore::open_or_create(root.join("cas"), root.join("staging"), root.join("covers"))
            .map(Arc::new)
            .map_err(|err| self.dispatch_engine_error(err))
    }

    fn require_ready_session_token(&self) -> Result<SessionGuardToken, CommandErrorPayload> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        match guard.state {
            ActiveRuntimeState::Ready(_) => Ok(self.epub_sessions.snapshot_token()),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::RuntimeNotReady)),
        }
    }

    fn ready_read_pool(&self) -> Result<ClientReadPool, CommandErrorPayload> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        match &guard.state {
            ActiveRuntimeState::Ready(ready) => Ok(ready.read_pool.clone()),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::RuntimeNotReady)),
        }
    }

    fn require_sync_engine(&self) -> Result<SyncEngineHandle, CommandErrorPayload> {
        self.active_sync_engine().ok_or_else(|| {
            self.error_dispatcher
                .dispatch_operation(ErrorCode::RuntimeNotReady)
        })
    }

    fn require_cas_store(&self) -> Result<Arc<LocalCasStore>, CommandErrorPayload> {
        self.cas_store().ok_or_else(|| {
            self.error_dispatcher
                .dispatch_operation(ErrorCode::RuntimeNotReady)
        })
    }

    fn dispatch_engine_error(&self, err: ClientEngineError) -> CommandErrorPayload {
        self.error_dispatcher.dispatch_operation(err.error_code())
    }

    fn ready_dirty_regions_tx(&self) -> Option<mpsc::Sender<Vec<RegionKind>>> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        match &guard.state {
            ActiveRuntimeState::Ready(ready) => Some(ready.dirty_regions_tx.clone()),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => None,
        }
    }

    async fn apply_local_write_side_effects(
        &self,
        commands: &[LibraryCommand],
        outcome: &LocalWriteOutcome,
    ) {
        if let Some(notice) = outcome.eviction_notice.as_ref() {
            self.epub_sessions.evict_notice(notice);
        }
        let regions = dirty_regions_for_commands(commands, outcome);
        if !regions.is_empty()
            && let Some(tx) = self.ready_dirty_regions_tx()
            && let Err(err) = tx.send(regions).await
        {
            warn!(error = %err, "failed to enqueue dirty regions after local write");
        }
    }

    async fn submit_single_command(
        &self,
        command_id: CommandId,
        command: LibraryCommand,
    ) -> Result<(), CommandErrorPayload> {
        let sync_engine = self.require_sync_engine()?;
        let cmd_for_regions = command.clone();
        let outcome = sync_engine
            .submit_local_command(command_id, command)
            .await
            .map_err(|err| self.dispatch_engine_error(err))?;
        self.apply_local_write_side_effects(&[cmd_for_regions], &outcome)
            .await;
        Ok(())
    }

    async fn submit_fanout_batch(
        &self,
        command_id: CommandId,
        commands: Vec<LibraryCommand>,
    ) -> Result<(), CommandErrorPayload> {
        let mut iter = commands.into_iter();
        let Some(first) = iter.next() else {
            return Ok(());
        };
        let rest: Vec<LibraryCommand> = iter.collect();
        if rest.is_empty() {
            return self.submit_single_command(command_id, first).await;
        }
        let mut batch = Vec::with_capacity(rest.len().saturating_add(1));
        let mut cmds_for_regions = Vec::with_capacity(rest.len().saturating_add(1));
        cmds_for_regions.push(first.clone());
        batch.push((command_id, first));
        for cmd in rest {
            cmds_for_regions.push(cmd.clone());
            batch.push((CommandId::from_uuid(Uuid::now_v7()), cmd));
        }
        let sync_engine = self.require_sync_engine()?;
        let outcome = sync_engine
            .submit_fanout_commands(batch)
            .await
            .map_err(|err| self.dispatch_engine_error(err))?;
        self.apply_local_write_side_effects(&cmds_for_regions, &outcome)
            .await;
        Ok(())
    }

    pub fn ensure_ready(&self) -> Result<(), ErrorCode> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        match guard.state {
            ActiveRuntimeState::Ready(_) => Ok(()),
            ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => {
                Err(ErrorCode::RuntimeNotReady)
            }
        }
    }

    pub fn ensure_library_ready(&self, operation_id: &str) -> Result<(), CommandErrorPayload> {
        self.ensure_ready().map_err(|code| {
            self.error_dispatcher
                .dispatch(code, operation_id, None)
                .command
        })
    }

    // -------------------------------------------------------------------------
    // Bookshelf, Navigation & Metadata Operations (Write Path A via L5)
    // -------------------------------------------------------------------------

    /// Extracts book navigation (linear units + TOC tree) strictly from the bounded `[42..42+size)`
    /// container payload in `LocalCasStore` (PDF via `PdfiumHandle`, EPUB via `rbook` lenient mode).
    pub async fn get_book_navigation(
        &self,
        id: String,
    ) -> Result<BookNavigationOutput, CommandErrorPayload> {
        let book_id = parse_book_id(&self.error_dispatcher, &id)?;
        let read_pool = self.ready_read_pool()?;
        let cas_store = self.require_cas_store()?;

        let detail = query_book_detail(&read_pool, book_id)
            .await
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let Some(detail) = detail else {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::BookNotFound));
        };

        let card = detail.card;
        match card.book_type {
            BookType::Pdf => {
                self.ensure_book_file_exists_hash(card.file_hash)?;
                let cas_path = cas_store.container_path(card.file_hash);
                let Some(pdfium) = self.pdfium.as_ref() else {
                    return Ok(build_pdf_navigation_fallback(card.page_count.as_u32()));
                };
                let pdf_nav = pdfium
                    .extract_container_navigation(cas_path)
                    .await
                    .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
                Ok(map_pdf_navigation_output(&pdf_nav))
            }
            BookType::Epub => {
                let file_hash = card.file_hash;
                tokio::task::spawn_blocking(move || {
                    extract_epub_navigation_bounded(&cas_store, file_hash)
                })
                .await
                .map_err(|_| {
                    self.error_dispatcher
                        .dispatch_operation(ErrorCode::CommonInternalServerError)
                })?
                .map_err(|code| self.error_dispatcher.dispatch_operation(code))
            }
        }
    }

    pub async fn rename_book_with_cmd(
        &self,
        command_id: CommandId,
        book_id: BookId,
        title: String,
    ) -> Result<(), CommandErrorPayload> {
        let parsed_title = BookTitle::parse(title)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::SetBookTitle {
                book_id,
                title: parsed_title,
            },
        )
        .await
    }

    pub async fn edit_book_metadata_patch(
        &self,
        command_id: CommandId,
        book_id: BookId,
        patch: DirtyBookMetadataPatchDto,
    ) -> Result<(), CommandErrorPayload> {
        let field_patches: Vec<BookMetadataFieldPatch> = patch
            .try_into_field_patches()
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let commands = field_patches
            .into_iter()
            .map(|field_patch| LibraryCommand::SetBookMetadata {
                book_id,
                patch: field_patch,
            })
            .collect();
        self.submit_fanout_batch(command_id, commands).await
    }

    pub async fn archive_books_with_cmd(
        &self,
        command_id: CommandId,
        book_ids: Vec<BookId>,
        archived: bool,
    ) -> Result<(), CommandErrorPayload> {
        if book_ids.is_empty() {
            return Ok(());
        }
        let read_pool = self.ready_read_pool()?;
        let existing_ids: HashSet<BookId> = {
            let mut handle = read_pool.checkout();
            let mut tx = handle
                .begin_read_tx()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let active = tx
                .select_bookshelf_cards(false)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let archived_cards = tx
                .select_bookshelf_cards(true)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            tx.finish()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            active
                .into_iter()
                .chain(archived_cards)
                .map(|card| card.id)
                .collect()
        };

        let operation_id = Uuid::new_v4().to_string();
        let mut valid_commands = Vec::with_capacity(book_ids.len());
        let mut first_missing_err: Option<CommandErrorPayload> = None;
        for book_id in book_ids {
            if existing_ids.contains(&book_id) {
                valid_commands.push(LibraryCommand::ArchiveBook { book_id, archived });
            } else {
                let paired = self.error_dispatcher.dispatch(
                    ErrorCode::BookNotFound,
                    operation_id.clone(),
                    Some(book_id.as_uuid().to_string()),
                );
                if first_missing_err.is_none() {
                    first_missing_err = Some(paired.command);
                }
            }
        }
        if valid_commands.is_empty() {
            if let Some(err) = first_missing_err {
                return Err(err);
            }
            return Ok(());
        }
        self.submit_fanout_batch(command_id, valid_commands).await
    }

    pub async fn purge_books_with_cmd(
        &self,
        command_id: CommandId,
        book_ids: Vec<BookId>,
    ) -> Result<(), CommandErrorPayload> {
        let commands = book_ids
            .into_iter()
            .map(|book_id| LibraryCommand::DeleteBook { book_id })
            .collect();
        self.submit_fanout_batch(command_id, commands).await
    }

    pub async fn move_books_to_group_with_cmd(
        &self,
        command_id: CommandId,
        book_ids: Vec<BookId>,
        group_id: Option<GroupId>,
    ) -> Result<(), CommandErrorPayload> {
        let commands = book_ids
            .into_iter()
            .map(|book_id| LibraryCommand::MoveBook { book_id, group_id })
            .collect();
        self.submit_fanout_batch(command_id, commands).await
    }

    pub async fn add_bookmark_with_cmd(
        &self,
        command_id: CommandId,
        bookmark_id: BookmarkId,
        book_id: BookId,
        locator: BookmarkLocatorDto,
        progression: Option<f64>,
        label: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        let domain_locator = bookmark_locator_from_dto(&locator)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let domain_progression = progression
            .map(BookProgression::try_new)
            .transpose()
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let domain_label = label
            .map(BookmarkLabel::parse)
            .transpose()
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::AddBookmark {
                bookmark_id,
                book_id,
                locator: domain_locator,
                progression: domain_progression,
                label: domain_label,
            },
        )
        .await
    }

    pub async fn update_bookmark_label_with_cmd(
        &self,
        command_id: CommandId,
        book_id: BookId,
        bookmark_id: BookmarkId,
        label: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        let domain_label = label
            .map(BookmarkLabel::parse)
            .transpose()
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::UpdateBookmarkLabel {
                book_id,
                bookmark_id,
                label: domain_label,
            },
        )
        .await
    }

    pub async fn remove_bookmark_with_cmd(
        &self,
        command_id: CommandId,
        book_id: BookId,
        bookmark_id: BookmarkId,
    ) -> Result<(), CommandErrorPayload> {
        self.submit_single_command(
            command_id,
            LibraryCommand::DeleteBookmark {
                book_id,
                bookmark_id,
            },
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn add_highlight_with_cmd(
        &self,
        command_id: CommandId,
        span_id: SpanId,
        book_id: BookId,
        locator: HighlightLocatorDto,
        progression: Option<f64>,
        quote: String,
        appearance: HighlightAppearanceDto,
    ) -> Result<(), CommandErrorPayload> {
        let domain_locator = highlight_locator_from_dto(&locator)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let domain_progression = progression
            .map(BookProgression::try_new)
            .transpose()
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let domain_quote = SpanQuote::parse(quote)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let domain_appearance = highlight_appearance_from_dto(&appearance)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let read_pool = self.ready_read_pool()?;
        let existing_spans = query_book_spans(&read_pool, book_id)
            .await
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        if existing_spans
            .iter()
            .any(|existing| existing.locator == domain_locator)
        {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::HighlightAlreadyExists));
        }
        self.submit_single_command(
            command_id,
            LibraryCommand::AddBookSpan {
                span_id,
                book_id,
                locator: domain_locator,
                progression: domain_progression,
                quote: domain_quote,
                appearance: domain_appearance,
            },
        )
        .await
    }

    pub async fn restyle_highlight_with_cmd(
        &self,
        command_id: CommandId,
        book_id: BookId,
        span_id: SpanId,
        appearance: HighlightAppearanceDto,
    ) -> Result<(), CommandErrorPayload> {
        let domain_appearance = highlight_appearance_from_dto(&appearance)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::RestyleBookSpan {
                book_id,
                span_id,
                appearance: domain_appearance,
            },
        )
        .await
    }

    pub async fn remove_highlight_with_cmd(
        &self,
        command_id: CommandId,
        book_id: BookId,
        span_id: SpanId,
    ) -> Result<(), CommandErrorPayload> {
        self.submit_single_command(
            command_id,
            LibraryCommand::DeleteBookSpan { book_id, span_id },
        )
        .await
    }

    // -------------------------------------------------------------------------
    // Normalized Manual Merge Fan-outs (§1.3.1)
    // -------------------------------------------------------------------------

    pub async fn merge_books(
        &self,
        command_id: CommandId,
        input: ManualMergeBooksDto,
    ) -> Result<(), CommandErrorPayload> {
        let source_book_id = parse_book_id(&self.error_dispatcher, &input.source_book_id)?;
        let target_book_id = parse_book_id(&self.error_dispatcher, &input.target_book_id)?;
        if source_book_id == target_book_id {
            return Ok(());
        }
        let read_pool = self.ready_read_pool()?;
        let (source_detail, target_detail, source_bookmarks, source_spans) = {
            let mut handle = read_pool.checkout();
            let mut tx = handle
                .begin_read_tx()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let source_detail = tx
                .select_book_detail(source_book_id)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let target_detail = tx
                .select_book_detail(target_book_id)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let source_bookmarks = tx
                .select_book_bookmarks(source_book_id)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let source_spans = tx
                .select_book_spans(source_book_id)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            tx.finish()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            (source_detail, target_detail, source_bookmarks, source_spans)
        };
        let (Some(source_detail), Some(target_detail)) = (source_detail, target_detail) else {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::BookNotFound));
        };

        let target_tag_ids: HashSet<TagId> = target_detail
            .tags
            .into_iter()
            .map(|t| t.tag_id)
            .collect();

        let mut commands = Vec::new();
        for binding in source_detail.tags {
            if !target_tag_ids.contains(&binding.tag_id) {
                let parsed_val = binding
                    .value
                    .map(TagValue::parse)
                    .transpose()
                    .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
                commands.push(LibraryCommand::AttachBookTag {
                    book_id: target_book_id,
                    tag_id: binding.tag_id,
                    value: parsed_val,
                });
            }
        }
        for bm in source_bookmarks {
            let parsed_label = bm
                .label
                .map(BookmarkLabel::parse)
                .transpose()
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            commands.push(LibraryCommand::AddBookmark {
                bookmark_id: BookmarkId::from_uuid(Uuid::now_v7()),
                book_id: target_book_id,
                locator: bm.locator,
                progression: bm.progression,
                label: parsed_label,
            });
        }
        for span in source_spans {
            let parsed_quote = SpanQuote::parse(span.quote)
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            commands.push(LibraryCommand::AddBookSpan {
                span_id: SpanId::from_uuid(Uuid::now_v7()),
                book_id: target_book_id,
                locator: span.locator,
                progression: span.progression,
                quote: parsed_quote,
                appearance: span.appearance,
            });
        }
        commands.push(LibraryCommand::DeleteBook {
            book_id: source_book_id,
        });
        self.submit_fanout_batch(command_id, commands).await
    }

    pub async fn merge_groups(
        &self,
        command_id: CommandId,
        input: ManualMergeGroupsDto,
    ) -> Result<(), CommandErrorPayload> {
        let source_group_id = parse_group_id(&self.error_dispatcher, &input.source_group_id)?;
        let target_group_id = parse_group_id(&self.error_dispatcher, &input.target_group_id)?;
        if source_group_id == target_group_id {
            return Ok(());
        }
        let read_pool = self.ready_read_pool()?;
        let (groups, active_books, archived_books) = {
            let mut handle = read_pool.checkout();
            let mut tx = handle
                .begin_read_tx()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let groups = tx
                .select_group_tree()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let active_books = tx
                .select_bookshelf_cards(false)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let archived_books = tx
                .select_bookshelf_cards(true)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            tx.finish()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            (groups, active_books, archived_books)
        };

        let mut commands = Vec::new();
        for group in groups {
            if group.parent_id == Some(source_group_id) && group.id != target_group_id {
                commands.push(LibraryCommand::MoveGroup {
                    group_id: group.id,
                    parent_id: Some(target_group_id),
                });
            }
        }
        for book in active_books.into_iter().chain(archived_books) {
            if book.group_id == Some(source_group_id) {
                commands.push(LibraryCommand::MoveBook {
                    book_id: book.id,
                    group_id: Some(target_group_id),
                });
            }
        }
        commands.push(LibraryCommand::DeleteGroup {
            group_id: source_group_id,
        });
        self.submit_fanout_batch(command_id, commands).await
    }

    pub async fn merge_tags(
        &self,
        command_id: CommandId,
        input: ManualMergeTagsDto,
    ) -> Result<(), CommandErrorPayload> {
        let source_tag_id = parse_tag_id(&self.error_dispatcher, &input.source_tag_id)?;
        let target_tag_id = parse_tag_id(&self.error_dispatcher, &input.target_tag_id)?;
        if source_tag_id == target_tag_id {
            return Ok(());
        }
        let read_pool = self.ready_read_pool()?;
        let (tags, bindings) = {
            let mut handle = read_pool.checkout();
            let mut tx = handle
                .begin_read_tx()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let tags = tx
                .select_tag_tree()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let bindings = tx
                .select_book_tag_index()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            tx.finish()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            (tags, bindings)
        };
        let Some(target_tag) = tags.iter().find(|t| t.id == target_tag_id) else {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::TagNotFound));
        };
        if !tags.iter().any(|t| t.id == source_tag_id) {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::TagNotFound));
        }
        let target_value_rule = target_tag.value_rule.clone();

        let target_bound_books: HashSet<BookId> = bindings
            .iter()
            .filter(|b| b.tag_id == target_tag_id)
            .map(|b| b.book_id)
            .collect();

        let mut commands = Vec::new();
        for tag in tags {
            if tag.parent_id == Some(source_tag_id) && tag.id != target_tag_id {
                commands.push(LibraryCommand::MoveTag {
                    tag_id: tag.id,
                    parent_id: Some(target_tag_id),
                });
            }
        }
        for binding in bindings {
            if binding.tag_id == source_tag_id {
                if !target_bound_books.contains(&binding.book_id) {
                    let parsed_val = binding
                        .value
                        .map(TagValue::parse)
                        .transpose()
                        .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
                    let adapted_val = match &target_value_rule {
                        TagValueRule::FlagOnly => None,
                        TagValueRule::FreeText | TagValueRule::RegexConstrained(_) => {
                            target_value_rule
                                .validate_value(parsed_val.as_ref())
                                .map_err(|err| {
                                    self.error_dispatcher.dispatch_operation(err.error_code())
                                })?;
                            parsed_val
                        }
                    };
                    commands.push(LibraryCommand::AttachBookTag {
                        book_id: binding.book_id,
                        tag_id: target_tag_id,
                        value: adapted_val,
                    });
                }
                commands.push(LibraryCommand::DetachBookTag {
                    book_id: binding.book_id,
                    tag_id: source_tag_id,
                });
            }
        }
        commands.push(LibraryCommand::DeleteTag {
            tag_id: source_tag_id,
        });
        self.submit_fanout_batch(command_id, commands).await
    }

    // -------------------------------------------------------------------------
    // EPUB Reader & CAS Container Operations
    // -------------------------------------------------------------------------

    pub async fn resolve_reader_book_open_info(
        &self,
        book_id: BookId,
    ) -> Result<ReaderBookOpenInfo, CommandErrorPayload> {
        let read_pool = self.ready_read_pool()?;
        let detail = query_book_detail(&read_pool, book_id)
            .await
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let Some(detail) = detail else {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::BookNotFound));
        };
        Ok(ReaderBookOpenInfo {
            title: detail.card.title,
            file_hash: detail.card.file_hash,
            book_type: detail.card.book_type,
            file_size: detail.card.file_size,
            is_archived: detail.card.effective_archived,
        })
    }

    pub(crate) fn ensure_book_file_exists_hash(
        &self,
        hash: ContentHash,
    ) -> Result<(), CommandErrorPayload> {
        self.ensure_ready()
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        let cas_store = self.require_cas_store()?;
        match cas_store.open_payload_reader_lazy(hash) {
            Ok((_header, _reader)) => Ok(()),
            Err(err) => Err(self.dispatch_engine_error(err)),
        }
    }

    async fn open_verified_epub_cas_source(
        &self,
        hash: ContentHash,
    ) -> Result<(BookByteSource, ContentHash, FileSize), CommandErrorPayload> {
        let cas_store = self.require_cas_store()?;
        let cas_store_for_open = Arc::clone(&cas_store);
        let header = tokio::task::spawn_blocking(move || {
            cas_store_for_open
                .open_payload_reader_lazy(hash)
                .map(|(header, _reader)| header)
                .map_err(|err| err.error_code())
        })
        .await
        .map_err(|_| {
            self.error_dispatcher
                .dispatch_operation(ErrorCode::RuntimeNotReady)
        })?
        .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;

        if header.book_type() != BookType::Epub {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ReaderUnsupportedFormat));
        }

        let payload_size = header.payload_size();
        let source = BookByteSource::Cas {
            cas_store,
            hash,
            payload_size,
        };
        Ok((source, hash, payload_size))
    }

    async fn resolve_epub_byte_source(
        &self,
        book_id: BookId,
    ) -> Result<(BookByteSource, ContentHash, FileSize), CommandErrorPayload> {
        let info = self.resolve_reader_book_open_info(book_id).await?;
        if info.book_type != BookType::Epub {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ReaderUnsupportedFormat));
        }
        self.open_verified_epub_cas_source(info.file_hash).await
    }

    pub async fn open_epub(
        &self,
        book_id: String,
    ) -> Result<OpenEpubResponseDto, CommandErrorPayload> {
        const MAX_EVICTION_RETRIES: usize = 2;

        let mut session_token = self.require_ready_session_token()?;
        let parsed_book_id = parse_book_id(&self.error_dispatcher, &book_id)?;
        let (mut source, mut hash, mut payload_size) =
            self.resolve_epub_byte_source(parsed_book_id).await?;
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
                        file_size: source.total_size(),
                        entries,
                    });
                }
                Err(InsertSessionError::LifecycleChanged) => {
                    let code = self.ensure_ready().err().unwrap_or(ErrorCode::RuntimeNotReady);
                    return Err(self.error_dispatcher.dispatch_operation(code));
                }
                Err(InsertSessionError::EvictionOccurred) => {
                    if attempt == MAX_EVICTION_RETRIES {
                        return Err(self
                            .error_dispatcher
                            .dispatch_operation(ErrorCode::RuntimeNotReady));
                    }
                    let next_token = self.require_ready_session_token()?;
                    let (next_source, next_hash, next_size) =
                        self.resolve_epub_byte_source(parsed_book_id).await?;
                    if next_hash != hash || next_size != payload_size {
                        source = next_source;
                        hash = next_hash;
                        payload_size = next_size;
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
        Err(self
            .error_dispatcher
            .dispatch_operation(ErrorCode::CommonInternalServerError))
    }

    pub fn ensure_reader_ready(&self) -> Result<(), CommandErrorPayload> {
        self.ensure_ready()
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))
    }

    pub fn validate_reader_open_target(
        &self,
        book_id: &str,
        book_hash: Option<&str>,
    ) -> Result<Option<String>, CommandErrorPayload> {
        self.ensure_ready()
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        let _ = parse_book_id(&self.error_dispatcher, book_id)?;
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
        self.ensure_ready()
            .map_err(|code| self.error_dispatcher.dispatch_operation(code))?;
        let parsed_book_id = Uuid::parse_str(&book_id)
            .map(BookId::from_uuid)
            .map_err(|_| self.error_dispatcher.dispatch_operation(ErrorCode::BookInvalidId))?;
        let info = self.resolve_reader_book_open_info(parsed_book_id).await?;
        self.ensure_book_file_exists_hash(info.file_hash)?;
        if info.book_type != BookType::Epub {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::ReaderUnsupportedFormat));
        }

        if let Some(sid) = session_id
            && let Some(session) = self.epub_sessions.get(sid)
            && session.book_id.as_ref() == book_id.as_str()
        {
            let _ = self.open_verified_epub_cas_source(info.file_hash).await?;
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
    // Reader Preferences & Fonts (Host-Local, KEEP contract)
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

    pub async fn load_cover_bytes(
        &self,
        book_id: BookId,
    ) -> Result<CoverAssetPayload, ErrorCode> {
        let read_pool = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            match &guard.state {
                ActiveRuntimeState::Ready(ready) => ready.read_pool.clone(),
                ActiveRuntimeState::StartupFailed { .. } | ActiveRuntimeState::ShutDown => {
                    return Err(ErrorCode::RuntimeNotReady);
                }
            }
        };
        let detail = query_book_detail(&read_pool, book_id)
            .await
            .map_err(|err| err.error_code())?;
        let Some(detail) = detail else {
            return Err(ErrorCode::BookNotFound);
        };
        let file_hash = detail.card.file_hash;
        let book_type = detail.card.book_type;
        let cas_store = self.cas_store().ok_or(ErrorCode::RuntimeNotReady)?;

        let cache_path = cas_store.cover_cache_path(file_hash);
        match read_cover_file_bounded(&cache_path).await {
            Ok(bytes) if !bytes.is_empty() => {
                let mime = detect_cover_mime(&bytes).to_owned();
                return Ok(CoverAssetPayload { bytes, mime });
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                warn!(
                    book_id = %book_id.as_uuid(),
                    path = %cache_path.display(),
                    error = %err,
                    "failed to read cached cover file"
                );
                return Err(ErrorCode::BookFileNotFound);
            }
        }

        if let (Some(content_plane), Some(bearer_token)) =
            (self.active_content_client(), self.remote_bearer_token())
        {
            match content_plane
                .fetch_derived_cover(&bearer_token, file_hash)
                .await
            {
                Ok(Some(bytes)) if !bytes.is_empty() => {
                    if bytes.len() <= MAX_COVER_BYTES {
                        let cas_for_write = Arc::clone(&cas_store);
                        let bytes_for_write = bytes.clone();
                        match tokio::task::spawn_blocking(move || {
                            cas_for_write.write_cover_cache_atomic(file_hash, &bytes_for_write)
                        })
                        .await
                        {
                            Ok(Ok(_path)) => {}
                            Ok(Err(err)) => {
                                warn!(
                                    book_id = %book_id.as_uuid(),
                                    code = err.error_code().code(),
                                    "failed to persist remote cover into local cache"
                                );
                            }
                            Err(_) => {
                                warn!(
                                    book_id = %book_id.as_uuid(),
                                    "cover cache write task failed"
                                );
                            }
                        }
                    }
                    let mime = detect_cover_mime(&bytes).to_owned();
                    return Ok(CoverAssetPayload { bytes, mime });
                }
                Ok(_) => {}
                Err(err) => {
                    warn!(
                        book_id = %book_id.as_uuid(),
                        code = err.error_code().code(),
                        "remote cover backfill failed; falling back to local container"
                    );
                }
            }
        }

        match book_type {
            BookType::Epub => {
                let cas_for_extract = Arc::clone(&cas_store);
                let extracted = tokio::task::spawn_blocking(
                    move || -> Result<Option<(Vec<u8>, &'static str)>, ClientEngineError> {
                        let info = cas_for_extract.extract_epub_import_info(file_hash)?;
                        if let Some((raw_bytes, mime)) = info.cover_bytes
                            && !raw_bytes.is_empty()
                        {
                            if raw_bytes.len() <= MAX_COVER_BYTES
                                && let Err(err) = cas_for_extract
                                    .write_cover_cache_atomic(file_hash, &raw_bytes)
                            {
                                warn!(error = %err, "failed to write derived EPUB cover cache");
                            }
                            return Ok(Some((raw_bytes, mime)));
                        }
                        Ok(None)
                    },
                )
                .await
                .map_err(|_| ErrorCode::RuntimeNotReady)?;

                match extracted {
                    Ok(Some((raw_bytes, mime))) => Ok(CoverAssetPayload {
                        bytes: Bytes::from(raw_bytes),
                        mime: mime.to_owned(),
                    }),
                    Ok(None) => Err(ErrorCode::BookFileNotFound),
                    Err(err) => {
                        warn!(
                            book_id = %book_id.as_uuid(),
                            code = err.error_code().code(),
                            "failed to derive cover from local EPUB container"
                        );
                        Err(ErrorCode::BookFileNotFound)
                    }
                }
            }
            BookType::Pdf => {
                let Some(pdfium) = self.pdfium.as_ref() else {
                    return Err(ErrorCode::BookFileNotFound);
                };
                let container_path = cas_store.container_path(file_hash);
                match pdfium
                    .render_container_cover(container_path, PDF_COVER_MAX_WIDTH, PDF_COVER_MAX_HEIGHT)
                    .await
                {
                    Ok(Some((raw_bytes, mime))) if !raw_bytes.is_empty() => {
                        if raw_bytes.len() <= MAX_COVER_BYTES {
                            let cas_for_write = Arc::clone(&cas_store);
                            let bytes_for_write = raw_bytes.clone();
                            match tokio::task::spawn_blocking(move || {
                                cas_for_write.write_cover_cache_atomic(file_hash, &bytes_for_write)
                            })
                            .await
                            {
                                Ok(Ok(_path)) => {}
                                Ok(Err(err)) => {
                                    warn!(error = %err, "failed to write derived PDF cover cache");
                                }
                                Err(err) => {
                                    warn!(error = %err, "PDF cover cache write task join failed");
                                }
                            }
                        }
                        Ok(CoverAssetPayload {
                            bytes: Bytes::from(raw_bytes),
                            mime: mime.to_owned(),
                        })
                    }
                    _ => Err(ErrorCode::BookFileNotFound),
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Import Queue & Streaming Local Import (Host-Local + L5 CAS/SyncEngine)
    // -------------------------------------------------------------------------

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
        self.import_target_tx
            .borrow()
            .clone()
            .ok_or(ErrorCode::RuntimeNotReady)
    }

    /// Streams a single book source into the active workspace CAS and Write Path A under `operation_id`.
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
        let result = match self.ready_import_target() {
            Ok(target) => {
                import_reader_into_target(&target, file_name, reader, cancel_flag, on_progress)
                    .await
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
    // Tag Tree & Book-Tag Binding Operations (Write Path A via L5)
    // -------------------------------------------------------------------------

    pub async fn define_tag_with_cmd(
        &self,
        command_id: CommandId,
        tag_id: TagId,
        name: String,
        parent_id: Option<TagId>,
        color: String,
        value_rule: TagValueRuleDto,
    ) -> Result<(), CommandErrorPayload> {
        let parsed_name = TagName::parse(name)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let parsed_color = TagColor::parse(color)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let parsed_rule = TagValueRule::try_from(&value_rule)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::CreateTag {
                tag_id,
                name: parsed_name,
                parent_id,
                color: parsed_color,
                value_rule: parsed_rule,
            },
        )
        .await
    }

    pub async fn rename_tag_with_cmd(
        &self,
        command_id: CommandId,
        tag_id: TagId,
        name: String,
    ) -> Result<(), CommandErrorPayload> {
        let parsed_name = TagName::parse(name)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::RenameTag {
                tag_id,
                name: parsed_name,
            },
        )
        .await
    }

    pub async fn recolor_tag_with_cmd(
        &self,
        command_id: CommandId,
        tag_id: TagId,
        color: String,
    ) -> Result<(), CommandErrorPayload> {
        let parsed_color = TagColor::parse(color)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::RecolorTag {
                tag_id,
                color: parsed_color,
            },
        )
        .await
    }

    pub async fn move_tag_with_cmd(
        &self,
        command_id: CommandId,
        tag_id: TagId,
        parent_id: Option<TagId>,
    ) -> Result<(), CommandErrorPayload> {
        self.submit_single_command(command_id, LibraryCommand::MoveTag { tag_id, parent_id })
            .await
    }

    pub async fn undefine_tag_with_cmd(
        &self,
        command_id: CommandId,
        tag_id: TagId,
        strategy: UndefineTagStrategyDto,
    ) -> Result<(), CommandErrorPayload> {
        match strategy {
            UndefineTagStrategyDto::Promote => {
                self.submit_single_command(command_id, LibraryCommand::DeleteTag { tag_id })
                    .await
            }
            UndefineTagStrategyDto::Cascade => {
                let read_pool = self.ready_read_pool()?;
                let tags = query_tag_tree(&read_pool)
                    .await
                    .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
                let post_order = collect_postorder_tag_subtree(&tags, tag_id);
                let commands = post_order
                    .into_iter()
                    .map(|id| LibraryCommand::DeleteTag { tag_id: id })
                    .collect();
                self.submit_fanout_batch(command_id, commands).await
            }
        }
    }

    pub async fn bind_book_tag_with_cmd(
        &self,
        command_id: CommandId,
        book_id: BookId,
        tag_id: TagId,
        value: Option<String>,
    ) -> Result<(), CommandErrorPayload> {
        let parsed_value = value
            .map(TagValue::parse)
            .transpose()
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        let read_pool = self.ready_read_pool()?;
        let tags = query_tag_tree(&read_pool)
            .await
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        if let Some(tag) = tags.iter().find(|t| t.id == tag_id)
            && let TagValueRule::RegexConstrained(ref compiled) = tag.value_rule
            && let Some(ref val) = parsed_value
            && !compiled.is_match(val.as_str())
        {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::TagValueRegexMismatch));
        }
        self.submit_single_command(
            command_id,
            LibraryCommand::AttachBookTag {
                book_id,
                tag_id,
                value: parsed_value,
            },
        )
        .await
    }

    pub async fn unbind_book_tag_with_cmd(
        &self,
        command_id: CommandId,
        book_id: BookId,
        tag_id: TagId,
    ) -> Result<(), CommandErrorPayload> {
        self.submit_single_command(
            command_id,
            LibraryCommand::DetachBookTag { book_id, tag_id },
        )
        .await
    }

    // -------------------------------------------------------------------------
    // Book Group Operations (Write Path A + Single-Tx Fan-out via L5)
    // -------------------------------------------------------------------------

    pub async fn create_group_with_cmd(
        &self,
        command_id: CommandId,
        group_id: GroupId,
        name: String,
        parent_id: Option<GroupId>,
    ) -> Result<(), CommandErrorPayload> {
        let parsed_name = GroupName::parse(name)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::CreateGroup {
                group_id,
                name: parsed_name,
                parent_id,
            },
        )
        .await
    }

    pub async fn rename_group_with_cmd(
        &self,
        command_id: CommandId,
        group_id: GroupId,
        name: String,
    ) -> Result<(), CommandErrorPayload> {
        let parsed_name = GroupName::parse(name)
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        self.submit_single_command(
            command_id,
            LibraryCommand::RenameGroup {
                group_id,
                name: parsed_name,
            },
        )
        .await
    }

    pub async fn move_group_with_cmd(
        &self,
        command_id: CommandId,
        group_id: GroupId,
        parent_id: Option<GroupId>,
    ) -> Result<(), CommandErrorPayload> {
        self.submit_single_command(
            command_id,
            LibraryCommand::MoveGroup {
                group_id,
                parent_id,
            },
        )
        .await
    }

    pub async fn archive_group_with_cmd(
        &self,
        command_id: CommandId,
        group_id: GroupId,
        archived: bool,
    ) -> Result<(), CommandErrorPayload> {
        let read_pool = self.ready_read_pool()?;
        let groups = query_group_tree(&read_pool)
            .await
            .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
        if !groups.iter().any(|g| g.id == group_id) {
            return Err(self
                .error_dispatcher
                .dispatch_operation(ErrorCode::GroupNotFound));
        }
        self.submit_single_command(
            command_id,
            LibraryCommand::ArchiveGroup { group_id, archived },
        )
        .await
    }

    pub async fn dissolve_group_with_cmd(
        &self,
        command_id: CommandId,
        group_id: GroupId,
    ) -> Result<(), CommandErrorPayload> {
        let read_pool = self.ready_read_pool()?;
        let (groups, active_books, archived_books) = {
            let mut handle = read_pool.checkout();
            let mut tx = handle
                .begin_read_tx()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let groups = tx
                .select_group_tree()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let active_books = tx
                .select_bookshelf_cards(false)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let archived_books = tx
                .select_bookshelf_cards(true)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            tx.finish()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            (groups, active_books, archived_books)
        };

        let promoted_parent = groups
            .iter()
            .find(|g| g.id == group_id)
            .and_then(|g| g.parent_id);

        let mut commands = Vec::new();
        for group in groups {
            if group.parent_id == Some(group_id) {
                commands.push(LibraryCommand::MoveGroup {
                    group_id: group.id,
                    parent_id: promoted_parent,
                });
            }
        }
        for book in active_books.into_iter().chain(archived_books) {
            if book.group_id == Some(group_id) {
                commands.push(LibraryCommand::MoveBook {
                    book_id: book.id,
                    group_id: promoted_parent,
                });
            }
        }
        commands.push(LibraryCommand::DeleteGroup { group_id });
        self.submit_fanout_batch(command_id, commands).await
    }

    pub async fn purge_archived_groups_with_cmd(
        &self,
        command_id: CommandId,
        group_ids: Vec<GroupId>,
    ) -> Result<(), CommandErrorPayload> {
        if group_ids.is_empty() {
            return Ok(());
        }
        let read_pool = self.ready_read_pool()?;
        let (groups, active_books, archived_books) = {
            let mut handle = read_pool.checkout();
            let mut tx = handle
                .begin_read_tx()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let groups = tx
                .select_group_tree()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let active_books = tx
                .select_bookshelf_cards(false)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            let archived_books = tx
                .select_bookshelf_cards(true)
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            tx.finish()
                .await
                .map_err(|err| self.error_dispatcher.dispatch_operation(err.error_code()))?;
            (groups, active_books, archived_books)
        };

        let (post_order_groups, group_set) = collect_postorder_group_subtrees(&groups, &group_ids);
        let mut commands = Vec::new();
        for book in active_books.into_iter().chain(archived_books) {
            if let Some(gid) = book.group_id
                && group_set.contains(&gid)
            {
                commands.push(LibraryCommand::DeleteBook { book_id: book.id });
            }
        }
        for gid in post_order_groups {
            commands.push(LibraryCommand::DeleteGroup { group_id: gid });
        }
        self.submit_fanout_batch(command_id, commands).await
    }
}

// -----------------------------------------------------------------------------
// Engine Workspace Assembly & Lifecycle Helpers
// -----------------------------------------------------------------------------

fn default_sqlite_driver_config() -> Result<SqliteDriverConfig, ClientEngineError> {
    let busy_timeout = NonZeroDuration::try_new(Duration::from_secs(
        DEFAULT_SQLITE_BUSY_TIMEOUT_SECS,
    ))?;
    Ok(SqliteDriverConfig {
        busy_timeout,
        read_pool_max_connections: DEFAULT_SQLITE_READ_POOL_SIZE,
    })
}

fn default_content_plane_limits() -> Result<ContentPlaneLimits, ClientEngineError> {
    let request_timeout = NonZeroDuration::try_new(Duration::from_secs(
        DEFAULT_CONTENT_PLANE_TIMEOUT_SECS,
    ))?;
    Ok(ContentPlaneLimits {
        max_concurrent_transfers: DEFAULT_CAS_TRANSFER_CONCURRENCY,
        request_timeout,
    })
}

fn current_client_platform() -> ClientPlatform {
    #[cfg(target_os = "windows")]
    {
        ClientPlatform::Windows
    }
    #[cfg(target_os = "macos")]
    {
        ClientPlatform::Macos
    }
    #[cfg(target_os = "android")]
    {
        ClientPlatform::Android
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "android")))]
    {
        ClientPlatform::Linux
    }
}

fn default_device_model_label() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "ShiroReader Windows"
    }
    #[cfg(target_os = "macos")]
    {
        "ShiroReader macOS"
    }
    #[cfg(target_os = "android")]
    {
        "ShiroReader Android"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "android")))]
    {
        "ShiroReader Linux"
    }
}

struct WorkspaceAssemblyInput<'a> {
    library_root: PathBuf,
    workspace: WorkspaceHandle,
    config: &'a ClientConfig,
    pdfium: Option<PdfiumHandle>,
    eviction_handler: BookEvictionHandler,
    library_scheduler: LibrarySchedulerHandle,
    explicit_device_model: Option<DeviceModel>,
    explicit_access_expires_at: Option<Timestamp>,
}

async fn open_engine_workspace(
    library_root: PathBuf,
    selection: PersistedWorkspaceSelection,
    config: &ClientConfig,
    pdfium: Option<PdfiumHandle>,
    eviction_handler: BookEvictionHandler,
    library_scheduler: LibrarySchedulerHandle,
) -> Result<OpenedEngineWorkspace, ClientEngineError> {
    let driver_cfg = default_sqlite_driver_config()?;
    let workspaces_root = library_root.join("workspaces");
    let workspace = match selection {
        PersistedWorkspaceSelection::UnboundLocal => {
            WorkspaceHandle::open_local(&workspaces_root, &driver_cfg).await?
        }
        PersistedWorkspaceSelection::BoundRemote { server_id, user_id } => {
            WorkspaceHandle::open_bound(&workspaces_root, server_id, user_id, &driver_cfg).await?
        }
    };
    assemble_engine_workspace(WorkspaceAssemblyInput {
        library_root,
        workspace,
        config,
        pdfium,
        eviction_handler,
        library_scheduler,
        explicit_device_model: None,
        explicit_access_expires_at: None,
    })
    .await
}

async fn assemble_engine_workspace(
    input: WorkspaceAssemblyInput<'_>,
) -> Result<OpenedEngineWorkspace, ClientEngineError> {
    let WorkspaceAssemblyInput {
        library_root,
        workspace,
        config,
        pdfium,
        eviction_handler,
        library_scheduler,
        explicit_device_model,
        explicit_access_expires_at,
    } = input;
    let runtime_cfg = default_client_runtime_config()?;
    let cas_root = library_root.join("cas");
    let staging_dir = library_root.join("staging");
    let cover_cache_dir = library_root.join("covers");
    let cas_store = Arc::new(LocalCasStore::open_or_create(
        cas_root,
        staging_dir.clone(),
        cover_cache_dir,
    )?);

    let workspace_state = workspace.state().clone();
    let workspace_meta_path = workspace_state
        .root_dir()
        .join(WORKSPACE_LOCAL_META_FILENAME);
    let (active_server_url, active_session_id, bearer_token, has_refresh_token) =
        match workspace_state.bound_identity() {
            Some((server_id, user_id)) => {
                let profile = config.find_server_profile(server_id, user_id);
                (
                    profile.map(|p| p.server_url.clone()),
                    profile.map(|p| p.session_id),
                    profile.and_then(|p| p.access_token.clone()),
                    profile.and_then(|p| p.refresh_token.as_ref()).is_some(),
                )
            }
            None => (None, None, None, false),
        };

    let mut local_meta = load_workspace_local_meta(&workspace_meta_path);
    let mut meta_dirty = false;
    if let Some(ref explicit_model) = explicit_device_model {
        local_meta.device_model = Some(explicit_model.as_str().to_owned());
        meta_dirty = true;
    }
    let resolved_expires_at_ms = explicit_access_expires_at
        .map(Timestamp::as_millis)
        .or(local_meta.access_expires_at_ms)
        .or_else(|| bearer_token.as_deref().and_then(extract_jwt_expires_at_ms));
    if explicit_access_expires_at.is_some()
        || (local_meta.access_expires_at_ms.is_none() && resolved_expires_at_ms.is_some())
    {
        local_meta.access_expires_at_ms = resolved_expires_at_ms;
        meta_dirty = true;
    }
    if meta_dirty
        && let Err(err) = save_workspace_local_meta_atomic(&workspace_meta_path, &local_meta)
    {
        warn!(
            path = %workspace_meta_path.display(),
            error = %err,
            "failed to persist workspace local metadata"
        );
    }

    let now_ms = current_wall_timestamp().as_millis();
    let effective_initial_bearer = if should_defer_initial_bearer_for_refresh(
        has_refresh_token,
        bearer_token.is_some(),
        resolved_expires_at_ms,
        now_ms,
    ) {
        None
    } else {
        bearer_token
    };

    let read_pool = workspace.read_pool().clone();

    let content_client = match active_server_url.as_ref() {
        Some(url) => {
            let limits = default_content_plane_limits()?;
            Some(ContentPlaneClient::new(
                url.clone(),
                Arc::clone(&cas_store),
                limits,
            )?)
        }
        None => None,
    };

    let (engine_scheduler_actor, engine_scheduler, mut notifications_rx) =
        EngineLibrarySchedulerActor::spawn_channel(
            read_pool.clone(),
            runtime_cfg.clone(),
            eviction_handler.clone(),
            ENGINE_SCHEDULER_MAILBOX_CAPACITY,
            ENGINE_NOTIFICATION_CAPACITY,
        );
    let scheduler_task = tokio::spawn(engine_scheduler_actor.run());

    let (dismissed_conflicts_tx, mut dismissed_for_task) =
        watch::channel(local_meta.dismissed_conflicts.clone());
    let initial_inbox_count = query_conflict_inbox(&read_pool)
        .await
        .map(|items| {
            let dismissed = dismissed_conflicts_tx.borrow();
            items
                .iter()
                .filter(|item| !dismissed.contains(&item.command_id))
                .count()
        })
        .unwrap_or(0);
    let conflict_inbox_count = Arc::new(AtomicUsize::new(initial_inbox_count));
    let inbox_count_for_task = Arc::clone(&conflict_inbox_count);
    let scheduler_for_notify = library_scheduler;
    let notification_task = tokio::spawn(async move {
        while let Some(event) = notifications_rx.recv().await {
            match event {
                ClientNotificationEvent::ConflictInboxUpdated(items) => {
                    let filtered: Vec<ConflictInboxItemDto> = {
                        let dismissed = dismissed_for_task.borrow_and_update();
                        items
                            .iter()
                            .filter(|item| !dismissed.contains(&item.command_id))
                            .map(ConflictInboxItemDto::from)
                            .collect()
                    };
                    inbox_count_for_task.store(filtered.len(), Ordering::Relaxed);
                    scheduler_for_notify
                        .publish_notification(WireClientNotificationEvent::ConflictInboxUpdated(
                            filtered,
                        ))
                        .await;
                }
                ClientNotificationEvent::CrossDeviceProgress(prompt) => {
                    scheduler_for_notify
                        .publish_notification(WireClientNotificationEvent::CrossDeviceProgress(
                            CrossDeviceProgressPromptDto::from(&prompt),
                        ))
                        .await;
                }
                ClientNotificationEvent::CasTransferProgress {
                    total_pending,
                    completed,
                } => {
                    scheduler_for_notify
                        .publish_notification(WireClientNotificationEvent::CasTransferProgress {
                            total_pending,
                            completed,
                        })
                        .await;
                }
            }
        }
    });

    let device_model = match explicit_device_model {
        Some(model) => model,
        None => match local_meta
            .device_model
            .as_deref()
            .and_then(|raw| DeviceModel::parse(raw.to_owned()).ok())
        {
            Some(persisted) => persisted,
            None => DeviceModel::parse(default_device_model_label().to_owned())?,
        },
    };
    let bootstrap = SyncEngineBootstrap {
        device_id: config.device_id,
        device_model,
        platform: current_client_platform(),
        runtime_cfg: runtime_cfg.clone(),
        mailbox_capacity: SYNC_ENGINE_MAILBOX_CAPACITY,
    };
    let (sync_actor, sync_engine) = SyncEngineActor::new(
        workspace,
        Arc::clone(&cas_store),
        content_client.clone(),
        engine_scheduler.clone(),
        bootstrap,
    );
    let sync_status_rx = sync_engine.status_receiver();
    let sync_task = tokio::spawn(async move {
        if let Err(err) = sync_actor.run().await {
            warn!(error = %err, "sync engine actor exited with error");
        }
    });
    if let Some(token) = effective_initial_bearer.clone()
        && let Err(err) = sync_engine.update_bearer_token(token).await
    {
        warn!(error = %err, "failed to seed initial bearer token into sync engine");
    }

    let (dirty_regions_tx, dirty_regions_rx) = mpsc::channel(DIRTY_REGIONS_CHANNEL_CAPACITY);
    let attached_pool = AttachedEnginePool {
        read_pool: read_pool.clone(),
        cfg: runtime_cfg.clone(),
        dirty_regions_rx,
        eviction: eviction_handler,
    };
    let import_target = ImportTarget {
        cas_store: Arc::clone(&cas_store),
        sync_engine: sync_engine.clone(),
        pdfium,
        staging_dir,
        dirty_regions_tx: dirty_regions_tx.clone(),
    };

    Ok(OpenedEngineWorkspace {
        ready: ReadyEngineState {
            library_root,
            workspace_state,
            workspace_meta_path,
            sync_engine,
            sync_status_rx,
            read_pool,
            cas_store,
            content_client,
            runtime_cfg,
            engine_scheduler,
            dirty_regions_tx,
            active_server_url,
            active_session_id,
            dismissed_conflicts_tx,
            access_expires_at_ms: resolved_expires_at_ms,
            conflict_inbox_count,
            sync_task: Some(sync_task),
            scheduler_task: Some(scheduler_task),
            notification_task: Some(notification_task),
            status_refresh_task: None,
        },
        attached_pool,
        import_target,
        bearer_token: effective_initial_bearer,
    })
}

struct StatusAuthTaskCtx {
    runtime_weak: Weak<ClientRuntime>,
    library_scheduler: LibrarySchedulerHandle,
    sync_status_rx: watch::Receiver<SyncConnectionSnapshot>,
    sync_engine: SyncEngineHandle,
    content_client: Option<ContentPlaneClient>,
    workspace_state: WorkspaceState,
    workspace_meta_path: PathBuf,
    initial_expires_at_ms: Option<i64>,
}

struct BoundRefreshTarget {
    server_id: shiro_domain::ServerId,
    user_id: shiro_domain::UserId,
    device_id: DeviceId,
    refresh_token: String,
}

#[derive(Deserialize)]
struct JwtClaimsProbe {
    #[serde(default)]
    issued_at: Option<i64>,
    expires_at: i64,
}

fn decode_base64_char(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

fn decode_base64_segment(input: &str) -> Option<Vec<u8>> {
    let pad = input.bytes().rev().take_while(|&b| b == b'=').count();
    if pad > 2 || (pad > 0 && !input.len().is_multiple_of(4)) {
        return None;
    }
    let raw = input.get(..input.len().saturating_sub(pad))?;
    let (chunks, rem) = raw.as_bytes().as_chunks::<4>();
    if rem.len() == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(chunks.len().saturating_mul(3).saturating_add(2));
    for &[c0, c1, c2, c3] in chunks {
        let v0 = decode_base64_char(c0)?;
        let v1 = decode_base64_char(c1)?;
        let v2 = decode_base64_char(c2)?;
        let v3 = decode_base64_char(c3)?;
        out.push((v0 << 2) | (v1 >> 4));
        out.push((v1 << 4) | (v2 >> 2));
        out.push((v2 << 6) | v3);
    }
    match rem {
        [] => {}
        [c0, c1] => {
            let v0 = decode_base64_char(*c0)?;
            let v1 = decode_base64_char(*c1)?;
            out.push((v0 << 2) | (v1 >> 4));
        }
        [c0, c1, c2] => {
            let v0 = decode_base64_char(*c0)?;
            let v1 = decode_base64_char(*c1)?;
            let v2 = decode_base64_char(*c2)?;
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
        }
        _ => return None,
    }
    Some(out)
}

fn extract_jwt_claims_probe(token: &str) -> Option<JwtClaimsProbe> {
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let signature = parts.next()?;
    if parts.next().is_some()
        || header.is_empty()
        || payload.is_empty()
        || signature.is_empty()
    {
        return None;
    }
    let decoded = decode_base64_segment(payload)?;
    serde_json::from_slice::<JwtClaimsProbe>(&decoded).ok()
}

fn extract_jwt_expires_at_ms(token: &str) -> Option<i64> {
    extract_jwt_claims_probe(token).map(|probe| probe.expires_at)
}

fn resolve_client_token_expires_at_ms(
    token: &str,
    server_expires_at: Timestamp,
    client_now_ms: i64,
) -> i64 {
    if let Some(probe) = extract_jwt_claims_probe(token)
        && let Some(iat_ms) = probe.issued_at
    {
        let ttl_ms = probe.expires_at.saturating_sub(iat_ms).max(0);
        return client_now_ms.saturating_add(ttl_ms);
    }
    server_expires_at.as_millis()
}

fn should_defer_initial_bearer_for_refresh(
    has_refresh_token: bool,
    has_bearer_token: bool,
    resolved_expires_at_ms: Option<i64>,
    now_ms: i64,
) -> bool {
    has_refresh_token
        && has_bearer_token
        && resolved_expires_at_ms
            .is_none_or(|exp_ms| now_ms.saturating_add(ACCESS_TOKEN_REFRESH_LEAD_MS) >= exp_ms)
}

fn should_arm_disconnect_refresh(
    prev_status: &SyncConnectionSnapshot,
    curr_status: &SyncConnectionSnapshot,
    expires_at_ms: Option<i64>,
    now_ms: i64,
    refreshed_since_last_online: bool,
) -> bool {
    if *prev_status == SyncConnectionSnapshot::OfflineLocalOnly
        || *curr_status != SyncConnectionSnapshot::OfflineLocalOnly
    {
        return false;
    }
    let token_expired_or_unknown = expires_at_ms
        .is_none_or(|exp_ms| now_ms.saturating_add(ACCESS_TOKEN_REFRESH_LEAD_MS) >= exp_ms);
    if token_expired_or_unknown {
        return true;
    }
    !refreshed_since_last_online
        && matches!(
            prev_status,
            SyncConnectionSnapshot::Connecting | SyncConnectionSnapshot::Authenticating
        )
}

fn compute_disconnect_refresh_deadline(
    now_instant: tokio::time::Instant,
    consecutive_failures: u32,
    disconnect_attempts_since_online: u32,
    last_refresh_succeeded_at: Option<tokio::time::Instant>,
) -> tokio::time::Instant {
    let failure_rank = consecutive_failures.max(disconnect_attempts_since_online);
    let delay = if failure_rank == 0 {
        Duration::ZERO
    } else {
        Duration::from_secs(1u64.checked_shl(failure_rank.min(6)).unwrap_or(64))
    };
    let mut next_try = now_instant + delay;
    if let Some(last_ok) = last_refresh_succeeded_at {
        next_try = next_try.max(last_ok + MIN_POST_REFRESH_COOLDOWN);
    }
    next_try
}

fn compute_proactive_refresh_deadline(
    has_access_token: bool,
    has_refresh_token: bool,
    expires_at_ms: Option<i64>,
) -> Option<tokio::time::Instant> {
    if !has_refresh_token {
        return None;
    }
    if !has_access_token {
        return Some(tokio::time::Instant::now());
    }
    let Some(exp_ms) = expires_at_ms else {
        return Some(tokio::time::Instant::now());
    };
    let now_ms = current_wall_timestamp().as_millis();
    let target_ms = exp_ms.saturating_sub(ACCESS_TOKEN_REFRESH_LEAD_MS);
    let wait_ms = target_ms.saturating_sub(now_ms).max(0);
    let wait_u64 = u64::try_from(wait_ms).unwrap_or(u64::MAX);
    Some(tokio::time::Instant::now() + Duration::from_millis(wait_u64))
}

fn compute_post_refresh_deadline(
    now_instant: tokio::time::Instant,
    expires_at_ms: Option<i64>,
) -> Option<tokio::time::Instant> {
    let min_next = now_instant + MIN_POST_REFRESH_COOLDOWN;
    compute_proactive_refresh_deadline(true, true, expires_at_ms).map(|d| d.max(min_next))
}

async fn run_status_and_auth_refresh_loop(mut ctx: StatusAuthTaskCtx) {
    let mut prev_status = ctx.sync_status_rx.borrow().clone();
    let mut expires_at_ms = ctx.initial_expires_at_ms;
    let mut consecutive_failures: u32 = 0;
    let mut disconnect_attempts_since_online: u32 = 0;
    let mut refreshed_since_last_online = false;
    let mut last_refresh_succeeded_at: Option<tokio::time::Instant> = None;
    let mut permanent_refresh_failure = false;

    let mut refresh_deadline = ctx
        .runtime_weak
        .upgrade()
        .and_then(|rt| rt.read_bound_profile_flags(&ctx.workspace_state))
        .and_then(|(has_access, has_refresh)| {
            compute_proactive_refresh_deadline(has_access, has_refresh, expires_at_ms)
        });

    loop {
        tokio::select! {
            changed = ctx.sync_status_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                let curr = ctx.sync_status_rx.borrow_and_update().clone();
                ctx.library_scheduler
                    .publish_notification(WireClientNotificationEvent::SyncStatusUpdated(
                        SyncStatusDto::from(curr.clone()),
                    ))
                    .await;
                if matches!(curr, SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
                    consecutive_failures = 0;
                    refreshed_since_last_online = false;
                    disconnect_attempts_since_online = 0;
                }
                expires_at_ms = ctx
                    .runtime_weak
                    .upgrade()
                    .and_then(|rt| rt.read_ready_access_expires_at_ms(&ctx.workspace_state))
                    .or(expires_at_ms);
                let now_ms = current_wall_timestamp().as_millis();
                let should_arm_refresh = should_arm_disconnect_refresh(
                    &prev_status,
                    &curr,
                    expires_at_ms,
                    now_ms,
                    refreshed_since_last_online,
                );
                prev_status = curr;
                if should_arm_refresh && !permanent_refresh_failure {
                    let next_try = compute_disconnect_refresh_deadline(
                        tokio::time::Instant::now(),
                        consecutive_failures,
                        disconnect_attempts_since_online,
                        last_refresh_succeeded_at,
                    );
                    disconnect_attempts_since_online =
                        disconnect_attempts_since_online.saturating_add(1);
                    refresh_deadline = Some(match refresh_deadline {
                        Some(existing) => existing.min(next_try),
                        None => next_try,
                    });
                }
            }
            () = async {
                match refresh_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                refresh_deadline = None;
                let Some(rt) = ctx.runtime_weak.upgrade() else {
                    break;
                };
                let Some(client) = ctx.content_client.as_ref() else {
                    continue;
                };
                let Some(target) = rt.read_bound_refresh_target(&ctx.workspace_state) else {
                    continue;
                };
                match rt
                    .rotate_and_persist_bound_tokens(
                        client,
                        &ctx.sync_engine,
                        &ctx.workspace_meta_path,
                        target,
                    )
                    .await
                {
                    Ok(new_exp_ms) => {
                        let now_instant = tokio::time::Instant::now();
                        consecutive_failures = 0;
                        refreshed_since_last_online = true;
                        last_refresh_succeeded_at = Some(now_instant);
                        expires_at_ms = Some(new_exp_ms);
                        refresh_deadline =
                            compute_post_refresh_deadline(now_instant, expires_at_ms);
                        if let Err(err) = ctx.sync_engine.trigger_sync_cycle().await {
                            warn!(error = %err, "failed to trigger sync cycle after token refresh");
                        }
                    }
                    Err(err) => {
                        let code = err.error_code();
                        warn!(code = code.code(), error = %err, "automatic refresh_token rotation failed");
                        if matches!(err, ClientEngineError::RemoteProtocol { .. }) {
                            permanent_refresh_failure = true;
                        } else {
                            consecutive_failures = consecutive_failures.saturating_add(1);
                            let retry_secs = 5u64
                                .saturating_mul(1u64.checked_shl(consecutive_failures.min(5)).unwrap_or(32))
                                .min(300);
                            refresh_deadline =
                                Some(tokio::time::Instant::now() + Duration::from_secs(retry_secs));
                        }
                    }
                }
            }
        }
    }
}

fn load_workspace_local_meta(path: &Path) -> WorkspaceLocalMeta {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<WorkspaceLocalMeta>(&bytes) {
            Ok(meta) => meta,
            Err(err) => {
                warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to parse workspace local metadata; using defaults"
                );
                WorkspaceLocalMeta::default()
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => WorkspaceLocalMeta::default(),
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "failed to read workspace local metadata; using defaults"
            );
            WorkspaceLocalMeta::default()
        }
    }
}

fn save_workspace_local_meta_atomic(
    path: &Path,
    meta: &WorkspaceLocalMeta,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec_pretty(meta)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp_name = format!(
        ".{}.{}.tmp",
        WORKSPACE_LOCAL_META_FILENAME,
        Uuid::now_v7().as_simple()
    );
    let tmp_path = path.with_file_name(tmp_name);
    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(&payload)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        if let Err(rm_err) = std::fs::remove_file(&tmp_path) {
            warn!(path = %tmp_path.display(), error = %rm_err, "failed to clean up temp workspace meta file");
        }
        return Err(err);
    }
    std::fs::rename(&tmp_path, path)
}

fn update_workspace_local_meta(
    path: &Path,
    mutate: impl FnOnce(&mut WorkspaceLocalMeta),
) -> std::io::Result<()> {
    let mut meta = load_workspace_local_meta(path);
    mutate(&mut meta);
    save_workspace_local_meta_atomic(path, &meta)
}

fn push_unique_region(out: &mut Vec<RegionKind>, kind: RegionKind) {
    if !out.contains(&kind) {
        out.push(kind);
    }
}

fn push_footprint_book_details(out: &mut Vec<RegionKind>, footprint_regions: &[RegionKind]) {
    for &kind in footprint_regions {
        if matches!(kind, RegionKind::BookDetail(_)) {
            push_unique_region(out, kind);
        }
    }
}

fn dirty_regions_for_commands(
    commands: &[LibraryCommand],
    outcome: &LocalWriteOutcome,
) -> Vec<RegionKind> {
    let mut regions = Vec::new();
    let footprint_regions = map_footprint_to_regions(&outcome.affected_footprint);
    for cmd in commands {
        match cmd {
            LibraryCommand::AddBook { book_id, group_id, .. } => {
                push_unique_region(&mut regions, RegionKind::Bookshelf);
                push_unique_region(&mut regions, RegionKind::ArchivedBooks);
                push_unique_region(&mut regions, RegionKind::BookDetail(*book_id));
                if group_id.is_some() {
                    push_unique_region(&mut regions, RegionKind::GroupTree);
                }
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::SetBookTitle { book_id, .. } => {
                push_unique_region(&mut regions, RegionKind::Bookshelf);
                push_unique_region(&mut regions, RegionKind::ArchivedBooks);
                push_unique_region(&mut regions, RegionKind::BookDetail(*book_id));
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::SetBookMetadata { book_id, .. } => {
                push_unique_region(&mut regions, RegionKind::BookDetail(*book_id));
            }
            LibraryCommand::MoveBook { book_id, .. } => {
                push_unique_region(&mut regions, RegionKind::Bookshelf);
                push_unique_region(&mut regions, RegionKind::ArchivedBooks);
                push_unique_region(&mut regions, RegionKind::GroupTree);
                push_unique_region(&mut regions, RegionKind::BookDetail(*book_id));
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::ArchiveBook { book_id, .. } => {
                push_unique_region(&mut regions, RegionKind::Bookshelf);
                push_unique_region(&mut regions, RegionKind::ArchivedBooks);
                push_unique_region(&mut regions, RegionKind::GroupTree);
                push_unique_region(&mut regions, RegionKind::BookDetail(*book_id));
            }
            LibraryCommand::DeleteBook { book_id } => {
                push_unique_region(&mut regions, RegionKind::Bookshelf);
                push_unique_region(&mut regions, RegionKind::ArchivedBooks);
                push_unique_region(&mut regions, RegionKind::GroupTree);
                push_unique_region(&mut regions, RegionKind::BookTagIndex);
                push_unique_region(&mut regions, RegionKind::BookDetail(*book_id));
                push_unique_region(&mut regions, RegionKind::Bookmarks(*book_id));
                push_unique_region(&mut regions, RegionKind::BookSpans(*book_id));
            }
            LibraryCommand::CreateGroup { .. }
            | LibraryCommand::RenameGroup { .. }
            | LibraryCommand::ArchiveGroup { .. }
            | LibraryCommand::MoveGroup { .. }
            | LibraryCommand::DeleteGroup { .. } => {
                push_unique_region(&mut regions, RegionKind::GroupTree);
                push_unique_region(&mut regions, RegionKind::Bookshelf);
                push_unique_region(&mut regions, RegionKind::ArchivedBooks);
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::CreateTag { .. } | LibraryCommand::MoveTag { .. } => {
                push_unique_region(&mut regions, RegionKind::TagTree);
            }
            LibraryCommand::RenameTag { .. } | LibraryCommand::RecolorTag { .. } => {
                push_unique_region(&mut regions, RegionKind::TagTree);
                push_unique_region(&mut regions, RegionKind::BookTagIndex);
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::DeleteTag { .. } => {
                push_unique_region(&mut regions, RegionKind::TagTree);
                push_unique_region(&mut regions, RegionKind::BookTagIndex);
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::AttachBookTag { book_id, .. }
            | LibraryCommand::DetachBookTag { book_id, .. } => {
                push_unique_region(&mut regions, RegionKind::BookTagIndex);
                push_unique_region(&mut regions, RegionKind::BookDetail(*book_id));
            }
            LibraryCommand::AddBookmark { book_id, .. }
            | LibraryCommand::UpdateBookmarkLabel { book_id, .. }
            | LibraryCommand::DeleteBookmark { book_id, .. } => {
                push_unique_region(&mut regions, RegionKind::Bookmarks(*book_id));
            }
            LibraryCommand::AddBookSpan { book_id, .. }
            | LibraryCommand::RestyleBookSpan { book_id, .. }
            | LibraryCommand::DeleteBookSpan { book_id, .. } => {
                push_unique_region(&mut regions, RegionKind::BookSpans(*book_id));
            }
        }
    }
    regions
}

fn workspace_binding_from_config(config: &ClientConfig) -> WorkspaceBindingDto {
    match config.active_workspace {
        PersistedWorkspaceSelection::UnboundLocal => WorkspaceBindingDto::UnboundLocal,
        PersistedWorkspaceSelection::BoundRemote { server_id, user_id } => {
            WorkspaceBindingDto::BoundRemote {
                server_id: server_id.as_uuid().to_string(),
                user_id: user_id.as_uuid().to_string(),
                server_url: config
                    .find_server_profile(server_id, user_id)
                    .map(|p| p.server_url.clone())
                    .unwrap_or_default(),
            }
        }
    }
}

fn normalize_server_url(raw: &str) -> Result<String, ErrorCode> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ErrorCode::ConfigInvalid);
    }
    let parsed = Url::parse(trimmed).map_err(|_| ErrorCode::ConfigInvalid)?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.as_str().trim_end_matches('/').to_owned()),
        _ => Err(ErrorCode::ConfigInvalid),
    }
}

fn current_wall_timestamp() -> Timestamp {
    let wall_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    Timestamp::from_millis(i64::try_from(wall_ms).unwrap_or(i64::MAX))
}

/// Computes the host OS local UTC offset in minutes without requiring external timezone crates
/// (`[S5-F06]`): uses standard POSIX `localtime_r`/`gmtime_r` on Unix and `GetTimeZoneInformation`
/// on Windows, falling back to UTC `0` only if the OS query fails or is out of range.
fn current_local_tz_offset() -> Result<TzOffsetMinutes, shiro_protocol::ProtocolError> {
    let raw_minutes = query_host_tz_offset_minutes().unwrap_or(0);
    TzOffsetMinutes::try_new(raw_minutes).or_else(|_| TzOffsetMinutes::try_new(0))
}

#[cfg(unix)]
#[derive(Clone, Copy)]
struct CalendarStamp {
    year: i32,
    yday: i32,
    hour: i32,
    min: i32,
}

#[cfg(unix)]
fn compute_tz_offset_minutes_from_calendar(
    local: CalendarStamp,
    utc: CalendarStamp,
) -> Option<i16> {
    let day_diff = if local.year == utc.year {
        local.yday.saturating_sub(utc.yday)
    } else if local.year > utc.year {
        1
    } else {
        -1
    };
    let minutes = day_diff
        .saturating_mul(1440)
        .saturating_add(local.hour.saturating_sub(utc.hour).saturating_mul(60))
        .saturating_add(local.min.saturating_sub(utc.min));
    i16::try_from(minutes).ok()
}

#[cfg(unix)]
fn query_host_tz_offset_minutes() -> Option<i16> {
    use std::ffi::c_int;

    #[cfg(all(
        target_os = "linux",
        target_env = "musl",
        target_pointer_width = "32"
    ))]
    type CTime = i64;
    #[cfg(not(all(
        target_os = "linux",
        target_env = "musl",
        target_pointer_width = "32"
    )))]
    type CTime = std::ffi::c_long;

    #[repr(C)]
    struct PosixTm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        _platform_ext_pad: [u64; 8],
    }

    unsafe extern "C" {
        fn localtime_r(timep: *const CTime, result: *mut PosixTm) -> *mut PosixTm;
        fn gmtime_r(timep: *const CTime, result: *mut PosixTm) -> *mut PosixTm;
    }

    let epoch_secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let time_val = CTime::try_from(epoch_secs).ok()?;
    let mut local_tm = PosixTm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        _platform_ext_pad: [0; 8],
    };
    let mut utc_tm = PosixTm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        _platform_ext_pad: [0; 8],
    };
    // SAFETY: `time_val` is a valid stack `time_t` and `local_tm`/`utc_tm` are valid stack
    // structs with trailing padding for glibc/Bionic/Darwin `tm_gmtoff`/`tm_zone` extensions.
    let (local_ptr, utc_ptr) = unsafe {
        (
            localtime_r(&raw const time_val, &raw mut local_tm),
            gmtime_r(&raw const time_val, &raw mut utc_tm),
        )
    };
    if local_ptr.is_null() || utc_ptr.is_null() {
        return None;
    }
    compute_tz_offset_minutes_from_calendar(
        CalendarStamp {
            year: local_tm.tm_year,
            yday: local_tm.tm_yday,
            hour: local_tm.tm_hour,
            min: local_tm.tm_min,
        },
        CalendarStamp {
            year: utc_tm.tm_year,
            yday: utc_tm.tm_yday,
            hour: utc_tm.tm_hour,
            min: utc_tm.tm_min,
        },
    )
}

#[cfg(windows)]
fn query_host_tz_offset_minutes() -> Option<i16> {
    #[repr(C)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTimeWin,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTimeWin,
        daylight_bias: i32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTimeZoneInformation(lp_time_zone_information: *mut TimeZoneInformation) -> u32;
    }

    let mut tzi = std::mem::MaybeUninit::<TimeZoneInformation>::zeroed();
    // SAFETY: `tzi` is a valid stack pointer for `GetTimeZoneInformation`.
    let mode = unsafe { GetTimeZoneInformation(tzi.as_mut_ptr()) };
    if mode == u32::MAX {
        return None;
    }
    // SAFETY: `GetTimeZoneInformation` succeeded and initialized `tzi`.
    let info = unsafe { tzi.assume_init() };
    let total_bias = match mode {
        1 => info.bias.saturating_add(info.standard_bias),
        2 => info.bias.saturating_add(info.daylight_bias),
        _ => info.bias,
    };
    i16::try_from(total_bias.saturating_neg()).ok()
}

#[cfg(not(any(unix, windows)))]
fn query_host_tz_offset_minutes() -> Option<i16> {
    None
}

// -----------------------------------------------------------------------------
// Bounded `[42..42+size)` Navigation Extraction Helpers (PDF & EPUB)
// -----------------------------------------------------------------------------

fn build_pdf_navigation_fallback(page_count: u32) -> BookNavigationOutput {
    let linear_units = (0..page_count)
        .map(|page_index| LinearUnitOutput {
            index: page_index,
            is_linear: true,
            weight: 1,
            cumulative_weight: u64::from(page_index),
            display_label: Some((page_index.saturating_add(1)).to_string()),
        })
        .collect();
    BookNavigationOutput {
        toc: Vec::new(),
        linear_units,
        total_weight: u64::from(page_count),
    }
}

fn map_pdf_navigation_output(nav: &PdfContainerNavigation) -> BookNavigationOutput {
    let total_pages = nav.page_count.as_u32();
    let mut output = build_pdf_navigation_fallback(total_pages);
    flatten_pdf_toc(&nav.toc, None, 0, total_pages, &mut output.toc);
    output
}

fn flatten_pdf_toc(
    nodes: &[PdfTocNode],
    parent: Option<u32>,
    depth: u16,
    total_pages: u32,
    out: &mut Vec<TocNodeOutput>,
) {
    for node in nodes {
        let my_idx = u32::try_from(out.len()).unwrap_or(u32::MAX);
        let locator = node.locator.as_ref().map(NavigationLocatorDto::from);
        let unit_index = match &locator {
            Some(NavigationLocatorDto::Pdf { page_index, .. }) => Some(*page_index),
            _ => None,
        };
        let start_progression = unit_index.and_then(|idx| {
            if total_pages > 0 {
                Some(f64::from(idx) / f64::from(total_pages))
            } else {
                None
            }
        });
        out.push(TocNodeOutput {
            parent,
            depth,
            subtree_end: my_idx,
            title: node.title.clone(),
            locator,
            unit_index,
            unit_offset: 0.0,
            start_progression,
            flags: 0,
        });
        flatten_pdf_toc(
            &node.children,
            Some(my_idx),
            depth.saturating_add(1),
            total_pages,
            out,
        );
        let end_idx = u32::try_from(out.len().saturating_sub(1)).unwrap_or(my_idx);
        if let Some(slot) = out.get_mut(my_idx as usize) {
            slot.subtree_end = end_idx;
        }
    }
}

struct BoundedCountingWriter<'a> {
    entry_bytes: u64,
    total_bytes: &'a mut u64,
    max_entry_bytes: u64,
    max_total_bytes: u64,
    exceeded: bool,
}

impl Write for BoundedCountingWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let len = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        let Some(next_entry) = self.entry_bytes.checked_add(len) else {
            self.exceeded = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "epub navigation entry byte count overflow",
            ));
        };
        let Some(next_total) = self.total_bytes.checked_add(len) else {
            self.exceeded = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "epub navigation total byte count overflow",
            ));
        };
        if next_entry > self.max_entry_bytes || next_total > self.max_total_bytes {
            self.exceeded = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "epub navigation decompression ceiling exceeded",
            ));
        }
        self.entry_bytes = next_entry;
        *self.total_bytes = next_total;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn extract_epub_navigation_bounded(
    cas_store: &LocalCasStore,
    file_hash: ContentHash,
) -> Result<BookNavigationOutput, ErrorCode> {
    let (_hdr, payload_reader) = cas_store
        .open_payload_reader_lazy(file_hash)
        .map_err(|err| err.error_code())?;
    let epub = rbook::Epub::options()
        .strict(false)
        .read(payload_reader)
        .map_err(|_| ErrorCode::BookFileUnsupported)?;

    let mut linear_units = Vec::new();
    let mut href_to_unit: HashMap<String, (u32, u64)> = HashMap::new();
    let mut cumulative_weight: u64 = 0;
    let mut total_decompressed_bytes: u64 = 0;

    for (raw_idx, spine_entry) in epub.spine().iter().enumerate() {
        let unit_index = u32::try_from(raw_idx).unwrap_or(u32::MAX);
        let is_linear = spine_entry.is_linear();
        let weight = if is_linear {
            if let Some(entry) = spine_entry.manifest_entry() {
                let mut counter = BoundedCountingWriter {
                    entry_bytes: 0,
                    total_bytes: &mut total_decompressed_bytes,
                    max_entry_bytes: MAX_EPUB_NAV_ENTRY_BYTES,
                    max_total_bytes: MAX_EPUB_NAV_TOTAL_BYTES,
                    exceeded: false,
                };
                match entry.copy_bytes(&mut counter) {
                    Ok(_copied) => counter.entry_bytes.max(1),
                    Err(_) if counter.exceeded => return Err(ErrorCode::BookFileUnsupported),
                    Err(_) => 1,
                }
            } else {
                1
            }
        } else {
            0
        };
        if let Some(manifest_entry) = spine_entry.manifest_entry() {
            let href = normalize_epub_href(manifest_entry.href().as_str());
            href_to_unit
                .entry(href)
                .or_insert((unit_index, cumulative_weight));
        }
        linear_units.push(LinearUnitOutput {
            index: unit_index,
            is_linear,
            weight,
            cumulative_weight,
            display_label: None,
        });
        cumulative_weight = cumulative_weight.saturating_add(weight);
    }

    let total_weight = cumulative_weight;
    let mut toc = Vec::new();
    if let Some(root) = epub.toc().contents() {
        for child in root.iter() {
            flatten_epub_toc_entry(
                child,
                None,
                0,
                &href_to_unit,
                total_weight,
                &mut toc,
            );
        }
    }

    Ok(BookNavigationOutput {
        toc,
        linear_units,
        total_weight,
    })
}

fn flatten_epub_toc_entry(
    entry: rbook::epub::toc::EpubTocEntry<'_>,
    parent: Option<u32>,
    depth: u16,
    href_to_unit: &HashMap<String, (u32, u64)>,
    total_weight: u64,
    out: &mut Vec<TocNodeOutput>,
) {
    let my_idx = u32::try_from(out.len()).unwrap_or(u32::MAX);
    let title = entry.label().to_owned();
    let (locator, unit_index, start_progression) = match entry.href() {
        Some(raw_href) => {
            let raw_str = raw_href.as_str();
            let (path_raw, fragment_opt) = match raw_str.split_once('#') {
                Some((p, f)) if !f.is_empty() => (p, Some(f.to_owned())),
                Some((p, _)) => (p, None),
                None => (raw_str, None),
            };
            let normalized_path = normalize_epub_href(path_raw);
            let resolved = href_to_unit.get(&normalized_path).copied();
            let unit_index = resolved.map(|(idx, _)| idx);
            let start_progression = resolved.and_then(|(_, cum_weight)| {
                if total_weight > 0 {
                    Some(cum_weight as f64 / total_weight as f64)
                } else {
                    None
                }
            });
            let target = match fragment_opt {
                Some(fragment) => EpubNavTargetDto::Fragment { fragment },
                None => EpubNavTargetDto::Start,
            };
            (
                Some(NavigationLocatorDto::Epub {
                    spine_index: unit_index,
                    href: normalized_path,
                    target,
                }),
                unit_index,
                start_progression,
            )
        }
        None => (None, None, None),
    };

    out.push(TocNodeOutput {
        parent,
        depth,
        subtree_end: my_idx,
        title,
        locator,
        unit_index,
        unit_offset: 0.0,
        start_progression,
        flags: 0,
    });

    for child in entry.iter() {
        flatten_epub_toc_entry(
            child,
            Some(my_idx),
            depth.saturating_add(1),
            href_to_unit,
            total_weight,
            out,
        );
    }

    let end_idx = u32::try_from(out.len().saturating_sub(1)).unwrap_or(my_idx);
    if let Some(slot) = out.get_mut(my_idx as usize) {
        slot.subtree_end = end_idx;
    }
}

fn normalize_epub_href(raw: &str) -> String {
    raw.trim_start_matches('/').to_owned()
}

// -----------------------------------------------------------------------------
// Tree Subtree & Parsing Helpers
// -----------------------------------------------------------------------------

fn collect_postorder_group_subtrees(
    groups: &[shiro_client_engine::db::GroupTreeNodeView],
    roots: &[GroupId],
) -> (Vec<GroupId>, HashSet<GroupId>) {
    let mut children_map: HashMap<GroupId, Vec<GroupId>> = HashMap::new();
    for g in groups {
        if let Some(pid) = g.parent_id {
            children_map.entry(pid).or_default().push(g.id);
        }
    }
    let mut visited = HashSet::new();
    let mut post_order = Vec::new();
    for &root in roots {
        if !visited.insert(root) {
            continue;
        }
        let mut stack = vec![(root, false)];
        while let Some((gid, expanded)) = stack.pop() {
            if expanded {
                post_order.push(gid);
                continue;
            }
            stack.push((gid, true));
            if let Some(children) = children_map.get(&gid) {
                for &child in children {
                    if visited.insert(child) {
                        stack.push((child, false));
                    }
                }
            }
        }
    }
    (post_order, visited)
}

fn collect_postorder_tag_subtree(
    tags: &[shiro_client_engine::db::TagTreeNodeView],
    root: TagId,
) -> Vec<TagId> {
    let mut children_map: HashMap<TagId, Vec<TagId>> = HashMap::new();
    for t in tags {
        if let Some(pid) = t.parent_id {
            children_map.entry(pid).or_default().push(t.id);
        }
    }
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    let mut bfs_order = Vec::new();
    if visited.insert(root) {
        queue.push_back(root);
    }
    while let Some(tid) = queue.pop_front() {
        bfs_order.push(tid);
        if let Some(children) = children_map.get(&tid) {
            for &child in children {
                if visited.insert(child) {
                    queue.push_back(child);
                }
            }
        }
    }
    bfs_order.reverse();
    bfs_order
}

fn parse_book_id(
    dispatcher: &ErrorDispatcher,
    raw: &str,
) -> Result<BookId, CommandErrorPayload> {
    Uuid::parse_str(raw)
        .map(BookId::from_uuid)
        .map_err(|_| dispatcher.dispatch_operation(ErrorCode::BookInvalidId))
}

fn parse_group_id(
    dispatcher: &ErrorDispatcher,
    raw: &str,
) -> Result<GroupId, CommandErrorPayload> {
    Uuid::parse_str(raw)
        .map(GroupId::from_uuid)
        .map_err(|_| dispatcher.dispatch_operation(DomainError::InvalidId(raw.to_owned()).error_code()))
}

fn parse_tag_id(
    dispatcher: &ErrorDispatcher,
    raw: &str,
) -> Result<TagId, CommandErrorPayload> {
    Uuid::parse_str(raw)
        .map(TagId::from_uuid)
        .map_err(|_| dispatcher.dispatch_operation(DomainError::InvalidId(raw.to_owned()).error_code()))
}

fn parse_session_id(
    dispatcher: &ErrorDispatcher,
    raw: &str,
) -> Result<SessionId, CommandErrorPayload> {
    Uuid::parse_str(raw)
        .map(SessionId::from_uuid)
        .map_err(|_| dispatcher.dispatch_operation(DomainError::InvalidId(raw.to_owned()).error_code()))
}

fn pdf_destination_from_dto(page_index: u32, dest: &PdfDestDto) -> PdfDestination {
    match dest {
        PdfDestDto::PageOnly => PdfDestination::PageOnly { page_index },
        PdfDestDto::Xyz {
            left, top, zoom, ..
        } => PdfDestination::Xyz {
            page_index,
            left: *left,
            top: *top,
            zoom: *zoom,
        },
        PdfDestDto::FitH { top, .. } => PdfDestination::FitH {
            page_index,
            top: *top,
        },
        PdfDestDto::FitPage => PdfDestination::FitPage { page_index },
    }
}

fn bookmark_locator_from_dto(dto: &BookmarkLocatorDto) -> Result<BookmarkLocator, DomainError> {
    match dto {
        BookAnchorDto::Epub { href, target, .. } => {
            let resource_path = EpubResourcePath::parse(href.clone())?;
            let point_target = match target {
                EpubPointTargetDto::Cfi { cfi } => {
                    EpubPointTarget::Cfi(EpubPointCfi::parse(cfi.clone())?)
                }
                EpubPointTargetDto::UnitOffset { offset } => {
                    EpubPointTarget::UnitOffset(ReadingUnitOffset::try_new(*offset)?)
                }
            };
            Ok(BookmarkLocator::Epub {
                resource_path,
                fragment: None,
                target: point_target,
            })
        }
        BookAnchorDto::Pdf { page_index, target } => Ok(BookmarkLocator::Pdf {
            destination: pdf_destination_from_dto(*page_index, target),
        }),
    }
}

fn highlight_locator_from_dto(dto: &HighlightLocatorDto) -> Result<HighlightLocator, DomainError> {
    match dto {
        BookAnchorDto::Epub { href, target, .. } => Ok(HighlightLocator::Epub {
            resource_path: EpubResourcePath::parse(href.clone())?,
            range_cfi: EpubRangeCfi::parse(target.cfi.clone())?,
        }),
        BookAnchorDto::Pdf { page_index, target } => {
            let mut pages = Vec::with_capacity(target.extra_pages.len().saturating_add(1));
            let first_rects = target
                .rects
                .iter()
                .map(|r| NormalizedRect::try_new(r.left, r.top, r.width, r.height))
                .collect::<Result<Vec<_>, _>>()?;
            pages.push(PdfPageRects {
                page_index: *page_index,
                rects: first_rects,
            });
            for extra in &target.extra_pages {
                let extra_rects = extra
                    .rects
                    .iter()
                    .map(|r| NormalizedRect::try_new(r.left, r.top, r.width, r.height))
                    .collect::<Result<Vec<_>, _>>()?;
                pages.push(PdfPageRects {
                    page_index: extra.page_index,
                    rects: extra_rects,
                });
            }
            Ok(HighlightLocator::Pdf {
                selection: PdfSelectionTarget { pages },
            })
        }
    }
}

fn highlight_appearance_from_dto(
    dto: &HighlightAppearanceDto,
) -> Result<HighlightAppearance, DomainError> {
    match dto.style {
        HighlightStyleDto::Highlight => {
            let raw = dto
                .color
                .clone()
                .ok_or(DomainError::InvalidAnnotation { kind: "color" })?;
            Ok(HighlightAppearance::Highlight {
                color: HighlightColor::parse(raw)?,
            })
        }
        HighlightStyleDto::Underline => {
            let raw = dto
                .color
                .clone()
                .ok_or(DomainError::InvalidAnnotation { kind: "color" })?;
            Ok(HighlightAppearance::Underline {
                color: HighlightColor::parse(raw)?,
            })
        }
        HighlightStyleDto::WavyUnderline => {
            let raw = dto
                .color
                .clone()
                .ok_or(DomainError::InvalidAnnotation { kind: "color" })?;
            Ok(HighlightAppearance::WavyUnderline {
                color: HighlightColor::parse(raw)?,
            })
        }
        HighlightStyleDto::Strikethrough => {
            let color = dto
                .color
                .as_ref()
                .map(|raw| HighlightColor::parse(raw.clone()))
                .transpose()?;
            Ok(HighlightAppearance::Strikethrough { color })
        }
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

fn classify_local_startup_error(err: &impl std::fmt::Display) -> ErrorCode {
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

fn navigation_locator_from_dto(dto: &NavigationLocatorDto) -> Option<NavigationLocator> {
    match dto {
        NavigationLocatorDto::Epub { href, target, .. } => {
            let resource_path = EpubResourcePath::parse(href.clone()).ok()?;
            match target {
                EpubNavTargetDto::Cfi { cfi } => Some(NavigationLocator::Epub {
                    resource_path,
                    fragment: None,
                    target: EpubPointTarget::Cfi(EpubPointCfi::parse(cfi.clone()).ok()?),
                }),
                EpubNavTargetDto::Fragment { fragment } => Some(NavigationLocator::Epub {
                    resource_path,
                    fragment: Some(EpubFragment::parse(fragment.clone()).ok()?),
                    target: EpubPointTarget::UnitOffset(ReadingUnitOffset::try_new(0.0).ok()?),
                }),
                EpubNavTargetDto::Start => Some(NavigationLocator::Epub {
                    resource_path,
                    fragment: None,
                    target: EpubPointTarget::UnitOffset(ReadingUnitOffset::try_new(0.0).ok()?),
                }),
            }
        }
        NavigationLocatorDto::Pdf { page_index, target } => Some(NavigationLocator::Pdf {
            destination: pdf_destination_from_dto(*page_index, target),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestErr(&'static str);

    impl std::fmt::Display for TestErr {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }

    #[test]
    fn classify_local_startup_error_detects_native_sqlite_corruption() {
        for msg in [
            "sqlite error: database disk image is malformed",
            "failed to run migrations: file is not a database",
            "malformed database schema (books) - near syntax error",
            "library.db is not a valid SQLite database",
        ] {
            let err = TestErr(msg);
            assert_eq!(
                classify_local_startup_error(&err),
                ErrorCode::LocalDatabaseCorrupted,
                "expected corruption classification for: {msg}"
            );
        }

        assert_eq!(
            classify_local_startup_error(&TestErr("permission denied")),
            ErrorCode::LocalRootInvalid
        );
        assert_eq!(
            classify_local_startup_error(&TestErr("unexpected startup error")),
            ErrorCode::LocalStartupFailed
        );
    }

    #[test]
    fn workspace_local_meta_round_trips_dismissed_conflicts_and_device_model()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(WORKSPACE_LOCAL_META_FILENAME);
        let cmd_id = CommandId::from_uuid(Uuid::now_v7());
        update_workspace_local_meta(&path, |meta| {
            meta.dismissed_conflicts.insert(cmd_id);
            meta.device_model = Some("ThinkPad X1 Carbon".to_owned());
            meta.access_expires_at_ms = Some(1_800_000_000_000);
        })?;
        let loaded = load_workspace_local_meta(&path);
        assert!(loaded.dismissed_conflicts.contains(&cmd_id));
        assert_eq!(loaded.device_model.as_deref(), Some("ThinkPad X1 Carbon"));
        assert_eq!(loaded.access_expires_at_ms, Some(1_800_000_000_000));
        Ok(())
    }

    #[test]
    fn bounded_counting_writer_enforces_entry_and_total_ceilings() {
        let mut total = 0u64;
        let mut w1 = BoundedCountingWriter {
            entry_bytes: 0,
            total_bytes: &mut total,
            max_entry_bytes: 16,
            max_total_bytes: 24,
            exceeded: false,
        };
        assert!(w1.write_all(&[1u8; 16]).is_ok());
        assert_eq!(w1.entry_bytes, 16);
        assert!(w1.write_all(&[2u8; 1]).is_err());
        assert!(w1.exceeded);

        let mut w2 = BoundedCountingWriter {
            entry_bytes: 0,
            total_bytes: &mut total,
            max_entry_bytes: 16,
            max_total_bytes: 24,
            exceeded: false,
        };
        assert!(w2.write_all(&[3u8; 8]).is_ok());
        assert!(w2.write_all(&[4u8; 1]).is_err());
        assert!(w2.exceeded);
    }

    #[test]
    fn local_tz_offset_handles_calendar_boundaries_and_host_query()
    -> Result<(), Box<dyn std::error::Error>> {
        let host_tz = current_local_tz_offset()?;
        assert!(
            host_tz.as_i16() >= TzOffsetMinutes::MIN_MINUTES
                && host_tz.as_i16() <= TzOffsetMinutes::MAX_MINUTES
        );
        #[cfg(unix)]
        {
            // Dec 31 20:00 UTC -> Jan 1 04:00 local (+8h = +480m)
            assert_eq!(
                compute_tz_offset_minutes_from_calendar(
                    CalendarStamp { year: 126, yday: 0, hour: 4, min: 0 },
                    CalendarStamp { year: 125, yday: 364, hour: 20, min: 0 },
                ),
                Some(480)
            );
            // Jan 1 02:00 UTC -> Dec 31 21:00 local (-5h = -300m)
            assert_eq!(
                compute_tz_offset_minutes_from_calendar(
                    CalendarStamp { year: 125, yday: 364, hour: 21, min: 0 },
                    CalendarStamp { year: 126, yday: 0, hour: 2, min: 0 },
                ),
                Some(-300)
            );
        }
        Ok(())
    }

    fn encode_base64url_nopad_for_test(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        let (chunks, rem) = bytes.as_chunks::<3>();
        for &[b0, b1, b2] in chunks {
            out.push(char::from(*TABLE.get(usize::from(b0 >> 2)).unwrap_or(&b'A')));
            out.push(char::from(
                *TABLE
                    .get(usize::from(((b0 & 0x03) << 4) | (b1 >> 4)))
                    .unwrap_or(&b'A'),
            ));
            out.push(char::from(
                *TABLE
                    .get(usize::from(((b1 & 0x0f) << 2) | (b2 >> 6)))
                    .unwrap_or(&b'A'),
            ));
            out.push(char::from(*TABLE.get(usize::from(b2 & 0x3f)).unwrap_or(&b'A')));
        }
        match rem {
            [b0] => {
                out.push(char::from(*TABLE.get(usize::from(b0 >> 2)).unwrap_or(&b'A')));
                out.push(char::from(
                    *TABLE.get(usize::from((b0 & 0x03) << 4)).unwrap_or(&b'A'),
                ));
            }
            [b0, b1] => {
                out.push(char::from(*TABLE.get(usize::from(b0 >> 2)).unwrap_or(&b'A')));
                out.push(char::from(
                    *TABLE
                        .get(usize::from(((b0 & 0x03) << 4) | (b1 >> 4)))
                        .unwrap_or(&b'A'),
                ));
                out.push(char::from(
                    *TABLE.get(usize::from((b1 & 0x0f) << 2)).unwrap_or(&b'A'),
                ));
            }
            _ => {}
        }
        out
    }

    #[test]
    fn extract_jwt_expires_at_ms_decodes_base64url_payloads_and_rejects_malformed() {
        let header = encode_base64url_nopad_for_test(br#"{"alg":"HS256","typ":"JWT"}"#);
        let sig = "dummysig";

        // Cover all three byte-length remainders (0, 1, 2 mod 3) plus URL-safe '-' and '_' chars.
        let p_mod0 = r#"{"x":"aa>aa?0","expires_at":1799999999001}"#;
        let p_mod1 = r#"{"x":"aa>aa?00","expires_at":1799999999002}"#;
        let p_mod2 = r#"{"x":"aa>aa?","expires_at":1799999999003}"#;
        assert_eq!(p_mod0.len() % 3, 0);
        assert_eq!(p_mod1.len() % 3, 1);
        assert_eq!(p_mod2.len() % 3, 2);

        for (raw, expected) in [
            (p_mod0, 1_799_999_999_001i64),
            (p_mod1, 1_799_999_999_002i64),
            (p_mod2, 1_799_999_999_003i64),
        ] {
            let b64 = encode_base64url_nopad_for_test(raw.as_bytes());
            assert!(
                b64.contains('-') && b64.contains('_'),
                "payload must exercise base64url '-' and '_': {b64}"
            );
            let jwt = format!("{header}.{b64}.{sig}");
            assert_eq!(extract_jwt_expires_at_ms(&jwt), Some(expected));
        }

        // Also accept validly aligned padded base64url payloads ('==' and '=').
        let padded_two = format!("{}==", encode_base64url_nopad_for_test(p_mod1.as_bytes()));
        assert!(padded_two.len().is_multiple_of(4));
        assert_eq!(
            extract_jwt_expires_at_ms(&format!("{header}.{padded_two}.{sig}")),
            Some(1_799_999_999_002)
        );
        let padded_one = format!("{}=", encode_base64url_nopad_for_test(p_mod2.as_bytes()));
        assert!(padded_one.len().is_multiple_of(4));
        assert_eq!(
            extract_jwt_expires_at_ms(&format!("{header}.{padded_one}.{sig}")),
            Some(1_799_999_999_003)
        );

        // Reject malformed segment counts, invalid base64 lengths/chars, bad padding, and missing claim.
        for bad in [
            "",
            "onlyone",
            "two.segments",
            "four.segments.are.invalid",
            ".e30.sig",
            "hdr..sig",
            "hdr.e30.",
            "hdr.A.sig",
            "hdr.e30!.sig",
            "hdr.e30=.sig",
            "hdr.e30===.sig",
            "hdr.e30.sig",
            "hdr.YWJj.sig",
        ] {
            assert_eq!(
                extract_jwt_expires_at_ms(bad),
                None,
                "expected None for malformed token: {bad}"
            );
        }
    }

    #[tokio::test]
    async fn proactive_refresh_deadline_and_disconnect_guards_handle_missing_and_expired_tokens() {
        let now_instant = tokio::time::Instant::now();
        let immediate_limit = now_instant + Duration::from_millis(50);

        let missing_exp_deadline = compute_proactive_refresh_deadline(true, true, None);
        assert!(
            missing_exp_deadline.is_some_and(|d| d <= immediate_limit),
            "missing expiry with refresh_token must arm immediate refresh"
        );

        let now_ms = current_wall_timestamp().as_millis();
        let expired_deadline =
            compute_proactive_refresh_deadline(true, true, Some(now_ms.saturating_sub(1_000)));
        assert!(
            expired_deadline.is_some_and(|d| d <= immediate_limit),
            "expired token with refresh_token must arm immediate refresh"
        );

        let lead_deadline = compute_proactive_refresh_deadline(
            true,
            true,
            Some(now_ms.saturating_add(ACCESS_TOKEN_REFRESH_LEAD_MS / 2)),
        );
        assert!(
            lead_deadline.is_some_and(|d| d <= immediate_limit),
            "expiring token inside lead window must arm immediate refresh"
        );

        let fresh_exp = now_ms.saturating_add(600_000);
        let future_deadline = compute_proactive_refresh_deadline(true, true, Some(fresh_exp));
        assert!(
            future_deadline.is_some_and(|d| d > now_instant + Duration::from_secs(500)),
            "fresh token must schedule proactive refresh in the future"
        );
        assert_eq!(compute_proactive_refresh_deadline(true, false, None), None);

        assert!(should_defer_initial_bearer_for_refresh(true, true, None, now_ms));
        assert!(should_defer_initial_bearer_for_refresh(
            true,
            true,
            Some(now_ms.saturating_sub(1_000)),
            now_ms
        ));
        assert!(!should_defer_initial_bearer_for_refresh(
            true,
            true,
            Some(fresh_exp),
            now_ms
        ));
        assert!(!should_defer_initial_bearer_for_refresh(
            false,
            true,
            None,
            now_ms
        ));

        let online = SyncConnectionSnapshot::OnlineFullDuplex {
            active_reading: false,
            clock_drift_paused: false,
        };
        assert!(should_arm_disconnect_refresh(
            &SyncConnectionSnapshot::Connecting,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            Some(fresh_exp),
            now_ms,
            false
        ));
        assert!(should_arm_disconnect_refresh(
            &SyncConnectionSnapshot::Authenticating,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            Some(fresh_exp),
            now_ms,
            false
        ));
        assert!(!should_arm_disconnect_refresh(
            &SyncConnectionSnapshot::Connecting,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            Some(fresh_exp),
            now_ms,
            true
        ));
        assert!(!should_arm_disconnect_refresh(
            &SyncConnectionSnapshot::Authenticating,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            Some(fresh_exp),
            now_ms,
            true
        ));
        assert!(should_arm_disconnect_refresh(
            &SyncConnectionSnapshot::Connecting,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            Some(now_ms.saturating_sub(1_000)),
            now_ms,
            true
        ));
        assert!(should_arm_disconnect_refresh(
            &SyncConnectionSnapshot::Authenticating,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            None,
            now_ms,
            true
        ));
        assert!(should_arm_disconnect_refresh(
            &online,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            None,
            now_ms,
            false
        ));
        assert!(should_arm_disconnect_refresh(
            &online,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            Some(now_ms.saturating_sub(1_000)),
            now_ms,
            false
        ));
        assert!(!should_arm_disconnect_refresh(
            &online,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            Some(fresh_exp),
            now_ms,
            false
        ));
        assert!(!should_arm_disconnect_refresh(
            &SyncConnectionSnapshot::OfflineLocalOnly,
            &SyncConnectionSnapshot::OfflineLocalOnly,
            None,
            now_ms,
            false
        ));
        assert!(!should_arm_disconnect_refresh(
            &SyncConnectionSnapshot::Connecting,
            &online,
            Some(now_ms.saturating_sub(1_000)),
            now_ms,
            false
        ));
    }

    #[tokio::test]
    async fn resolve_client_token_expires_at_ms_handles_clock_drift_and_fallbacks() {
        let header = encode_base64url_nopad_for_test(br#"{"alg":"HS256","typ":"JWT"}"#);
        let sig = "dummysig";

        let server_iat_ms = 1_700_000_000_000i64;
        let ttl_ms = 900_000i64;
        let server_exp_ms = server_iat_ms + ttl_ms;
        let payload = format!(r#"{{"issued_at":{server_iat_ms},"expires_at":{server_exp_ms}}}"#);
        let jwt = format!(
            "{header}.{}.{sig}",
            encode_base64url_nopad_for_test(payload.as_bytes())
        );

        let client_ahead_ms = server_iat_ms + 1_800_000;
        let resolved_ahead = resolve_client_token_expires_at_ms(
            &jwt,
            Timestamp::from_millis(server_exp_ms),
            client_ahead_ms,
        );
        assert_eq!(resolved_ahead, client_ahead_ms + ttl_ms);
        assert!(!should_defer_initial_bearer_for_refresh(
            true,
            true,
            Some(resolved_ahead),
            client_ahead_ms
        ));

        let client_behind_ms = server_iat_ms - 1_800_000;
        let resolved_behind = resolve_client_token_expires_at_ms(
            &jwt,
            Timestamp::from_millis(server_exp_ms),
            client_behind_ms,
        );
        assert_eq!(resolved_behind, client_behind_ms + ttl_ms);
        assert!(!should_defer_initial_bearer_for_refresh(
            true,
            true,
            Some(resolved_behind),
            client_behind_ms
        ));

        // Simulate real wall-clock forward drift (+30 min ahead of server clock): proactive
        // deadline must schedule ~840s out rather than spinning at 0 ms.
        let live_now_instant = tokio::time::Instant::now();
        let live_now_ms = current_wall_timestamp().as_millis();
        let drifted_server_iat = live_now_ms.saturating_sub(1_800_000);
        let drifted_server_exp = drifted_server_iat.saturating_add(ttl_ms);
        let drifted_payload = format!(
            r#"{{"issued_at":{drifted_server_iat},"expires_at":{drifted_server_exp}}}"#
        );
        let drifted_jwt = format!(
            "{header}.{}.{sig}",
            encode_base64url_nopad_for_test(drifted_payload.as_bytes())
        );
        let resolved_live = resolve_client_token_expires_at_ms(
            &drifted_jwt,
            Timestamp::from_millis(drifted_server_exp),
            live_now_ms,
        );
        assert_eq!(resolved_live, live_now_ms.saturating_add(ttl_ms));
        let proactive_deadline =
            compute_proactive_refresh_deadline(true, true, Some(resolved_live));
        assert!(
            proactive_deadline.is_some_and(|d| d > live_now_instant + Duration::from_secs(800)),
            "translated token under +30 min forward clock drift must schedule ~840s ahead"
        );

        // Inverted claims clamp negative TTL to 0.
        let inverted_payload =
            format!(r#"{{"issued_at":{server_exp_ms},"expires_at":{server_iat_ms}}}"#);
        let inverted_jwt = format!(
            "{header}.{}.{sig}",
            encode_base64url_nopad_for_test(inverted_payload.as_bytes())
        );
        assert_eq!(
            resolve_client_token_expires_at_ms(
                &inverted_jwt,
                Timestamp::from_millis(server_exp_ms),
                client_ahead_ms,
            ),
            client_ahead_ms
        );

        // Missing issued_at claim and non-JWT opaque tokens cleanly fall back to server_expires_at.
        let no_iat_payload = format!(r#"{{"expires_at":{server_exp_ms}}}"#);
        let no_iat_jwt = format!(
            "{header}.{}.{sig}",
            encode_base64url_nopad_for_test(no_iat_payload.as_bytes())
        );
        assert_eq!(
            resolve_client_token_expires_at_ms(
                &no_iat_jwt,
                Timestamp::from_millis(server_exp_ms),
                client_ahead_ms,
            ),
            server_exp_ms
        );
        assert_eq!(
            resolve_client_token_expires_at_ms(
                "opaque-non-jwt-token",
                Timestamp::from_millis(server_exp_ms),
                client_ahead_ms,
            ),
            server_exp_ms
        );
    }

    #[tokio::test]
    async fn post_refresh_cooldown_and_disconnect_backoff_prevent_zero_ms_spin() {
        let now_instant = tokio::time::Instant::now();
        let now_ms = current_wall_timestamp().as_millis();

        // Short access_token_ttl <= 60s or already-past opaque fallback must still wait >= 30s.
        let short_ttl_deadline =
            compute_post_refresh_deadline(now_instant, Some(now_ms.saturating_add(30_000)));
        assert!(
            short_ttl_deadline.is_some_and(|d| d >= now_instant + MIN_POST_REFRESH_COOLDOWN),
            "short server TTL must be floored by MIN_POST_REFRESH_COOLDOWN"
        );
        let past_fallback_deadline =
            compute_post_refresh_deadline(now_instant, Some(now_ms.saturating_sub(5_000)));
        assert!(
            past_fallback_deadline.is_some_and(|d| d >= now_instant + MIN_POST_REFRESH_COOLDOWN),
            "expired fallback after refresh must be floored by MIN_POST_REFRESH_COOLDOWN"
        );
        let normal_ttl_deadline =
            compute_post_refresh_deadline(now_instant, Some(now_ms.saturating_add(900_000)));
        assert!(
            normal_ttl_deadline.is_some_and(|d| d > now_instant + Duration::from_secs(800)),
            "900s token must keep full ~840s proactive schedule"
        );

        // Disconnect refresh backoff: 1st attempt is immediate; repeat attempts before OnlineFullDuplex
        // back off exponentially and saturate at 64s.
        let base = tokio::time::Instant::now();
        assert_eq!(compute_disconnect_refresh_deadline(base, 0, 0, None), base);
        assert_eq!(
            compute_disconnect_refresh_deadline(base, 0, 1, None),
            base + Duration::from_secs(2)
        );
        assert_eq!(
            compute_disconnect_refresh_deadline(base, 0, 2, None),
            base + Duration::from_secs(4)
        );
        assert_eq!(
            compute_disconnect_refresh_deadline(base, 0, 3, None),
            base + Duration::from_secs(8)
        );
        assert_eq!(
            compute_disconnect_refresh_deadline(base, 0, 6, None),
            base + Duration::from_secs(64)
        );
        assert_eq!(
            compute_disconnect_refresh_deadline(base, 0, 10, None),
            base + Duration::from_secs(64)
        );
        assert_eq!(
            compute_disconnect_refresh_deadline(base, 4, 1, None),
            base + Duration::from_secs(16)
        );

        // Recent successful refresh enforces MIN_POST_REFRESH_COOLDOWN even when failure_rank == 0.
        let shortly_after = base + Duration::from_secs(5);
        assert_eq!(
            compute_disconnect_refresh_deadline(shortly_after, 0, 0, Some(base)),
            base + MIN_POST_REFRESH_COOLDOWN
        );
        // Once cooldown has elapsed, immediate 1st recovery attempt is allowed again.
        let well_after = base + Duration::from_secs(60);
        assert_eq!(
            compute_disconnect_refresh_deadline(well_after, 0, 0, Some(base)),
            well_after
        );
    }
}
