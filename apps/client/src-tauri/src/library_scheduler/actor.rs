use std::{
    collections::{BTreeMap, HashMap, HashSet},
    num::NonZeroUsize,
    ops::ControlFlow,
    sync::Arc,
    time::Duration,
};

use shiro_client_engine::db::{
    BookTagBindingView, BookshelfCardView, ClientReadPool, GroupTreeNodeView, TagTreeNodeView,
    query_archived_books, query_book_bookmarks, query_book_detail, query_book_spans,
    query_book_tag_index, query_bookshelf_cards, query_group_tree, query_tag_tree,
};
use shiro_client_engine::{
    BookEvictionHandler as EngineBookEvictionHandler, BookEvictionNotice, BookEvictionReceiver,
    RegionKind,
};
use shiro_domain::BookId;
use shiro_protocol::ValidatedRuntimeConfig;
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

use crate::{
    dto::{
        ArchivedBookDto, ArchivedItemDto, BookDetailDto, BookSpanItemDto, BookSummaryDto,
        BookTagIndexEntryDto, BookTagOutput, BookmarkItemDto, GroupTreeNodeDto, TagTreeNodeDto,
    },
    library_scheduler::{
        cache::{KeyedCollectionCache, KeyedItem, RegionCacheStore, SnapshotRegionCache},
        protocol::{
            LibraryRegion, SchedulerDiagnostics, SharedWireFrame, WireClientNotificationEvent,
            WireDiffUpserts, WireLibraryRegion, WireLibraryRegionFrame, WireSnapshotData,
        },
    },
};

/// Default micro-batch coalescing window for dirty region invalidations (`15ms`).
pub const DEFAULT_COALESCE_WINDOW: Duration = Duration::from_millis(15);

const SCHEDULER_CMD_CHANNEL_CAPACITY: usize = 256;
const SCHEDULER_FRAME_CHANNEL_CAPACITY: usize = 256;
const NOTIFICATION_CHANNEL_CAPACITY: usize = 256;
const BOOK_EVICTION_CHANNEL_CAPACITY: usize = 64;
const BOOK_EVICTION_CHANNEL_CAPACITY_NZ: NonZeroUsize =
    match NonZeroUsize::new(BOOK_EVICTION_CHANNEL_CAPACITY) {
        Some(capacity) => capacity,
        None => NonZeroUsize::MIN,
    };

/// Zero-hydration `L5: shiro-client-engine` read pool and bounded invalidation/eviction handles
/// attached to [`LibrarySchedulerActor`].
pub struct AttachedEnginePool {
    pub read_pool: ClientReadPool,
    pub cfg: ValidatedRuntimeConfig,
    pub dirty_regions_rx: mpsc::Receiver<Vec<RegionKind>>,
    pub eviction: EngineBookEvictionHandler,
}

struct EnginePoolState {
    read_pool: ClientReadPool,
    cfg: ValidatedRuntimeConfig,
    dirty_regions_rx: Option<mpsc::Receiver<Vec<RegionKind>>>,
    eviction: EngineBookEvictionHandler,
}

impl From<AttachedEnginePool> for EnginePoolState {
    fn from(pool: AttachedEnginePool) -> Self {
        Self {
            read_pool: pool.read_pool,
            cfg: pool.cfg,
            dirty_regions_rx: Some(pool.dirty_regions_rx),
            eviction: pool.eviction,
        }
    }
}

enum FrameSink {
    Tauri(tauri::ipc::Channel<SharedWireFrame>),
    Memory(mpsc::Sender<SharedWireFrame>),
}

impl FrameSink {
    fn is_closed(&self) -> bool {
        match self {
            Self::Tauri(_) => false,
            Self::Memory(tx) => tx.is_closed(),
        }
    }

    fn send(&self, frame: SharedWireFrame) -> bool {
        match self {
            Self::Tauri(channel) => channel.send(frame).is_ok(),
            Self::Memory(tx) => match tx.try_send(frame) {
                Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => true,
                Err(mpsc::error::TrySendError::Closed(_)) => false,
            },
        }
    }
}

struct WindowSession {
    sink: FrameSink,
    subscriptions: HashSet<LibraryRegion>,
}

enum SchedulerCommand {
    Connect {
        window_label: String,
        sink: FrameSink,
        ack: oneshot::Sender<()>,
    },
    Subscribe {
        window_label: String,
        region: LibraryRegion,
        ack: oneshot::Sender<()>,
    },
    Unsubscribe {
        window_label: String,
        region: LibraryRegion,
        ack: oneshot::Sender<()>,
    },
    RemoveWindow {
        window_label: String,
        ack: Option<oneshot::Sender<()>>,
    },
    SyncPendingInvalidations {
        ack: oneshot::Sender<()>,
    },
    AttachEnginePool {
        pool: AttachedEnginePool,
        ack: oneshot::Sender<()>,
    },
    DetachEnginePool {
        ack: oneshot::Sender<()>,
    },
    InvalidateRegions {
        regions: Vec<RegionKind>,
        ack: oneshot::Sender<()>,
    },
    NotifyBookEviction {
        notice: BookEvictionNotice,
        ack: oneshot::Sender<()>,
    },
    SubscribeBookEvictions {
        tx: mpsc::Sender<BookEvictionNotice>,
        ack: oneshot::Sender<()>,
    },
    PublishNotification {
        event: WireClientNotificationEvent,
        ack: oneshot::Sender<()>,
    },
    SubscribeNotifications {
        tx: mpsc::Sender<WireClientNotificationEvent>,
        ack: oneshot::Sender<()>,
    },
    Diagnostics {
        reply: oneshot::Sender<SchedulerDiagnostics>,
    },
    Shutdown {
        ack: oneshot::Sender<()>,
    },
}

/// Cloneable handle to the single-owner [`LibrarySchedulerActor`].
#[derive(Clone, Debug)]
pub struct LibrarySchedulerHandle {
    cmd_tx: mpsc::Sender<SchedulerCommand>,
    eviction_handler: EngineBookEvictionHandler,
}

impl LibrarySchedulerHandle {
    pub fn new(initial_engine: Option<AttachedEnginePool>) -> Self {
        Self::with_coalesce_window(initial_engine, DEFAULT_COALESCE_WINDOW)
    }

    pub fn with_coalesce_window(
        initial_engine: Option<AttachedEnginePool>,
        coalesce_window: Duration,
    ) -> Self {
        Self::spawn_generic(initial_engine, coalesce_window)
    }
}

impl LibrarySchedulerHandle {
    pub fn spawn_generic(
        initial_engine: Option<AttachedEnginePool>,
        coalesce_window: Duration,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel(SCHEDULER_CMD_CHANNEL_CAPACITY);
        let (eviction_handler, eviction_rx) =
            EngineBookEvictionHandler::bounded_channel(BOOK_EVICTION_CHANNEL_CAPACITY_NZ);
        let actor =
            LibrarySchedulerActor::new(cmd_rx, eviction_rx, initial_engine, coalesce_window);
        tokio::spawn(actor.run());
        Self {
            cmd_tx,
            eviction_handler,
        }
    }

    /// Registers or replaces the outbound frame channel for `window_label`.
    ///
    /// Any previous session under `window_label` (e.g., on F5 reload) is cleared first,
    /// freeing region caches whose subscriber set becomes empty.
    pub async fn connect(
        &self,
        window_label: impl Into<String>,
        channel: tauri::ipc::Channel<SharedWireFrame>,
    ) {
        self.connect_sink(window_label.into(), FrameSink::Tauri(channel))
            .await;
    }

    /// Connects a bounded in-memory frame receiver for headless integration and unit tests.
    pub async fn connect_memory_channel(
        &self,
        window_label: impl Into<String>,
    ) -> mpsc::Receiver<SharedWireFrame> {
        let (tx, rx) = mpsc::channel(SCHEDULER_FRAME_CHANNEL_CAPACITY);
        self.connect_sink(window_label.into(), FrameSink::Memory(tx))
            .await;
        rx
    }

    async fn connect_sink(&self, window_label: String, sink: FrameSink) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::Connect {
                window_label,
                sink,
                ack: ack_tx,
            })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Idempotently subscribes `window_label` to `region` and pushes a fresh `Snapshot`.
    pub async fn subscribe(&self, window_label: impl Into<String>, region: LibraryRegion) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::Subscribe {
                window_label: window_label.into(),
                region,
                ack: ack_tx,
            })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Unsubscribes `window_label` from `region`, evicting the region cache if no subscribers remain.
    pub async fn unsubscribe(&self, window_label: impl Into<String>, region: LibraryRegion) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::Unsubscribe {
                window_label: window_label.into(),
                region,
                ack: ack_tx,
            })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Non-blocking window cleanup invoked from `WindowEvent::Destroyed`.
    pub fn remove_window(&self, window_label: impl Into<String>) {
        let _ = self.cmd_tx.try_send(SchedulerCommand::RemoveWindow {
            window_label: window_label.into(),
            ack: None,
        });
    }

    /// Awaited window cleanup for deterministic tests.
    pub async fn remove_window_and_wait(&self, window_label: impl Into<String>) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::RemoveWindow {
                window_label: window_label.into(),
                ack: Some(ack_tx),
            })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Attaches an `L5: shiro-client-engine` [`ClientReadPool`] with its validated runtime config,
    /// bounded dirty-region stream, and eviction channel, immediately replaying initial snapshots
    /// for all active subscriptions.
    pub async fn attach_engine_pool(&self, pool: AttachedEnginePool) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::AttachEnginePool { pool, ack: ack_tx })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Detaches the `L5: shiro-client-engine` read pool and clears cached region state while
    /// preserving window sessions and subscriptions for subsequent reattachment.
    pub async fn detach_engine_pool(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::DetachEnginePool { ack: ack_tx })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Marks the specified [`RegionKind`] regions dirty so active subscribers receive coalesced
    /// updates after `cfg.ui_diff_coalesce_window()`.
    pub async fn invalidate_regions(&self, regions: Vec<RegionKind>) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::InvalidateRegions {
                regions,
                ack: ack_tx,
            })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Forwards an engine [`BookEvictionNotice`] to the attached engine eviction channel and any
    /// active bounded eviction subscribers.
    pub async fn notify_book_eviction(&self, notice: BookEvictionNotice) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::NotifyBookEviction {
                notice,
                ack: ack_tx,
            })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Broadcasts a side-channel [`WireClientNotificationEvent`] to all active notification
    /// subscribers over bounded channels.
    pub async fn publish_notification(&self, event: WireClientNotificationEvent) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::PublishNotification { event, ack: ack_tx })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Registers a bounded side-channel receiver for [`WireClientNotificationEvent`] broadcasts.
    pub async fn subscribe_notifications(&self) -> mpsc::Receiver<WireClientNotificationEvent> {
        let (tx, rx) = mpsc::channel(NOTIFICATION_CHANNEL_CAPACITY);
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::SubscribeNotifications { tx, ack: ack_tx })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
        rx
    }

    /// Returns a cloneable bounded [`EngineBookEvictionHandler`] (`capacity = 64`).
    pub fn eviction_handler(&self) -> EngineBookEvictionHandler {
        self.eviction_handler.clone()
    }

    /// Registers a bounded receiver (`capacity = 64`) for [`BookEvictionNotice`] broadcasts.
    pub async fn subscribe_book_evictions(&self) -> mpsc::Receiver<BookEvictionNotice> {
        let (tx, rx) = mpsc::channel(BOOK_EVICTION_CHANNEL_CAPACITY);
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::SubscribeBookEvictions { tx, ack: ack_tx })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
        rx
    }

    /// Drains already-enqueued engine dirty-region invalidations without bypassing the region
    /// coalescing window.
    pub async fn sync_pending_invalidations(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::SyncPendingInvalidations { ack: ack_tx })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Queries point-in-time scheduler diagnostics after processing previously queued commands
    /// and pending invalidations.
    pub async fn diagnostics(&self) -> Option<SchedulerDiagnostics> {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::Diagnostics { reply: reply_tx })
            .await
            .is_ok()
        {
            reply_rx.await.ok()
        } else {
            None
        }
    }

    /// Drains and terminates [`LibrarySchedulerActor`], releasing all database handles.
    pub async fn shutdown(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::Shutdown { ack: ack_tx })
            .await
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }
}

/// Single-owner reactive library scheduler and window fan-out actor.
///
/// Exclusively owns window sessions, monomorphized region caches, dirty-region coalescing
/// state, and attached read-side query services by value via `&mut self` without any locks.
struct LibrarySchedulerActor {
    cmd_rx: mpsc::Receiver<SchedulerCommand>,
    _eviction_rx: BookEvictionReceiver,
    attached_engine: Option<EnginePoolState>,
    sessions: HashMap<String, WindowSession>,
    region_subscribers: HashMap<LibraryRegion, HashSet<String>>,
    caches: RegionCacheStore,
    dirty_regions: HashSet<LibraryRegion>,
    flush_deadline: Option<Instant>,
    coalesce_window: Duration,
    projection_queries: u64,
    book_eviction_subscribers: Vec<mpsc::Sender<BookEvictionNotice>>,
    notification_subscribers: Vec<mpsc::Sender<WireClientNotificationEvent>>,
}

impl LibrarySchedulerActor {
    fn new(
        cmd_rx: mpsc::Receiver<SchedulerCommand>,
        eviction_rx: BookEvictionReceiver,
        initial_engine: Option<AttachedEnginePool>,
        coalesce_window: Duration,
    ) -> Self {
        Self {
            cmd_rx,
            _eviction_rx: eviction_rx,
            attached_engine: initial_engine.map(EnginePoolState::from),
            sessions: HashMap::new(),
            region_subscribers: HashMap::new(),
            caches: RegionCacheStore::default(),
            dirty_regions: HashSet::new(),
            flush_deadline: None,
            coalesce_window,
            projection_queries: 0,
            book_eviction_subscribers: Vec::new(),
            notification_subscribers: Vec::new(),
        }
    }

    fn has_attached_source(&self) -> bool {
        self.attached_engine.is_some()
    }

    fn effective_coalesce_window(&self) -> Duration {
        self.attached_engine
            .as_ref()
            .map_or(self.coalesce_window, |engine| {
                engine.cfg.ui_diff_coalesce_window()
            })
    }

    async fn run(mut self) {
        loop {
            let maybe_deadline = if self.has_attached_source() {
                self.flush_deadline
            } else {
                None
            };
            tokio::select! {
                biased;

                maybe_cmd = self.cmd_rx.recv() => {
                    match maybe_cmd {
                        Some(cmd) => {
                            if self.handle_command(cmd).await == ControlFlow::Break(()) {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                regions = recv_dirty_regions(&mut self.attached_engine) => {
                    self.prune_closed_sessions();
                    self.handle_engine_dirty_regions(regions);
                }
                () = async {
                    match maybe_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    self.flush_deadline = None;
                    self.drain_pending_invalidations();
                    self.flush_all_dirty().await;
                }
            }
        }
    }

    async fn handle_command(&mut self, command: SchedulerCommand) -> ControlFlow<()> {
        match command {
            SchedulerCommand::Connect {
                window_label,
                sink,
                ack,
            } => {
                self.remove_session(&window_label);
                if !sink.is_closed() {
                    self.sessions.insert(
                        window_label,
                        WindowSession {
                            sink,
                            subscriptions: HashSet::new(),
                        },
                    );
                }
                let _ = ack.send(());
            }
            SchedulerCommand::Subscribe {
                window_label,
                region,
                ack,
            } => {
                self.handle_subscribe(&window_label, region).await;
                let _ = ack.send(());
            }
            SchedulerCommand::Unsubscribe {
                window_label,
                region,
                ack,
            } => {
                self.unsubscribe_session(&window_label, &region);
                self.prune_closed_sessions();
                let _ = ack.send(());
            }
            SchedulerCommand::RemoveWindow { window_label, ack } => {
                self.remove_session(&window_label);
                if let Some(ack) = ack {
                    let _ = ack.send(());
                }
            }
            SchedulerCommand::SyncPendingInvalidations { ack } => {
                self.drain_pending_invalidations();
                let _ = ack.send(());
            }
            SchedulerCommand::AttachEnginePool { pool, ack } => {
                self.handle_attach_engine_pool(pool).await;
                let _ = ack.send(());
            }
            SchedulerCommand::DetachEnginePool { ack } => {
                self.attached_engine = None;
                self.caches.clear();
                self.dirty_regions.clear();
                self.flush_deadline = None;
                let _ = ack.send(());
            }
            SchedulerCommand::InvalidateRegions { regions, ack } => {
                self.prune_closed_sessions();
                self.handle_engine_dirty_regions(regions);
                let _ = ack.send(());
            }
            SchedulerCommand::NotifyBookEviction { notice, ack } => {
                self.handle_book_eviction(notice);
                let _ = ack.send(());
            }
            SchedulerCommand::SubscribeBookEvictions { tx, ack } => {
                self.book_eviction_subscribers
                    .retain(|sub| !sub.is_closed());
                if !tx.is_closed() {
                    self.book_eviction_subscribers.push(tx);
                }
                let _ = ack.send(());
            }
            SchedulerCommand::PublishNotification { event, ack } => {
                self.broadcast_notification(event);
                let _ = ack.send(());
            }
            SchedulerCommand::SubscribeNotifications { tx, ack } => {
                self.notification_subscribers.retain(|sub| !sub.is_closed());
                if !tx.is_closed() {
                    self.notification_subscribers.push(tx);
                }
                let _ = ack.send(());
            }
            SchedulerCommand::Diagnostics { reply } => {
                self.drain_pending_invalidations();
                self.prune_closed_sessions();
                let _ = reply.send(SchedulerDiagnostics {
                    active_sessions: self.sessions.len(),
                    subscribed_regions: self.region_subscribers.len(),
                    cached_regions: self.caches.cached_region_count(),
                    dirty_regions: self.dirty_regions.len(),
                    projection_queries: self.projection_queries,
                });
            }
            SchedulerCommand::Shutdown { ack } => {
                self.attached_engine = None;
                self.caches.clear();
                self.dirty_regions.clear();
                self.flush_deadline = None;
                self.sessions.clear();
                self.region_subscribers.clear();
                self.book_eviction_subscribers.clear();
                self.notification_subscribers.clear();
                let _ = ack.send(());
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }

    fn drain_pending_invalidations(&mut self) {
        let mut drained_regions = Vec::new();
        if let Some(engine) = self.attached_engine.as_mut()
            && let Some(rx) = engine.dirty_regions_rx.as_mut()
        {
            loop {
                match rx.try_recv() {
                    Ok(regions) => drained_regions.extend(regions),
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        engine.dirty_regions_rx = None;
                        break;
                    }
                }
            }
        }
        if !drained_regions.is_empty() {
            self.prune_closed_sessions();
            self.handle_engine_dirty_regions(drained_regions);
        }
    }

    async fn handle_attach_engine_pool(&mut self, pool: AttachedEnginePool) {
        self.prune_closed_sessions();
        self.attached_engine = None;
        self.caches.clear();
        self.dirty_regions.clear();
        self.flush_deadline = None;
        self.attached_engine = Some(EnginePoolState::from(pool));
        self.replay_subscribed_regions().await;
    }

    async fn replay_subscribed_regions(&mut self) {
        let mut regions: Vec<LibraryRegion> = self
            .region_subscribers
            .iter()
            .filter(|(_, subs)| !subs.is_empty())
            .map(|(region, _)| region.clone())
            .collect();
        regions.sort_by_key(LibraryRegion::sort_key);

        for region in regions {
            if let Some(snapshot_frame) = self.initialize_region_cache(&region).await {
                self.broadcast_to_region(&region, snapshot_frame, None);
            }
        }
    }

    fn handle_engine_dirty_regions(&mut self, regions: Vec<RegionKind>) {
        for kind in regions {
            self.mark_region_dirty(map_region_kind(kind));
        }
        if !self.dirty_regions.is_empty() && self.flush_deadline.is_none() {
            self.flush_deadline = Some(Instant::now() + self.effective_coalesce_window());
        }
    }

    fn handle_book_eviction(&mut self, notice: BookEvictionNotice) {
        self.broadcast_book_eviction(&notice);
        if let Some(engine) = self.attached_engine.as_ref()
            && let Err(err) = engine.eviction.try_notify(notice)
        {
            tracing::warn!(error = %err, "failed to enqueue engine book eviction notice");
        }
    }

    fn broadcast_book_eviction(&mut self, notice: &BookEvictionNotice) {
        self.book_eviction_subscribers
            .retain(|tx| match tx.try_send(notice.clone()) {
                Ok(()) => true,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    tracing::warn!(
                        reason = ?notice.reason,
                        "bounded book eviction subscriber channel full; dropping notice"
                    );
                    true
                }
                Err(mpsc::error::TrySendError::Closed(_)) => false,
            });
    }

    fn broadcast_notification(&mut self, event: WireClientNotificationEvent) {
        self.notification_subscribers
            .retain(|tx| match tx.try_send(event.clone()) {
                Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => true,
                Err(mpsc::error::TrySendError::Closed(_)) => false,
            });
    }

    async fn handle_subscribe(&mut self, window_label: &str, region: LibraryRegion) {
        let Some(session) = self.sessions.get_mut(window_label) else {
            return;
        };
        if session.sink.is_closed() {
            self.remove_session(window_label);
            return;
        }

        session.subscriptions.insert(region.clone());
        self.region_subscribers
            .entry(region.clone())
            .or_default()
            .insert(window_label.to_owned());

        if !self.has_attached_source() {
            return;
        }

        // Observe invalidations emitted immediately before this subscribe command before
        // deciding whether the region cache is clean or needs an early flush.
        self.drain_pending_invalidations();

        if !self.caches.contains(&region) {
            self.dirty_regions.remove(&region);
            if self.dirty_regions.is_empty() {
                self.flush_deadline = None;
            }
            if let Some(snapshot_frame) = self.initialize_region_cache(&region).await {
                self.send_to_session(window_label, snapshot_frame);
            }
            return;
        }

        if self.dirty_regions.remove(&region) {
            if self.dirty_regions.is_empty() {
                self.flush_deadline = None;
            }
            self.flush_region_for_subscribe(window_label, &region).await;
            return;
        }

        if let Some(snapshot_frame) = self.caches.snapshot_frame(&region) {
            self.send_to_session(window_label, snapshot_frame);
        }
    }

    fn has_active_subscribers(&self, region: &LibraryRegion) -> bool {
        self.region_subscribers
            .get(region)
            .is_some_and(|subs| !subs.is_empty())
    }

    fn mark_region_dirty(&mut self, region: LibraryRegion) {
        if self.has_active_subscribers(&region) {
            self.dirty_regions.insert(region);
        }
    }

    async fn fetch_bookshelf(&self) -> Option<Result<Vec<BookSummaryDto>, String>> {
        let engine = self.attached_engine.as_ref()?;
        Some(
            query_bookshelf_cards(&engine.read_pool)
                .await
                .map(project_bookshelf_cards)
                .map_err(|err| err.to_string()),
        )
    }

    async fn fetch_archived_items(&self) -> Option<Result<Vec<ArchivedItemDto>, String>> {
        let engine = self.attached_engine.as_ref()?;
        Some(
            query_archived_books(&engine.read_pool)
                .await
                .map(project_archived_items)
                .map_err(|err| err.to_string()),
        )
    }

    async fn fetch_group_tree(&self) -> Option<Result<Vec<GroupTreeNodeDto>, String>> {
        let engine = self.attached_engine.as_ref()?;
        Some(
            query_group_tree(&engine.read_pool)
                .await
                .map(|nodes| build_group_tree_dtos(&nodes))
                .map_err(|err| err.to_string()),
        )
    }

    async fn fetch_tag_tree(&self) -> Option<Result<Vec<TagTreeNodeDto>, String>> {
        let engine = self.attached_engine.as_ref()?;
        Some(
            query_tag_tree(&engine.read_pool)
                .await
                .map(|nodes| build_tag_tree_dtos(&nodes))
                .map_err(|err| err.to_string()),
        )
    }

    async fn fetch_bookshelf_tag_index(
        &self,
    ) -> Option<Result<Vec<BookTagIndexEntryDto>, String>> {
        let engine = self.attached_engine.as_ref()?;
        Some(
            query_book_tag_index(&engine.read_pool)
                .await
                .map(|bindings| build_book_tag_index_dtos(&bindings))
                .map_err(|err| err.to_string()),
        )
    }

    async fn fetch_book_detail(&self, book_id: BookId) -> Option<Result<Option<BookDetailDto>, String>> {
        let engine = self.attached_engine.as_ref()?;
        Some(
            query_book_detail(&engine.read_pool, book_id)
                .await
                .map(|detail| detail.as_ref().map(BookDetailDto::from))
                .map_err(|err| err.to_string()),
        )
    }

    async fn fetch_book_bookmarks(
        &self,
        book_id: BookId,
    ) -> Option<Result<Vec<BookmarkItemDto>, String>> {
        let engine = self.attached_engine.as_ref()?;
        Some(
            query_book_bookmarks(&engine.read_pool, book_id)
                .await
                .map(|items| items.iter().map(BookmarkItemDto::from).collect())
                .map_err(|err| err.to_string()),
        )
    }

    async fn fetch_book_highlights(
        &self,
        book_id: BookId,
    ) -> Option<Result<Vec<BookSpanItemDto>, String>> {
        let engine = self.attached_engine.as_ref()?;
        Some(
            query_book_spans(&engine.read_pool, book_id)
                .await
                .map(|items| items.iter().map(BookSpanItemDto::from).collect())
                .map_err(|err| err.to_string()),
        )
    }

    async fn initialize_region_cache(&mut self, region: &LibraryRegion) -> Option<SharedWireFrame> {
        let wire_region = WireLibraryRegion::from(region);
        self.projection_queries += 1;

        match region {
            LibraryRegion::Bookshelf => match self.fetch_bookshelf().await? {
                Ok(items) => {
                    let cache = KeyedCollectionCache::new(items);
                    let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                        region: wire_region,
                        rev: cache.rev(),
                        data: WireSnapshotData::Bookshelf(cache.snapshot_items()),
                    }));
                    self.caches.bookshelf = Some(cache);
                    Some(frame)
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to project bookshelf snapshot");
                    None
                }
            },
            LibraryRegion::ArchivedItems => match self.fetch_archived_items().await? {
                Ok(items) => {
                    let cache = KeyedCollectionCache::new(items);
                    let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                        region: wire_region,
                        rev: cache.rev(),
                        data: WireSnapshotData::ArchivedItems(cache.snapshot_items()),
                    }));
                    self.caches.archived_items = Some(cache);
                    Some(frame)
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to project archived items snapshot");
                    None
                }
            },
            LibraryRegion::GroupTree => match self.fetch_group_tree().await? {
                Ok(nodes) => {
                    let cache = SnapshotRegionCache::new(nodes);
                    let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                        region: wire_region,
                        rev: cache.rev(),
                        data: WireSnapshotData::GroupTree(cache.snapshot_value()),
                    }));
                    self.caches.group_tree = Some(cache);
                    Some(frame)
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to project group tree snapshot");
                    None
                }
            },
            LibraryRegion::TagTree => match self.fetch_tag_tree().await? {
                Ok(dtos) => {
                    let cache = SnapshotRegionCache::new(dtos);
                    let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                        region: wire_region,
                        rev: cache.rev(),
                        data: WireSnapshotData::TagTree(cache.snapshot_value()),
                    }));
                    self.caches.tag_tree = Some(cache);
                    Some(frame)
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to project tag tree snapshot");
                    None
                }
            },
            LibraryRegion::BookshelfTagIndex => match self.fetch_bookshelf_tag_index().await? {
                Ok(entries) => {
                    let cache = KeyedCollectionCache::new(entries);
                    let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                        region: wire_region,
                        rev: cache.rev(),
                        data: WireSnapshotData::BookshelfTagIndex(cache.snapshot_items()),
                    }));
                    self.caches.bookshelf_tag_index = Some(cache);
                    Some(frame)
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to project bookshelf tag index snapshot");
                    None
                }
            },
            LibraryRegion::BookDetail { book_id } => match self.fetch_book_detail(*book_id).await? {
                Ok(detail) => {
                    let cache = SnapshotRegionCache::new(detail.map(Box::new));
                    let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                        region: wire_region,
                        rev: cache.rev(),
                        data: WireSnapshotData::BookDetail(cache.snapshot_value()),
                    }));
                    self.caches.book_details.insert(*book_id, cache);
                    Some(frame)
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to project book detail snapshot");
                    None
                }
            },
            LibraryRegion::BookBookmarks { book_id } => {
                match self.fetch_book_bookmarks(*book_id).await? {
                    Ok(items) => {
                        let cache = KeyedCollectionCache::new(items);
                        let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                            region: wire_region,
                            rev: cache.rev(),
                            data: WireSnapshotData::BookBookmarks(cache.snapshot_items()),
                        }));
                        self.caches.book_bookmarks.insert(*book_id, cache);
                        Some(frame)
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to project book bookmarks snapshot");
                        None
                    }
                }
            }
            LibraryRegion::BookHighlights { book_id } => {
                match self.fetch_book_highlights(*book_id).await? {
                    Ok(items) => {
                        let cache = KeyedCollectionCache::new(items);
                        let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                            region: wire_region,
                            rev: cache.rev(),
                            data: WireSnapshotData::BookHighlights(cache.snapshot_items()),
                        }));
                        self.caches.book_highlights.insert(*book_id, cache);
                        Some(frame)
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to project book highlights snapshot");
                        None
                    }
                }
            }
        }
    }

    async fn flush_all_dirty(&mut self) {
        self.prune_closed_sessions();
        if self.dirty_regions.is_empty() || !self.has_attached_source() {
            return;
        }

        let mut regions: Vec<LibraryRegion> = self.dirty_regions.drain().collect();
        regions.sort_by_key(LibraryRegion::sort_key);

        for region in regions {
            if self.has_active_subscribers(&region) {
                self.flush_dirty_region(&region).await;
            }
        }
    }

    async fn flush_dirty_region(&mut self, region: &LibraryRegion) {
        if !self.caches.contains(region) {
            if let Some(snapshot_frame) = self.initialize_region_cache(region).await {
                self.broadcast_to_region(region, snapshot_frame, None);
            }
            return;
        }

        if let Some((Some(update_frame), _)) = self.refresh_cached_region(region, false).await {
            self.broadcast_to_region(region, update_frame, None);
        }
    }

    /// Early-flushes a region waiting in the dirty coalescing window when a `Subscribe` arrives,
    /// preventing any `baseRev` discontinuity between existing and new subscribers.
    async fn flush_region_for_subscribe(&mut self, requester: &str, region: &LibraryRegion) {
        if let Some((maybe_update, maybe_snapshot)) = self.refresh_cached_region(region, true).await
        {
            if let Some(update_frame) = maybe_update {
                self.broadcast_to_region(region, update_frame, Some(requester));
            }
            if let Some(snapshot) = maybe_snapshot {
                self.send_to_session(requester, snapshot);
            }
        }
    }

    async fn refresh_cached_region(
        &mut self,
        region: &LibraryRegion,
        need_requester_snapshot: bool,
    ) -> Option<(Option<SharedWireFrame>, Option<SharedWireFrame>)> {
        self.projection_queries += 1;

        match region {
            LibraryRegion::Bookshelf => match self.fetch_bookshelf().await? {
                Ok(items) => {
                    let cache = self.caches.bookshelf.as_mut()?;
                    Some(build_keyed_flush_frames(
                        cache,
                        items,
                        region,
                        need_requester_snapshot,
                        WireSnapshotData::Bookshelf,
                        WireDiffUpserts::Bookshelf,
                    ))
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to flush bookshelf region");
                    self.caches.evict(region);
                    None
                }
            },
            LibraryRegion::ArchivedItems => match self.fetch_archived_items().await? {
                Ok(items) => {
                    let cache = self.caches.archived_items.as_mut()?;
                    Some(build_keyed_flush_frames(
                        cache,
                        items,
                        region,
                        need_requester_snapshot,
                        WireSnapshotData::ArchivedItems,
                        WireDiffUpserts::ArchivedItems,
                    ))
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to flush archived items region");
                    self.caches.evict(region);
                    None
                }
            },
            LibraryRegion::GroupTree => match self.fetch_group_tree().await? {
                Ok(nodes) => {
                    let cache = self.caches.group_tree.as_mut()?;
                    Some(build_snapshot_flush_frames(
                        cache,
                        nodes,
                        region,
                        need_requester_snapshot,
                        WireSnapshotData::GroupTree,
                    ))
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to flush group tree region");
                    self.caches.evict(region);
                    None
                }
            },
            LibraryRegion::TagTree => match self.fetch_tag_tree().await? {
                Ok(dtos) => {
                    let cache = self.caches.tag_tree.as_mut()?;
                    Some(build_snapshot_flush_frames(
                        cache,
                        dtos,
                        region,
                        need_requester_snapshot,
                        WireSnapshotData::TagTree,
                    ))
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to flush tag tree region");
                    self.caches.evict(region);
                    None
                }
            },
            LibraryRegion::BookshelfTagIndex => match self.fetch_bookshelf_tag_index().await? {
                Ok(entries) => {
                    let cache = self.caches.bookshelf_tag_index.as_mut()?;
                    Some(build_keyed_flush_frames(
                        cache,
                        entries,
                        region,
                        need_requester_snapshot,
                        WireSnapshotData::BookshelfTagIndex,
                        WireDiffUpserts::BookshelfTagIndex,
                    ))
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to flush bookshelf tag index region");
                    self.caches.evict(region);
                    None
                }
            },
            LibraryRegion::BookDetail { book_id } => match self.fetch_book_detail(*book_id).await? {
                Ok(detail) => {
                    let cache = self.caches.book_details.get_mut(book_id)?;
                    Some(build_snapshot_flush_frames(
                        cache,
                        detail.map(Box::new),
                        region,
                        need_requester_snapshot,
                        WireSnapshotData::BookDetail,
                    ))
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to flush book detail region");
                    self.caches.evict(region);
                    None
                }
            },
            LibraryRegion::BookBookmarks { book_id } => {
                match self.fetch_book_bookmarks(*book_id).await? {
                    Ok(items) => {
                        let cache = self.caches.book_bookmarks.get_mut(book_id)?;
                        Some(build_keyed_flush_frames(
                            cache,
                            items,
                            region,
                            need_requester_snapshot,
                            WireSnapshotData::BookBookmarks,
                            WireDiffUpserts::BookBookmarks,
                        ))
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to flush book bookmarks region");
                        self.caches.evict(region);
                        None
                    }
                }
            }
            LibraryRegion::BookHighlights { book_id } => {
                match self.fetch_book_highlights(*book_id).await? {
                    Ok(items) => {
                        let cache = self.caches.book_highlights.get_mut(book_id)?;
                        Some(build_keyed_flush_frames(
                            cache,
                            items,
                            region,
                            need_requester_snapshot,
                            WireSnapshotData::BookHighlights,
                            WireDiffUpserts::BookHighlights,
                        ))
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to flush book highlights region");
                        self.caches.evict(region);
                        None
                    }
                }
            }
        }
    }

    fn send_to_session(&mut self, window_label: &str, frame: SharedWireFrame) {
        let is_dead = match self.sessions.get(window_label) {
            Some(session) => !session.sink.send(frame),
            None => false,
        };
        if is_dead {
            self.remove_session(window_label);
        }
    }

    fn broadcast_to_region(
        &mut self,
        region: &LibraryRegion,
        frame: SharedWireFrame,
        exclude: Option<&str>,
    ) {
        let Some(subscribers) = self.region_subscribers.get(region) else {
            return;
        };
        let mut dead_windows = Vec::new();
        for window_label in subscribers {
            if exclude.is_some_and(|ex| ex == window_label) {
                continue;
            }
            let delivered = self
                .sessions
                .get(window_label)
                .is_some_and(|session| session.sink.send(frame.clone()));
            if !delivered {
                dead_windows.push(window_label.clone());
            }
        }
        for dead in dead_windows {
            self.remove_session(&dead);
        }
    }

    fn unsubscribe_session(&mut self, window_label: &str, region: &LibraryRegion) {
        if let Some(session) = self.sessions.get_mut(window_label) {
            session.subscriptions.remove(region);
        }
        let became_empty = match self.region_subscribers.get_mut(region) {
            Some(subs) => {
                subs.remove(window_label);
                subs.is_empty()
            }
            None => false,
        };
        if became_empty {
            self.region_subscribers.remove(region);
            self.caches.evict(region);
            self.dirty_regions.remove(region);
            if self.dirty_regions.is_empty() {
                self.flush_deadline = None;
            }
        }
    }

    fn remove_session(&mut self, window_label: &str) {
        let Some(session) = self.sessions.remove(window_label) else {
            return;
        };
        for region in session.subscriptions {
            let became_empty = match self.region_subscribers.get_mut(&region) {
                Some(subs) => {
                    subs.remove(window_label);
                    subs.is_empty()
                }
                None => false,
            };
            if became_empty {
                self.region_subscribers.remove(&region);
                self.caches.evict(&region);
                self.dirty_regions.remove(&region);
            }
        }
        if self.dirty_regions.is_empty() {
            self.flush_deadline = None;
        }
    }

    fn prune_closed_sessions(&mut self) {
        let closed_labels: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, state)| state.sink.is_closed())
            .map(|(label, _)| label.clone())
            .collect();
        for label in closed_labels {
            self.remove_session(&label);
        }
    }
}

fn build_keyed_flush_frames<T: KeyedItem<Key = String>>(
    cache: &mut KeyedCollectionCache<T>,
    next_items: Vec<T>,
    region: &LibraryRegion,
    need_requester_snapshot: bool,
    wrap_snapshot: fn(Vec<T>) -> WireSnapshotData,
    wrap_upserts: fn(Vec<T>) -> WireDiffUpserts,
) -> (Option<SharedWireFrame>, Option<SharedWireFrame>) {
    let maybe_diff = cache.reconcile(next_items);
    let diff_frame = maybe_diff.map(|diff| {
        SharedWireFrame(Arc::new(WireLibraryRegionFrame::KeyedDiff {
            region: WireLibraryRegion::from(region),
            base_rev: diff.base_rev,
            rev: diff.rev,
            upserts: wrap_upserts(diff.upserts),
            removed: diff.removed,
        }))
    });
    let snapshot_frame = need_requester_snapshot.then(|| {
        SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
            region: WireLibraryRegion::from(region),
            rev: cache.rev(),
            data: wrap_snapshot(cache.snapshot_items()),
        }))
    });
    (diff_frame, snapshot_frame)
}

fn build_snapshot_flush_frames<T: Clone + PartialEq>(
    cache: &mut SnapshotRegionCache<T>,
    next_value: T,
    region: &LibraryRegion,
    need_requester_snapshot: bool,
    wrap_snapshot: fn(T) -> WireSnapshotData,
) -> (Option<SharedWireFrame>, Option<SharedWireFrame>) {
    let changed = cache.reconcile(next_value).is_some();
    if !changed && !need_requester_snapshot {
        return (None, None);
    }
    let snapshot_frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
        region: WireLibraryRegion::from(region),
        rev: cache.rev(),
        data: wrap_snapshot(cache.snapshot_value()),
    }));
    let update = changed.then(|| snapshot_frame.clone());
    let requester = need_requester_snapshot.then_some(snapshot_frame);
    (update, requester)
}

fn map_region_kind(kind: RegionKind) -> LibraryRegion {
    match kind {
        RegionKind::Bookshelf => LibraryRegion::Bookshelf,
        RegionKind::ArchivedBooks => LibraryRegion::ArchivedItems,
        RegionKind::BookTagIndex => LibraryRegion::BookshelfTagIndex,
        RegionKind::Bookmarks(book_id) => LibraryRegion::BookBookmarks { book_id },
        RegionKind::BookSpans(book_id) => LibraryRegion::BookHighlights { book_id },
        RegionKind::GroupTree => LibraryRegion::GroupTree,
        RegionKind::TagTree => LibraryRegion::TagTree,
        RegionKind::BookDetail(book_id) => LibraryRegion::BookDetail { book_id },
    }
}

fn project_bookshelf_cards(cards: Vec<BookshelfCardView>) -> Vec<BookSummaryDto> {
    cards
        .into_iter()
        .filter(|card| !card.effective_archived)
        .map(BookSummaryDto::from)
        .collect()
}

fn project_archived_items(cards: Vec<BookshelfCardView>) -> Vec<ArchivedItemDto> {
    cards
        .iter()
        .filter(|card| card.effective_archived)
        .map(|card| ArchivedItemDto::Book(ArchivedBookDto::from(card)))
        .collect()
}

fn build_tree_dtos<T, Id, Dto>(
    nodes: &[T],
    include: impl Fn(&T) -> bool,
    id_of: impl Fn(&T) -> Id,
    parent_of: impl Fn(&T) -> Option<Id>,
    to_dto: impl Fn(&T, Vec<Dto>) -> Dto,
) -> Vec<Dto>
where
    Id: Copy + Eq + std::hash::Hash,
{
    let active: Vec<&T> = nodes.iter().filter(|node| include(node)).collect();
    let active_ids: HashSet<Id> = active.iter().map(|node| id_of(node)).collect();
    let mut children_by_parent: HashMap<Option<Id>, Vec<&T>> = HashMap::new();
    for node in active {
        let effective_parent = parent_of(node).filter(|pid| active_ids.contains(pid));
        children_by_parent
            .entry(effective_parent)
            .or_default()
            .push(node);
    }

    fn assemble<T, Id: Copy + Eq + std::hash::Hash, Dto>(
        parent_id: Option<Id>,
        children_by_parent: &HashMap<Option<Id>, Vec<&T>>,
        visited: &mut HashSet<Id>,
        id_of: &impl Fn(&T) -> Id,
        to_dto: &impl Fn(&T, Vec<Dto>) -> Dto,
    ) -> Vec<Dto> {
        let Some(nodes) = children_by_parent.get(&parent_id) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(nodes.len());
        for node in nodes {
            let id = id_of(node);
            if !visited.insert(id) {
                continue;
            }
            let children = assemble(Some(id), children_by_parent, visited, id_of, to_dto);
            out.push(to_dto(node, children));
        }
        out
    }

    let mut visited = HashSet::new();
    assemble(None, &children_by_parent, &mut visited, &id_of, &to_dto)
}

fn build_group_tree_dtos(nodes: &[GroupTreeNodeView]) -> Vec<GroupTreeNodeDto> {
    build_tree_dtos(
        nodes,
        |node| !node.effective_archived,
        |node| node.id,
        |node| node.parent_id,
        |node, children| {
            let mut dto = GroupTreeNodeDto::from(node);
            dto.children = children;
            dto
        },
    )
}

fn build_tag_tree_dtos(nodes: &[TagTreeNodeView]) -> Vec<TagTreeNodeDto> {
    build_tree_dtos(
        nodes,
        |_| true,
        |node| node.id,
        |node| node.parent_id,
        |node, children| {
            let mut dto = TagTreeNodeDto::from(node);
            dto.children = children;
            dto
        },
    )
}

fn build_book_tag_index_dtos(bindings: &[BookTagBindingView]) -> Vec<BookTagIndexEntryDto> {
    let mut by_book: BTreeMap<String, Vec<BookTagOutput>> = BTreeMap::new();
    for binding in bindings {
        by_book
            .entry(binding.book_id.as_uuid().to_string())
            .or_default()
            .push(BookTagOutput::from(binding));
    }
    by_book
        .into_iter()
        .map(|(book_id, tags)| BookTagIndexEntryDto { book_id, tags })
        .collect()
}

async fn recv_dirty_regions(attached_engine: &mut Option<EnginePoolState>) -> Vec<RegionKind> {
    let Some(engine) = attached_engine.as_mut() else {
        return std::future::pending().await;
    };
    let Some(rx) = engine.dirty_regions_rx.as_mut() else {
        return std::future::pending().await;
    };
    match rx.recv().await {
        Some(regions) => regions,
        None => {
            engine.dirty_regions_rx = None;
            std::future::pending().await
        }
    }
}

#[cfg(test)]
mod tests {
    use shiro_client_engine::BookEvictionReason;
    use shiro_domain::NonEmptyVec;

    use super::*;

    #[test]
    fn map_region_kind_maps_static_regions() {
        assert_eq!(
            map_region_kind(RegionKind::Bookshelf),
            LibraryRegion::Bookshelf
        );
        assert_eq!(
            map_region_kind(RegionKind::ArchivedBooks),
            LibraryRegion::ArchivedItems
        );
        assert_eq!(
            map_region_kind(RegionKind::BookTagIndex),
            LibraryRegion::BookshelfTagIndex
        );
        assert_eq!(
            map_region_kind(RegionKind::GroupTree),
            LibraryRegion::GroupTree
        );
        assert_eq!(map_region_kind(RegionKind::TagTree), LibraryRegion::TagTree);
    }

    #[tokio::test]
    async fn notification_side_channel_delivers_and_prunes_closed_subscribers() {
        let handle = LibrarySchedulerHandle::new(None);
        let mut rx_a = handle.subscribe_notifications().await;
        let rx_b = handle.subscribe_notifications().await;
        drop(rx_b);

        let event = WireClientNotificationEvent::CasTransferProgress {
            total_pending: 4,
            completed: 2,
        };
        handle.publish_notification(event.clone()).await;

        let received = rx_a.recv().await;
        assert_eq!(received, Some(event));

        handle.shutdown().await;
        assert_eq!(rx_a.recv().await, None);
    }

    #[tokio::test]
    async fn bounded_channels_handle_subscriptions_and_region_invalidation() {
        let handle = LibrarySchedulerHandle::new(None);
        let _frame_rx = handle.connect_memory_channel("main").await;
        handle.subscribe("main", LibraryRegion::Bookshelf).await;
        handle
            .invalidate_regions(vec![RegionKind::Bookshelf, RegionKind::GroupTree])
            .await;

        let diag = handle.diagnostics().await;
        assert!(diag.is_some());
        if let Some(stats) = diag {
            assert_eq!(stats.active_sessions, 1);
            assert_eq!(stats.subscribed_regions, 1);
            assert_eq!(stats.dirty_regions, 1);
            assert_eq!(stats.projection_queries, 0);
        }

        handle.detach_engine_pool().await;
        let diag_after = handle.diagnostics().await;
        if let Some(stats) = diag_after {
            assert_eq!(stats.dirty_regions, 0);
            assert_eq!(stats.subscribed_regions, 1);
        }

        handle.remove_window("main");
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn book_eviction_channel_delivers_and_prunes_closed_subscribers() {
        let handle = LibrarySchedulerHandle::new(None);
        let _engine_handler = handle.eviction_handler();
        let mut rx_a = handle.subscribe_book_evictions().await;
        let rx_b = handle.subscribe_book_evictions().await;
        drop(rx_b);

        let book_id = BookId::from_uuid(uuid::Uuid::new_v4());
        let notice = BookEvictionNotice {
            book_ids: NonEmptyVec::new(book_id, Vec::new()),
            reason: BookEvictionReason::EffectivelyArchived,
        };
        handle.notify_book_eviction(notice.clone()).await;

        let received = rx_a.recv().await;
        assert_eq!(received, Some(notice));

        handle.shutdown().await;
        assert_eq!(rx_a.recv().await, None);
    }
}
