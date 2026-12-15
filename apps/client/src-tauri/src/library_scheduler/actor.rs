use std::{
    collections::{BTreeMap, HashMap, HashSet},
    num::NonZeroUsize,
    ops::ControlFlow,
    sync::Arc,
    time::Duration,
};

use shiro_client_engine::db::{
    BookTagBindingView, BookshelfCardView, ClientReadPool, GroupTreeNodeView, TagTreeNodeView,
    query_book_bookmarks, query_book_detail, query_book_spans, query_book_tag_index,
    query_bookshelf_cards, query_group_tree, query_tag_tree,
};
use shiro_client_engine::{
    BookEvictionHandler as EngineBookEvictionHandler, BookEvictionNotice, BookEvictionReceiver,
    LibrarySchedulerHandle as EngineLibrarySchedulerHandle, RegionFrame, RegionKind,
    RegionSubscriptionId,
};
use shiro_domain::{BookId, GroupId};
use shiro_protocol::ValidatedRuntimeConfig;
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

use crate::{
    dto::{
        ArchivedBookDto, ArchivedGroupDto, ArchivedItemDto, BookDetailDto, BookSpanItemDto,
        BookSummaryDto, BookTagIndexEntryDto, BookTagOutput, BookmarkItemDto, GroupTreeNodeDto,
        TagTreeNodeDto,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SinkSendStatus {
    Delivered,
    Full,
    Closed,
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

    fn send(&self, frame: SharedWireFrame) -> SinkSendStatus {
        match self {
            Self::Tauri(channel) => {
                if channel.send(frame).is_ok() {
                    SinkSendStatus::Delivered
                } else {
                    SinkSendStatus::Closed
                }
            }
            Self::Memory(tx) => match tx.try_send(frame) {
                Ok(()) => SinkSendStatus::Delivered,
                Err(mpsc::error::TrySendError::Full(_)) => SinkSendStatus::Full,
                Err(mpsc::error::TrySendError::Closed(_)) => SinkSendStatus::Closed,
            },
        }
    }
}

struct WindowSession {
    sink: FrameSink,
    subscriptions: HashSet<LibraryRegion>,
    lagged_regions: HashSet<LibraryRegion>,
}

struct EngineSchedulerBridge {
    engine_scheduler: EngineLibrarySchedulerHandle,
    dirty_regions_tx: mpsc::Sender<Vec<RegionKind>>,
    active: HashMap<RegionKind, (RegionSubscriptionId, tokio::task::JoinHandle<()>)>,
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
    BindEngineScheduler {
        engine_scheduler: EngineLibrarySchedulerHandle,
        dirty_regions_tx: mpsc::Sender<Vec<RegionKind>>,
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

    /// Bridges an `L5: shiro-client-engine` reactive scheduler so remote sync invalidations
    /// (`ServerDelta`, `PrefixCheckpoint`, `ScopedRebase`, `Clock-Heal`, `CAS` eviction)
    /// automatically mark matching subscribed UI regions dirty.
    pub(crate) async fn bind_engine_scheduler(
        &self,
        engine_scheduler: EngineLibrarySchedulerHandle,
        dirty_regions_tx: mpsc::Sender<Vec<RegionKind>>,
    ) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::BindEngineScheduler {
                engine_scheduler,
                dirty_regions_tx,
                ack: ack_tx,
            })
            .await
            .is_ok()
            && ack_rx.await.is_err()
        {
            tracing::debug!("library scheduler closed before BindEngineScheduler ack");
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
    eviction_rx: BookEvictionReceiver,
    eviction_rx_closed: bool,
    attached_engine: Option<EnginePoolState>,
    engine_bridge: Option<EngineSchedulerBridge>,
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
            eviction_rx,
            eviction_rx_closed: false,
            attached_engine: initial_engine.map(EnginePoolState::from),
            engine_bridge: None,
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

                maybe_notice = self.eviction_rx.recv(), if !self.eviction_rx_closed => {
                    match maybe_notice {
                        Some(notice) => self.broadcast_book_eviction(&notice),
                        None => self.eviction_rx_closed = true,
                    }
                }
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
                            lagged_regions: HashSet::new(),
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
            SchedulerCommand::BindEngineScheduler {
                engine_scheduler,
                dirty_regions_tx,
                ack,
            } => {
                self.handle_bind_engine_scheduler(engine_scheduler, dirty_regions_tx)
                    .await;
                if ack.send(()).is_err() {
                    tracing::debug!("BindEngineScheduler caller dropped before ack");
                }
            }
            SchedulerCommand::DetachEnginePool { ack } => {
                self.clear_engine_bridges();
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
                self.clear_engine_bridges();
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
        self.clear_engine_bridges();
        self.attached_engine = None;
        self.caches.clear();
        self.dirty_regions.clear();
        self.flush_deadline = None;
        for session in self.sessions.values_mut() {
            session.lagged_regions.clear();
        }
        self.attached_engine = Some(EnginePoolState::from(pool));
        self.replay_subscribed_regions().await;
    }

    async fn handle_bind_engine_scheduler(
        &mut self,
        engine_scheduler: EngineLibrarySchedulerHandle,
        dirty_regions_tx: mpsc::Sender<Vec<RegionKind>>,
    ) {
        self.clear_engine_bridges();
        self.engine_bridge = Some(EngineSchedulerBridge {
            engine_scheduler,
            dirty_regions_tx,
            active: HashMap::new(),
        });
        self.ensure_required_engine_bridges().await;
    }

    fn desired_engine_region_kinds(&self) -> Vec<RegionKind> {
        let mut regions: Vec<&LibraryRegion> = self
            .region_subscribers
            .iter()
            .filter(|(_, subs)| !subs.is_empty())
            .map(|(region, _)| region)
            .collect();
        regions.sort_by_key(|region| region.sort_key());
        let mut seen = HashSet::new();
        let mut kinds = Vec::new();
        for region in regions {
            for kind in required_engine_region_kinds(region) {
                if seen.insert(kind) {
                    kinds.push(kind);
                }
            }
        }
        kinds
    }

    async fn ensure_required_engine_bridges(&mut self) {
        let desired = self.desired_engine_region_kinds();
        for kind in desired {
            self.ensure_engine_bridge_kind(kind).await;
        }
    }

    async fn ensure_engine_bridge_kind(&mut self, kind: RegionKind) {
        let Some((engine_scheduler, dirty_regions_tx)) = self.engine_bridge.as_ref().and_then(|b| {
            if b.active.contains_key(&kind) {
                None
            } else {
                Some((b.engine_scheduler.clone(), b.dirty_regions_tx.clone()))
            }
        }) else {
            return;
        };
        match engine_scheduler.subscribe(kind).await {
            Ok(mut sub) => {
                let sub_id = sub.id;
                let bridge_task = tokio::spawn(async move {
                    while let Some(frame) = sub.updates.recv().await {
                        match frame {
                            RegionFrame::CoalescedBatchDiff(_)
                            | RegionFrame::InitialSnapshot(_) => {
                                let dirty = if kind == RegionKind::GroupTree {
                                    vec![RegionKind::GroupTree, RegionKind::ArchivedBooks]
                                } else {
                                    vec![kind]
                                };
                                if dirty_regions_tx.send(dirty).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
                if let Some(bridge) = self.engine_bridge.as_mut() {
                    if let Some((old_id, old_task)) =
                        bridge.active.insert(kind, (sub_id, bridge_task))
                    {
                        old_task.abort();
                        let es = bridge.engine_scheduler.clone();
                        tokio::spawn(async move {
                            if let Err(err) = es.unsubscribe(old_id).await {
                                tracing::debug!(error = %err, "engine bridge unsubscribe failed");
                            }
                        });
                    }
                } else {
                    bridge_task.abort();
                    tokio::spawn(async move {
                        if let Err(err) = engine_scheduler.unsubscribe(sub_id).await {
                            tracing::debug!(error = %err, "engine bridge unsubscribe failed");
                        }
                    });
                }
            }
            Err(err) => {
                tracing::warn!(?kind, error = %err, "failed to subscribe engine scheduler bridge");
            }
        }
    }

    fn prune_unused_engine_bridges(&mut self) {
        if self.engine_bridge.is_none() {
            return;
        }
        let desired: HashSet<RegionKind> = self.desired_engine_region_kinds().into_iter().collect();
        if let Some(bridge) = self.engine_bridge.as_mut() {
            let stale_kinds: Vec<RegionKind> = bridge
                .active
                .keys()
                .copied()
                .filter(|kind| !desired.contains(kind))
                .collect();
            if stale_kinds.is_empty() {
                return;
            }
            let es = bridge.engine_scheduler.clone();
            let mut sub_ids = Vec::with_capacity(stale_kinds.len());
            for kind in stale_kinds {
                if let Some((sub_id, task)) = bridge.active.remove(&kind) {
                    task.abort();
                    sub_ids.push(sub_id);
                }
            }
            if !sub_ids.is_empty() {
                tokio::spawn(async move {
                    for sub_id in sub_ids {
                        if let Err(err) = es.unsubscribe(sub_id).await {
                            tracing::debug!(error = %err, "engine bridge unsubscribe failed");
                        }
                    }
                });
            }
        }
    }

    fn clear_engine_bridges(&mut self) {
        if let Some(mut bridge) = self.engine_bridge.take() {
            let es = bridge.engine_scheduler.clone();
            let sub_ids: Vec<RegionSubscriptionId> = bridge
                .active
                .drain()
                .map(|(_, (sub_id, task))| {
                    task.abort();
                    sub_id
                })
                .collect();
            if !sub_ids.is_empty() {
                tokio::spawn(async move {
                    for sub_id in sub_ids {
                        if let Err(err) = es.unsubscribe(sub_id).await {
                            tracing::debug!(error = %err, "engine bridge unsubscribe failed");
                        }
                    }
                });
            }
        }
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
        let mut group_tree_dirty = false;
        for kind in regions {
            if kind == RegionKind::GroupTree {
                group_tree_dirty = true;
            }
            self.mark_region_dirty(map_region_kind(kind));
        }
        if group_tree_dirty {
            self.mark_region_dirty(LibraryRegion::ArchivedItems);
            let subscribed_details: Vec<LibraryRegion> = self
                .region_subscribers
                .iter()
                .filter(|(region, subs)| {
                    !subs.is_empty() && matches!(region, LibraryRegion::BookDetail { .. })
                })
                .map(|(region, _)| region.clone())
                .collect();
            for region in subscribed_details {
                self.dirty_regions.insert(region);
            }
        }
        if !self.dirty_regions.is_empty() && self.flush_deadline.is_none() {
            self.flush_deadline = Some(Instant::now() + self.effective_coalesce_window());
        }
    }

    fn handle_book_eviction(&mut self, notice: BookEvictionNotice) {
        self.broadcast_book_eviction(&notice);
        if let Some(engine) = self.attached_engine.as_ref()
            && let Err(err) = engine.eviction.try_notify(notice.clone())
        {
            let handler = engine.eviction.clone();
            tracing::warn!(error = %err, "engine book eviction channel full; scheduling bounded async delivery");
            tokio::spawn(async move {
                if tokio::time::timeout(Duration::from_secs(5), handler.notify(notice))
                    .await
                    .is_err()
                {
                    tracing::warn!("timed out delivering engine book eviction notice");
                }
            });
        }
    }

    fn broadcast_book_eviction(&mut self, notice: &BookEvictionNotice) {
        self.book_eviction_subscribers
            .retain(|tx| match tx.try_send(notice.clone()) {
                Ok(()) => true,
                Err(mpsc::error::TrySendError::Full(queued)) => {
                    let tx_clone = tx.clone();
                    tokio::spawn(async move {
                        if tokio::time::timeout(Duration::from_secs(5), tx_clone.send(queued))
                            .await
                            .is_err()
                        {
                            tracing::warn!(
                                "bounded book eviction subscriber timed out before receiving notice"
                            );
                        }
                    });
                    true
                }
                Err(mpsc::error::TrySendError::Closed(_)) => false,
            });
    }

    fn broadcast_notification(&mut self, event: WireClientNotificationEvent) {
        self.notification_subscribers
            .retain(|tx| match tx.try_send(event.clone()) {
                Ok(()) => true,
                Err(mpsc::error::TrySendError::Full(queued)) => {
                    let tx_clone = tx.clone();
                    tokio::spawn(async move {
                        if tokio::time::timeout(Duration::from_secs(5), tx_clone.send(queued))
                            .await
                            .is_err()
                        {
                            tracing::warn!(
                                "bounded notification subscriber timed out before receiving event"
                            );
                        }
                    });
                    true
                }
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
        session.lagged_regions.remove(&region);
        self.region_subscribers
            .entry(region.clone())
            .or_default()
            .insert(window_label.to_owned());

        self.ensure_required_engine_bridges().await;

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
                self.send_to_session(window_label, &region, snapshot_frame);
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
            self.send_to_session(window_label, &region, snapshot_frame);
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
        let res = async {
            let mut handle = engine.read_pool.checkout();
            let mut tx = handle.begin_read_tx().await.map_err(|err| err.to_string())?;
            let cards = tx
                .select_bookshelf_cards(true)
                .await
                .map_err(|err| err.to_string())?;
            let groups = tx
                .select_group_tree()
                .await
                .map_err(|err| err.to_string())?;
            tx.finish().await.map_err(|err| err.to_string())?;
            Ok::<_, String>(project_archived_items(cards, groups))
        }
        .await;
        Some(res)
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
                .map(|detail| {
                    detail
                        .filter(|d| !d.card.effective_archived)
                        .as_ref()
                        .map(BookDetailDto::from)
                })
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

        if let Some((maybe_update, _)) = self.refresh_cached_region(region, false).await {
            if let Some(update_frame) = maybe_update {
                self.broadcast_to_region(region, update_frame, None);
            } else {
                self.resync_lagged_sessions(region);
            }
        }
    }

    /// Early-flushes a region waiting in the dirty coalescing window when a `Subscribe` arrives,
    /// preventing any `baseRev` discontinuity between existing and new subscribers.
    async fn flush_region_for_subscribe(&mut self, requester: &str, region: &LibraryRegion) {
        if let Some((maybe_update, maybe_snapshot)) = self.refresh_cached_region(region, true).await
        {
            if let Some(update_frame) = maybe_update {
                self.broadcast_to_region(region, update_frame, Some(requester));
            } else {
                self.resync_lagged_sessions(region);
            }
            if let Some(snapshot) = maybe_snapshot {
                self.send_to_session(requester, region, snapshot);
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

    fn schedule_retry_flush(&mut self, region: &LibraryRegion) {
        self.dirty_regions.insert(region.clone());
        if self.flush_deadline.is_none() {
            let retry_window = self.effective_coalesce_window().max(DEFAULT_COALESCE_WINDOW);
            self.flush_deadline = Some(Instant::now() + retry_window);
        }
    }

    fn send_to_session(
        &mut self,
        window_label: &str,
        region: &LibraryRegion,
        frame: SharedWireFrame,
    ) {
        let status = match self.sessions.get(window_label) {
            Some(session) => session.sink.send(frame),
            None => return,
        };
        match status {
            SinkSendStatus::Delivered => {
                if let Some(session) = self.sessions.get_mut(window_label) {
                    session.lagged_regions.remove(region);
                }
            }
            SinkSendStatus::Full => {
                if let Some(session) = self.sessions.get_mut(window_label) {
                    session.lagged_regions.insert(region.clone());
                }
                self.schedule_retry_flush(region);
            }
            SinkSendStatus::Closed => {
                self.remove_session(window_label);
            }
        }
    }

    fn resync_lagged_sessions(&mut self, region: &LibraryRegion) {
        let Some(snapshot_frame) = self.caches.snapshot_frame(region) else {
            return;
        };
        let lagged_labels: Vec<String> = self
            .region_subscribers
            .get(region)
            .into_iter()
            .flat_map(|subs| subs.iter())
            .filter(|label| {
                self.sessions
                    .get(*label)
                    .is_some_and(|s| s.lagged_regions.contains(region))
            })
            .cloned()
            .collect();
        if lagged_labels.is_empty() {
            return;
        }
        let mut dead_windows = Vec::new();
        let mut any_full = false;
        for label in lagged_labels {
            let Some(session) = self.sessions.get_mut(&label) else {
                continue;
            };
            match session.sink.send(snapshot_frame.clone()) {
                SinkSendStatus::Delivered => {
                    session.lagged_regions.remove(region);
                }
                SinkSendStatus::Full => {
                    any_full = true;
                }
                SinkSendStatus::Closed => {
                    dead_windows.push(label);
                }
            }
        }
        for dead in dead_windows {
            self.remove_session(&dead);
        }
        if any_full {
            self.schedule_retry_flush(region);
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
        let target_labels: Vec<String> = subscribers
            .iter()
            .filter(|label| !exclude.is_some_and(|ex| ex == label.as_str()))
            .cloned()
            .collect();
        let snapshot_fallback = self.caches.snapshot_frame(region);
        let mut dead_windows = Vec::new();
        let mut any_full = false;
        for window_label in target_labels {
            let Some(session) = self.sessions.get_mut(&window_label) else {
                continue;
            };
            let is_lagged = session.lagged_regions.contains(region);
            let outbound = if is_lagged {
                snapshot_fallback.clone().unwrap_or_else(|| frame.clone())
            } else {
                frame.clone()
            };
            match session.sink.send(outbound) {
                SinkSendStatus::Delivered => {
                    if is_lagged {
                        session.lagged_regions.remove(region);
                    }
                }
                SinkSendStatus::Full => {
                    session.lagged_regions.insert(region.clone());
                    any_full = true;
                }
                SinkSendStatus::Closed => {
                    dead_windows.push(window_label);
                }
            }
        }
        for dead in dead_windows {
            self.remove_session(&dead);
        }
        if any_full {
            self.schedule_retry_flush(region);
        }
    }

    fn unsubscribe_session(&mut self, window_label: &str, region: &LibraryRegion) {
        if let Some(session) = self.sessions.get_mut(window_label) {
            session.subscriptions.remove(region);
            session.lagged_regions.remove(region);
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
            self.prune_unused_engine_bridges();
            if self.dirty_regions.is_empty() {
                self.flush_deadline = None;
            }
        }
    }

    fn remove_session(&mut self, window_label: &str) {
        let Some(session) = self.sessions.remove(window_label) else {
            return;
        };
        let mut any_became_empty = false;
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
                any_became_empty = true;
            }
        }
        if any_became_empty {
            self.prune_unused_engine_bridges();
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

fn map_library_region_to_kind(region: &LibraryRegion) -> RegionKind {
    match region {
        LibraryRegion::Bookshelf => RegionKind::Bookshelf,
        LibraryRegion::ArchivedItems => RegionKind::ArchivedBooks,
        LibraryRegion::BookshelfTagIndex => RegionKind::BookTagIndex,
        LibraryRegion::BookBookmarks { book_id } => RegionKind::Bookmarks(*book_id),
        LibraryRegion::BookHighlights { book_id } => RegionKind::BookSpans(*book_id),
        LibraryRegion::GroupTree => RegionKind::GroupTree,
        LibraryRegion::TagTree => RegionKind::TagTree,
        LibraryRegion::BookDetail { book_id } => RegionKind::BookDetail(*book_id),
    }
}

fn required_engine_region_kinds(region: &LibraryRegion) -> Vec<RegionKind> {
    match region {
        LibraryRegion::ArchivedItems => vec![RegionKind::ArchivedBooks, RegionKind::GroupTree],
        LibraryRegion::BookDetail { book_id } => {
            vec![RegionKind::BookDetail(*book_id), RegionKind::GroupTree]
        }
        other => vec![map_library_region_to_kind(other)],
    }
}

fn project_bookshelf_cards(cards: Vec<BookshelfCardView>) -> Vec<BookSummaryDto> {
    cards
        .into_iter()
        .filter(|card| !card.effective_archived)
        .map(BookSummaryDto::from)
        .collect()
}

fn project_archived_items(
    cards: Vec<BookshelfCardView>,
    groups: Vec<GroupTreeNodeView>,
) -> Vec<ArchivedItemDto> {
    const MAX_PREVIEW_BOOK_IDS: usize = 4;

    let group_map: HashMap<GroupId, &GroupTreeNodeView> =
        groups.iter().map(|group| (group.id, group)).collect();

    let top_archived_ancestor = |start_gid: GroupId| -> Option<GroupId> {
        let mut cur = Some(start_gid);
        let mut visited = HashSet::new();
        let mut highest_archived = None;
        while let Some(gid) = cur {
            if !visited.insert(gid) {
                break;
            }
            let Some(group) = group_map.get(&gid) else {
                break;
            };
            if group.archive_state.is_archived() {
                highest_archived = Some(gid);
            }
            cur = group.parent_id;
        }
        highest_archived
    };

    let mut top_archived_groups: Vec<&GroupTreeNodeView> = groups
        .iter()
        .filter(|group| {
            group.archive_state.is_archived()
                && group
                    .parent_id
                    .is_none_or(|pid| top_archived_ancestor(pid).is_none())
        })
        .collect();
    top_archived_groups.sort_by_key(|group| group.id);

    let mut child_group_counts: HashMap<GroupId, u64> = HashMap::new();
    for group in &groups {
        if let Some(pid) = group.parent_id
            && let Some(root_archived) = top_archived_ancestor(pid)
        {
            let entry = child_group_counts.entry(root_archived).or_insert(0);
            *entry = entry.saturating_add(1);
        }
    }

    let mut group_book_counts: HashMap<GroupId, u64> = HashMap::new();
    let mut group_preview_ids: HashMap<GroupId, Vec<String>> = HashMap::new();
    let mut standalone_books = Vec::new();

    for card in &cards {
        if !card.effective_archived {
            continue;
        }
        if let Some(gid) = card.group_id
            && let Some(root_archived) = top_archived_ancestor(gid)
        {
            let count = group_book_counts.entry(root_archived).or_insert(0);
            *count = count.saturating_add(1);
            let previews = group_preview_ids.entry(root_archived).or_default();
            if previews.len() < MAX_PREVIEW_BOOK_IDS {
                previews.push(card.id.as_uuid().to_string());
            }
        } else {
            standalone_books.push(ArchivedItemDto::Book(ArchivedBookDto::from(card)));
        }
    }

    let mut items = Vec::with_capacity(top_archived_groups.len() + standalone_books.len());
    for group in top_archived_groups {
        let archived_ts = group
            .archive_state
            .archived_at()
            .unwrap_or(group.updated_at);
        items.push(ArchivedItemDto::Group(ArchivedGroupDto {
            id: group.id.as_uuid().to_string(),
            name: group.name.clone(),
            parent_id: group.parent_id.map(|id| id.as_uuid().to_string()),
            created_at: group.created_at.as_millis().to_string(),
            updated_at: group.updated_at.as_millis().to_string(),
            archived_at: archived_ts.as_millis().to_string(),
            child_group_count: child_group_counts.get(&group.id).copied().unwrap_or(0),
            book_count: group_book_counts.get(&group.id).copied().unwrap_or(0),
            preview_book_ids: group_preview_ids.remove(&group.id).unwrap_or_default(),
        }));
    }
    items.extend(standalone_books);
    items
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

    #[tokio::test]
    async fn engine_bridge_propagates_group_mutations_to_archived_items_and_book_detail()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::io::Cursor;

        use shiro_client_engine::{
            LibrarySchedulerActor as EngineSchedulerActor, LocalCasStore, SqliteDriverConfig,
            WorkspaceHandle,
            dag::{LocalWriteClockInput, submit_local_command},
            default_client_runtime_config,
        };
        use shiro_domain::{
            BookTitle, BookType, CommandId, DeviceId, FileSize, GroupName, PageCount, Timestamp,
        };
        use shiro_protocol::{LibraryCommand, NonZeroDuration};

        let tmp = tempfile::tempdir()?;
        let driver_cfg = SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_secs(5))
                .map_err(|err| format!("invalid busy_timeout: {err:?}"))?,
            read_pool_max_connections: NonZeroUsize::new(2)
                .ok_or_else(|| "pool size must be non-zero".to_owned())?,
        };
        let mut workspace = WorkspaceHandle::open_local(tmp.path(), &driver_cfg).await?;
        let cas_store = LocalCasStore::open_or_create(
            tmp.path().join("cas"),
            tmp.path().join("staging"),
            tmp.path().join("covers"),
        )?;
        let runtime_cfg = default_client_runtime_config()?;

        let scheduler = LibrarySchedulerHandle::new(None);
        let mailbox_cap = NonZeroUsize::new(64)
            .ok_or_else(|| "mailbox cap must be non-zero".to_owned())?;
        let notify_cap = NonZeroUsize::new(16)
            .ok_or_else(|| "notify cap must be non-zero".to_owned())?;
        let (engine_actor, engine_scheduler, _notifications_rx) =
            EngineSchedulerActor::spawn_channel(
                workspace.read_pool().clone(),
                runtime_cfg.clone(),
                scheduler.eviction_handler(),
                mailbox_cap,
                notify_cap,
            );
        let engine_task = tokio::spawn(engine_actor.run());

        let (dirty_regions_tx, dirty_regions_rx) = mpsc::channel(64);
        scheduler
            .attach_engine_pool(AttachedEnginePool {
                read_pool: workspace.read_pool().clone(),
                cfg: runtime_cfg.clone(),
                dirty_regions_rx,
                eviction: scheduler.eviction_handler(),
            })
            .await;
        scheduler
            .bind_engine_scheduler(engine_scheduler.clone(), dirty_regions_tx)
            .await;

        let device_id = DeviceId::from_uuid(uuid::Uuid::now_v7());
        let mut now_ms = 1_700_000_000_000i64;
        let mut next_clock = || {
            now_ms += 1_000;
            LocalWriteClockInput {
                local_device_id: device_id,
                local_now_ms: Timestamp::from_millis(now_ms),
            }
        };

        // Scenario A: Only ArchivedItems is subscribed (after subscribing & unsubscribing
        // GroupTree to verify shared RegionKind::GroupTree is NOT pruned while ArchivedItems
        // still requires it). Creating and archiving an empty group notified purely via
        // engine_scheduler.invalidate_footprint must deliver a KeyedDiff containing group:<gid>.
        let mut archived_rx = scheduler.connect_memory_channel("archived-only").await;
        scheduler
            .subscribe("archived-only", LibraryRegion::ArchivedItems)
            .await;
        let initial_archived = tokio::time::timeout(Duration::from_secs(3), archived_rx.recv())
            .await?
            .ok_or_else(|| "missing initial ArchivedItems snapshot".to_owned())?;
        match initial_archived.0.as_ref() {
            WireLibraryRegionFrame::Snapshot {
                region: WireLibraryRegion::ArchivedItems,
                data: WireSnapshotData::ArchivedItems(items),
                ..
            } => assert!(items.is_empty()),
            other => return Err(format!("unexpected initial ArchivedItems frame: {other:?}").into()),
        }

        scheduler
            .subscribe("archived-only", LibraryRegion::GroupTree)
            .await;
        let initial_group_tree = tokio::time::timeout(Duration::from_secs(3), archived_rx.recv())
            .await?
            .ok_or_else(|| "missing initial GroupTree snapshot".to_owned())?;
        assert!(matches!(
            initial_group_tree.0.as_ref(),
            WireLibraryRegionFrame::Snapshot {
                region: WireLibraryRegion::GroupTree,
                ..
            }
        ));
        scheduler
            .unsubscribe("archived-only", LibraryRegion::GroupTree)
            .await;

        let g_empty = GroupId::from_uuid(uuid::Uuid::now_v7());
        let create_outcome = {
            let mut tx = workspace.write_db_mut().begin_local_write_tx().await?;
            let out = submit_local_command(
                &mut tx,
                cas_store.registry(),
                &runtime_cfg,
                next_clock(),
                CommandId::from_uuid(uuid::Uuid::now_v7()),
                LibraryCommand::CreateGroup {
                    group_id: g_empty,
                    name: GroupName::parse("Empty Remote Group".to_owned())?,
                    parent_id: None,
                },
            )
            .await?;
            tx.commit().await?;
            out
        };
        engine_scheduler
            .invalidate_footprint(create_outcome.affected_footprint)
            .await?;

        let archive_empty_outcome = {
            let mut tx = workspace.write_db_mut().begin_local_write_tx().await?;
            let out = submit_local_command(
                &mut tx,
                cas_store.registry(),
                &runtime_cfg,
                next_clock(),
                CommandId::from_uuid(uuid::Uuid::now_v7()),
                LibraryCommand::ArchiveGroup {
                    group_id: g_empty,
                    archived: true,
                },
            )
            .await?;
            tx.commit().await?;
            out
        };
        engine_scheduler
            .invalidate_footprint(archive_empty_outcome.affected_footprint)
            .await?;

        let expected_group_key = format!("group:{}", g_empty.as_uuid());
        let archived_diff = tokio::time::timeout(Duration::from_secs(3), archived_rx.recv())
            .await?
            .ok_or_else(|| "missing ArchivedItems KeyedDiff after empty-group archive".to_owned())?;
        match archived_diff.0.as_ref() {
            WireLibraryRegionFrame::KeyedDiff {
                region: WireLibraryRegion::ArchivedItems,
                upserts: WireDiffUpserts::ArchivedItems(items),
                ..
            } => {
                assert!(
                    items.iter().any(|item| item.item_key() == expected_group_key),
                    "expected upsert key {expected_group_key}, got {items:?}"
                );
            }
            other => {
                return Err(
                    format!("expected KeyedDiff for ArchivedItems, got: {other:?}").into(),
                );
            }
        }

        scheduler.remove_window_and_wait("archived-only").await;
        drop(archived_rx);

        // Scenario B: Only BookDetail { book_id } is subscribed for a book inside group G.
        // Archiving group G and notifying engine_scheduler.invalidate_footprint must update
        // BookDetail to None (effective_archived == true).
        let g_parent = GroupId::from_uuid(uuid::Uuid::now_v7());
        let book_id = BookId::from_uuid(uuid::Uuid::now_v7());
        let payload = b"synthetic epub payload for engine bridge test";
        let payload_size = FileSize::try_new(payload.len() as u64)?;
        let token = cas_store.import_payload_fsync(
            BookType::Epub,
            payload_size,
            &mut Cursor::new(payload),
        )?;
        {
            let mut tx = workspace.write_db_mut().begin_local_write_tx().await?;
            submit_local_command(
                &mut tx,
                cas_store.registry(),
                &runtime_cfg,
                next_clock(),
                CommandId::from_uuid(uuid::Uuid::now_v7()),
                LibraryCommand::CreateGroup {
                    group_id: g_parent,
                    name: GroupName::parse("Parent Group".to_owned())?,
                    parent_id: None,
                },
            )
            .await?;
            submit_local_command(
                &mut tx,
                cas_store.registry(),
                &runtime_cfg,
                next_clock(),
                CommandId::from_uuid(uuid::Uuid::now_v7()),
                LibraryCommand::AddBook {
                    book_id,
                    file_hash: token.content_hash(),
                    book_type: BookType::Epub,
                    file_size: payload_size,
                    page_count: PageCount::new(0),
                    title: BookTitle::parse("Bridge Test Book".to_owned())?,
                    group_id: Some(g_parent),
                },
            )
            .await?;
            tx.commit().await?;
        }

        let mut detail_rx = scheduler.connect_memory_channel("detail-only").await;
        scheduler
            .subscribe("detail-only", LibraryRegion::BookDetail { book_id })
            .await;
        let initial_detail = tokio::time::timeout(Duration::from_secs(3), detail_rx.recv())
            .await?
            .ok_or_else(|| "missing initial BookDetail snapshot".to_owned())?;
        match initial_detail.0.as_ref() {
            WireLibraryRegionFrame::Snapshot {
                region: WireLibraryRegion::BookDetail { book_id: wire_id },
                data: WireSnapshotData::BookDetail(Some(detail)),
                ..
            } => {
                assert_eq!(wire_id, &book_id.as_uuid().to_string());
                assert_eq!(detail.title, "Bridge Test Book");
            }
            other => return Err(format!("unexpected initial BookDetail frame: {other:?}").into()),
        }

        let archive_parent_outcome = {
            let mut tx = workspace.write_db_mut().begin_local_write_tx().await?;
            let out = submit_local_command(
                &mut tx,
                cas_store.registry(),
                &runtime_cfg,
                next_clock(),
                CommandId::from_uuid(uuid::Uuid::now_v7()),
                LibraryCommand::ArchiveGroup {
                    group_id: g_parent,
                    archived: true,
                },
            )
            .await?;
            tx.commit().await?;
            out
        };
        engine_scheduler
            .invalidate_footprint(archive_parent_outcome.affected_footprint)
            .await?;

        let updated_detail = tokio::time::timeout(Duration::from_secs(3), detail_rx.recv())
            .await?
            .ok_or_else(|| "missing BookDetail update after ancestor group archive".to_owned())?;
        match updated_detail.0.as_ref() {
            WireLibraryRegionFrame::Snapshot {
                region: WireLibraryRegion::BookDetail { book_id: wire_id },
                data: WireSnapshotData::BookDetail(None),
                ..
            } => {
                assert_eq!(wire_id, &book_id.as_uuid().to_string());
            }
            other => {
                return Err(format!(
                    "expected BookDetail Snapshot(None) after ancestor archive, got: {other:?}"
                )
                .into());
            }
        }

        scheduler.remove_window_and_wait("detail-only").await;
        scheduler.detach_engine_pool().await;
        scheduler.shutdown().await;
        engine_scheduler.shutdown().await?;
        engine_task.await?;
        workspace.close_and_checkpoint().await?;
        Ok(())
    }
}
