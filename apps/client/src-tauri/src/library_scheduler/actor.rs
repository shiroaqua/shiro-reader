use std::{
    collections::{HashMap, HashSet},
    ops::ControlFlow,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use pdfium_render::prelude::Pdfium;
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

use crate::{
    dto::{
        TagTreeNodeDto,
        compat::{BookId, LibraryInvalidation, Phase1BridgeError},
    },
    library_scheduler::{
        cache::{KeyedCollectionCache, KeyedItem, RegionCacheStore, SnapshotRegionCache},
        protocol::{
            LibraryRegion, SchedulerDiagnostics, SharedWireFrame, WireDiffUpserts,
            WireLibraryRegion, WireLibraryRegionFrame, WireSnapshotData,
        },
    },
};

/// Default micro-batch coalescing window for dirty region invalidations (`15ms`).
pub const DEFAULT_COALESCE_WINDOW: Duration = Duration::from_millis(15);

const INVALIDATION_CHANNEL_CAPACITY: usize = 256;

/// Cloneable bounded sender forwarding post-commit notifications
/// to the client-side [`LibrarySchedulerActor`].
#[derive(Debug, Clone)]
pub struct LibraryInvalidationSender {
    tx: mpsc::Sender<LibraryInvalidation>,
}

impl LibraryInvalidationSender {
    pub fn channel() -> (Self, mpsc::Receiver<LibraryInvalidation>) {
        let (tx, rx) = mpsc::channel(INVALIDATION_CHANNEL_CAPACITY);
        (Self { tx }, rx)
    }

    #[inline]
    pub fn send_invalidation(&self, invalidation: LibraryInvalidation) {
        let _ = self.tx.try_send(invalidation);
    }
}

/// Read-side query services and invalidation stream attached to [`LibrarySchedulerActor`].
pub struct AttachedLibrary {
    book_queries: stub_engine::StubBookQueryService,
    group_queries: stub_engine::StubGroupQueryService,
    tag_queries: stub_engine::StubTagQueryService,
    invalidation_rx: Option<mpsc::Receiver<LibraryInvalidation>>,
}

impl AttachedLibrary {
    pub fn new(
        book_queries: stub_engine::StubBookQueryService,
        group_queries: stub_engine::StubGroupQueryService,
        tag_queries: stub_engine::StubTagQueryService,
        invalidation_rx: mpsc::Receiver<LibraryInvalidation>,
    ) -> Self {
        Self {
            book_queries,
            group_queries,
            tag_queries,
            invalidation_rx: Some(invalidation_rx),
        }
    }
}

pub type ClientLocalLibrary = stub_engine::StubLocalLibrary;

/// Opens a local library wired with a fresh [`LibraryInvalidationSender`] and returns the
/// matching [`AttachedLibrary`] bundle for [`LibrarySchedulerHandle`].
pub async fn open_client_local_library(
    root_dir: impl Into<PathBuf>,
    pdfium: Option<Arc<Mutex<Pdfium>>>,
) -> Result<(ClientLocalLibrary, AttachedLibrary), Phase1BridgeError> {
    let (_invalidation_tx, invalidation_rx) = LibraryInvalidationSender::channel();
    let library =
        stub_engine::StubLocalLibrary::open_with_invalidation_sender(root_dir, pdfium).await?;
    let attached = AttachedLibrary::new(
        library.book_query_service(),
        library.group_query_service(),
        library.tag_query_service(),
        invalidation_rx,
    );
    Ok((library, attached))
}

enum FrameSink {
    Tauri(tauri::ipc::Channel<SharedWireFrame>),
    Memory(mpsc::UnboundedSender<SharedWireFrame>),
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
            Self::Memory(tx) => tx.send(frame).is_ok(),
        }
    }
}

struct WindowSession {
    sink: FrameSink,
    subscriptions: HashSet<LibraryRegion>,
}

type BookEvictionHandler = Box<dyn Fn(&[String]) + Send + Sync>;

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
    AddBookEvictionHandler {
        handler: BookEvictionHandler,
        ack: oneshot::Sender<()>,
    },
    SyncPendingInvalidations {
        ack: oneshot::Sender<()>,
    },
    AttachLibrary {
        library: AttachedLibrary,
        ack: oneshot::Sender<()>,
    },
    DetachLibrary {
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
    cmd_tx: mpsc::UnboundedSender<SchedulerCommand>,
}

impl LibrarySchedulerHandle {
    pub fn new(initial_library: Option<AttachedLibrary>) -> Self {
        Self::with_coalesce_window(initial_library, DEFAULT_COALESCE_WINDOW)
    }

    pub fn with_coalesce_window(
        initial_library: Option<AttachedLibrary>,
        coalesce_window: Duration,
    ) -> Self {
        Self::spawn_generic(initial_library, coalesce_window)
    }
}

impl LibrarySchedulerHandle {
    pub fn spawn_generic(
        initial_library: Option<AttachedLibrary>,
        coalesce_window: Duration,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let actor = LibrarySchedulerActor::new(cmd_rx, initial_library, coalesce_window);
        tokio::spawn(actor.run());
        Self { cmd_tx }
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

    /// Connects an in-memory frame receiver for headless integration and unit tests.
    pub async fn connect_memory_channel(
        &self,
        window_label: impl Into<String>,
    ) -> mpsc::UnboundedReceiver<SharedWireFrame> {
        let (tx, rx) = mpsc::unbounded_channel();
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
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Non-blocking window cleanup invoked from `WindowEvent::Destroyed`.
    pub fn remove_window(&self, window_label: impl Into<String>) {
        let _ = self.cmd_tx.send(SchedulerCommand::RemoveWindow {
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
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Attaches a ready library's query services and replays initial snapshots for all active
    /// window subscriptions.
    pub async fn attach_library(&self, library: AttachedLibrary) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::AttachLibrary {
                library,
                ack: ack_tx,
            })
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Releases the attached library's query services, invalidation stream, and region caches
    /// while keeping window channels and pending subscriptions intact for reattachment.
    pub async fn detach_library(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::DetachLibrary { ack: ack_tx })
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Registers a synchronous eviction callback invoked whenever books are archived or purged.
    pub async fn add_book_eviction_handler(
        &self,
        handler: impl Fn(&[String]) + Send + Sync + 'static,
    ) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::AddBookEvictionHandler {
                handler: Box::new(handler),
                ack: ack_tx,
            })
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Drains already-enqueued library invalidations (running immediate book eviction handlers)
    /// without bypassing the region coalescing window.
    pub async fn sync_pending_invalidations(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(SchedulerCommand::SyncPendingInvalidations { ack: ack_tx })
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
    cmd_rx: mpsc::UnboundedReceiver<SchedulerCommand>,
    attached: Option<AttachedLibrary>,
    sessions: HashMap<String, WindowSession>,
    region_subscribers: HashMap<LibraryRegion, HashSet<String>>,
    caches: RegionCacheStore,
    dirty_regions: HashSet<LibraryRegion>,
    flush_deadline: Option<Instant>,
    coalesce_window: Duration,
    projection_queries: u64,
    book_eviction_handlers: Vec<BookEvictionHandler>,
}

impl LibrarySchedulerActor {
    fn new(
        cmd_rx: mpsc::UnboundedReceiver<SchedulerCommand>,
        initial_library: Option<AttachedLibrary>,
        coalesce_window: Duration,
    ) -> Self {
        Self {
            cmd_rx,
            attached: initial_library,
            sessions: HashMap::new(),
            region_subscribers: HashMap::new(),
            caches: RegionCacheStore::default(),
            dirty_regions: HashSet::new(),
            flush_deadline: None,
            coalesce_window,
            projection_queries: 0,
            book_eviction_handlers: Vec::new(),
        }
    }

    async fn run(mut self) {
        loop {
            let maybe_deadline = if self.attached.is_some() {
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
                invalidation = recv_invalidation(&mut self.attached) => {
                    self.prune_closed_sessions();
                    self.handle_invalidation(invalidation);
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
            SchedulerCommand::AddBookEvictionHandler { handler, ack } => {
                self.book_eviction_handlers.push(handler);
                let _ = ack.send(());
            }
            SchedulerCommand::SyncPendingInvalidations { ack } => {
                self.drain_pending_invalidations();
                let _ = ack.send(());
            }
            SchedulerCommand::AttachLibrary { library, ack } => {
                self.handle_attach_library(library).await;
                let _ = ack.send(());
            }
            SchedulerCommand::DetachLibrary { ack } => {
                self.attached = None;
                self.caches.clear();
                self.dirty_regions.clear();
                self.flush_deadline = None;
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
                self.attached = None;
                self.caches.clear();
                self.dirty_regions.clear();
                self.flush_deadline = None;
                self.sessions.clear();
                self.region_subscribers.clear();
                self.book_eviction_handlers.clear();
                let _ = ack.send(());
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }

    fn drain_pending_invalidations(&mut self) {
        let mut drained = Vec::new();
        if let Some(lib) = self.attached.as_mut()
            && let Some(rx) = lib.invalidation_rx.as_mut()
        {
            loop {
                match rx.try_recv() {
                    Ok(inv) => drained.push(inv),
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        lib.invalidation_rx = None;
                        break;
                    }
                }
            }
        }
        if !drained.is_empty() {
            self.prune_closed_sessions();
            for inv in drained {
                self.handle_invalidation(inv);
            }
        }
    }

    async fn handle_attach_library(&mut self, library: AttachedLibrary) {
        self.prune_closed_sessions();
        self.attached = None;
        self.caches.clear();
        self.dirty_regions.clear();
        self.flush_deadline = None;
        self.attached = Some(library);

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

        if self.attached.is_none() {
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

    fn handle_invalidation(&mut self, invalidation: LibraryInvalidation) {
        match invalidation {
            LibraryInvalidation::BookAdded { book_id, has_tags } => {
                self.mark_region_dirty(LibraryRegion::Bookshelf);
                if has_tags {
                    self.mark_region_dirty(LibraryRegion::BookshelfTagIndex);
                }
                self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
            }
            LibraryInvalidation::BookRenamed { book_id } => {
                self.mark_region_dirty(LibraryRegion::Bookshelf);
                self.mark_region_dirty(LibraryRegion::ArchivedItems);
                self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
            }
            LibraryInvalidation::BookMetadataEdited { book_id } => {
                self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
            }
            LibraryInvalidation::BooksArchived { book_ids } => {
                self.notify_books_evicted(&book_ids);
                self.mark_region_dirty(LibraryRegion::Bookshelf);
                self.mark_region_dirty(LibraryRegion::ArchivedItems);
                self.mark_region_dirty(LibraryRegion::BookshelfTagIndex);
                for book_id in book_ids {
                    self.mark_region_dirty(LibraryRegion::BookDetail {
                        book_id: book_id.clone(),
                    });
                    self.mark_region_dirty(LibraryRegion::BookBookmarks {
                        book_id: book_id.clone(),
                    });
                    self.mark_region_dirty(LibraryRegion::BookHighlights { book_id });
                }
            }
            LibraryInvalidation::BookRestored { book_id } => {
                self.mark_region_dirty(LibraryRegion::Bookshelf);
                self.mark_region_dirty(LibraryRegion::ArchivedItems);
                self.mark_region_dirty(LibraryRegion::BookshelfTagIndex);
                self.mark_region_dirty(LibraryRegion::BookDetail {
                    book_id: book_id.clone(),
                });
                self.mark_region_dirty(LibraryRegion::BookBookmarks {
                    book_id: book_id.clone(),
                });
                self.mark_region_dirty(LibraryRegion::BookHighlights { book_id });
            }
            LibraryInvalidation::ArchivedBooksPurged { book_ids } => {
                self.notify_books_evicted(&book_ids);
                self.mark_region_dirty(LibraryRegion::ArchivedItems);
            }
            LibraryInvalidation::BooksGroupChanged { book_ids } => {
                if !book_ids.is_empty() {
                    self.mark_region_dirty(LibraryRegion::Bookshelf);
                    for book_id in book_ids {
                        self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
                    }
                }
            }
            LibraryInvalidation::BookBookmarksChanged { book_id } => {
                self.mark_region_dirty(LibraryRegion::BookBookmarks { book_id });
            }
            LibraryInvalidation::BookHighlightsChanged { book_id } => {
                self.mark_region_dirty(LibraryRegion::BookHighlights { book_id });
            }
            LibraryInvalidation::GroupTreeChanged => {
                self.mark_region_dirty(LibraryRegion::GroupTree);
            }
            LibraryInvalidation::GroupDissolved {
                moved_book_ids,
                archived_items_affected,
            } => {
                self.mark_region_dirty(LibraryRegion::GroupTree);
                if !moved_book_ids.is_empty() {
                    self.mark_region_dirty(LibraryRegion::Bookshelf);
                    for book_id in moved_book_ids {
                        self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
                    }
                }
                if archived_items_affected {
                    self.mark_region_dirty(LibraryRegion::ArchivedItems);
                }
            }
            LibraryInvalidation::GroupArchived { book_ids } => {
                self.notify_books_evicted(&book_ids);
                self.mark_region_dirty(LibraryRegion::GroupTree);
                self.mark_region_dirty(LibraryRegion::ArchivedItems);
                if !book_ids.is_empty() {
                    self.mark_region_dirty(LibraryRegion::Bookshelf);
                    self.mark_region_dirty(LibraryRegion::BookshelfTagIndex);
                    for book_id in book_ids {
                        self.mark_region_dirty(LibraryRegion::BookDetail {
                            book_id: book_id.clone(),
                        });
                        self.mark_region_dirty(LibraryRegion::BookBookmarks {
                            book_id: book_id.clone(),
                        });
                        self.mark_region_dirty(LibraryRegion::BookHighlights { book_id });
                    }
                }
            }
            LibraryInvalidation::GroupRestored { book_ids } => {
                self.mark_region_dirty(LibraryRegion::GroupTree);
                self.mark_region_dirty(LibraryRegion::ArchivedItems);
                if !book_ids.is_empty() {
                    self.mark_region_dirty(LibraryRegion::Bookshelf);
                    self.mark_region_dirty(LibraryRegion::BookshelfTagIndex);
                    for book_id in book_ids {
                        self.mark_region_dirty(LibraryRegion::BookDetail {
                            book_id: book_id.clone(),
                        });
                        self.mark_region_dirty(LibraryRegion::BookBookmarks {
                            book_id: book_id.clone(),
                        });
                        self.mark_region_dirty(LibraryRegion::BookHighlights { book_id });
                    }
                }
            }
            LibraryInvalidation::ArchivedGroupsPurged { book_ids, .. } => {
                self.notify_books_evicted(&book_ids);
                self.mark_region_dirty(LibraryRegion::ArchivedItems);
            }
            LibraryInvalidation::TagTreeChanged => {
                self.mark_region_dirty(LibraryRegion::TagTree);
            }
            LibraryInvalidation::TagUndefined => {
                self.mark_region_dirty(LibraryRegion::TagTree);
                self.mark_region_dirty(LibraryRegion::BookshelfTagIndex);
                self.mark_all_subscribed_book_details_dirty();
            }
            LibraryInvalidation::BookTagBindingsChanged { book_id } => {
                self.mark_region_dirty(LibraryRegion::BookshelfTagIndex);
                self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
            }
        }

        if !self.dirty_regions.is_empty() && self.flush_deadline.is_none() {
            self.flush_deadline = Some(Instant::now() + self.coalesce_window);
        }
    }

    fn notify_books_evicted(&self, book_ids: &[BookId]) {
        if book_ids.is_empty() || self.book_eviction_handlers.is_empty() {
            return;
        }
        let ids: Vec<String> = book_ids.iter().map(ToString::to_string).collect();
        for handler in &self.book_eviction_handlers {
            handler(&ids);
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

    fn mark_all_subscribed_book_details_dirty(&mut self) {
        let detail_regions: Vec<LibraryRegion> = self
            .region_subscribers
            .iter()
            .filter(|(region, subs)| {
                !subs.is_empty() && matches!(region, LibraryRegion::BookDetail { .. })
            })
            .map(|(region, _)| region.clone())
            .collect();
        for region in detail_regions {
            self.dirty_regions.insert(region);
        }
    }

    async fn initialize_region_cache(&mut self, region: &LibraryRegion) -> Option<SharedWireFrame> {
        let wire_region = WireLibraryRegion::from(region);
        self.projection_queries += 1;

        match region {
            LibraryRegion::Bookshelf => {
                let res = self.attached.as_ref()?.book_queries.project_bookshelf().await;
                match res {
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
                }
            }
            LibraryRegion::ArchivedItems => {
                let res = self
                    .attached
                    .as_ref()?
                    .book_queries
                    .project_archived_items()
                    .await;
                match res {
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
                }
            }
            LibraryRegion::GroupTree => {
                let res = self
                    .attached
                    .as_ref()?
                    .group_queries
                    .project_group_tree()
                    .await;
                match res {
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
                }
            }
            LibraryRegion::TagTree => {
                let res = self.attached.as_ref()?.tag_queries.project_tag_tree().await;
                match res {
                    Ok(nodes) => {
                        let dtos: Vec<TagTreeNodeDto> =
                            nodes.into_iter().map(TagTreeNodeDto::from).collect();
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
                }
            }
            LibraryRegion::BookshelfTagIndex => {
                let res = self
                    .attached
                    .as_ref()?
                    .tag_queries
                    .project_bookshelf_tag_index()
                    .await;
                match res {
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
                }
            }
            LibraryRegion::BookDetail { book_id } => {
                let res = self
                    .attached
                    .as_ref()?
                    .book_queries
                    .project_book_detail(book_id.clone())
                    .await;
                match res {
                    Ok(detail) => {
                        let cache = SnapshotRegionCache::new(detail.map(Box::new));
                        let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                            region: wire_region,
                            rev: cache.rev(),
                            data: WireSnapshotData::BookDetail(cache.snapshot_value()),
                        }));
                        self.caches.book_details.insert(book_id.clone(), cache);
                        Some(frame)
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to project book detail snapshot");
                        None
                    }
                }
            }
            LibraryRegion::BookBookmarks { book_id } => {
                let res = self
                    .attached
                    .as_ref()?
                    .book_queries
                    .project_book_bookmarks(book_id.clone())
                    .await;
                match res {
                    Ok(items) => {
                        let cache = KeyedCollectionCache::new(items);
                        let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                            region: wire_region,
                            rev: cache.rev(),
                            data: WireSnapshotData::BookBookmarks(cache.snapshot_items()),
                        }));
                        self.caches.book_bookmarks.insert(book_id.clone(), cache);
                        Some(frame)
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to project book bookmarks snapshot");
                        None
                    }
                }
            }
            LibraryRegion::BookHighlights { book_id } => {
                let res = self
                    .attached
                    .as_ref()?
                    .book_queries
                    .project_book_highlights(book_id.clone())
                    .await;
                match res {
                    Ok(items) => {
                        let cache = KeyedCollectionCache::new(items);
                        let frame = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                            region: wire_region,
                            rev: cache.rev(),
                            data: WireSnapshotData::BookHighlights(cache.snapshot_items()),
                        }));
                        self.caches.book_highlights.insert(book_id.clone(), cache);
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
        if self.dirty_regions.is_empty() || self.attached.is_none() {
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

    /// Early-flushes a region waiting in the `15ms` dirty window when a `Subscribe` arrives,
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
            LibraryRegion::Bookshelf => {
                match self.attached.as_ref()?.book_queries.project_bookshelf().await {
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
                }
            }
            LibraryRegion::ArchivedItems => {
                match self
                    .attached
                    .as_ref()?
                    .book_queries
                    .project_archived_items()
                    .await
                {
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
                }
            }
            LibraryRegion::GroupTree => {
                match self
                    .attached
                    .as_ref()?
                    .group_queries
                    .project_group_tree()
                    .await
                {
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
                }
            }
            LibraryRegion::TagTree => {
                match self.attached.as_ref()?.tag_queries.project_tag_tree().await {
                    Ok(nodes) => {
                        let dtos: Vec<TagTreeNodeDto> =
                            nodes.into_iter().map(TagTreeNodeDto::from).collect();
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
                }
            }
            LibraryRegion::BookshelfTagIndex => {
                match self
                    .attached
                    .as_ref()?
                    .tag_queries
                    .project_bookshelf_tag_index()
                    .await
                {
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
                }
            }
            LibraryRegion::BookDetail { book_id } => {
                match self
                    .attached
                    .as_ref()?
                    .book_queries
                    .project_book_detail(book_id.clone())
                    .await
                {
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
                }
            }
            LibraryRegion::BookBookmarks { book_id } => {
                match self
                    .attached
                    .as_ref()?
                    .book_queries
                    .project_book_bookmarks(book_id.clone())
                    .await
                {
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
                match self
                    .attached
                    .as_ref()?
                    .book_queries
                    .project_book_highlights(book_id.clone())
                    .await
                {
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

async fn recv_invalidation(attached: &mut Option<AttachedLibrary>) -> LibraryInvalidation {
    let Some(lib) = attached.as_mut() else {
        return std::future::pending().await;
    };
    let Some(rx) = lib.invalidation_rx.as_mut() else {
        return std::future::pending().await;
    };
    match rx.recv().await {
        Some(invalidation) => invalidation,
        None => {
            lib.invalidation_rx = None;
            std::future::pending().await
        }
    }
}

#[allow(dead_code)]
pub(crate) mod stub_engine {
    use std::{
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
    };

    use bytes::Bytes;
    use pdfium_render::prelude::Pdfium;
    use tokio::io::AsyncRead;

    use crate::dto::{
        stub_domain_cmds::{
            BookCommand, BookFileDescriptor, BookId, BookType, CoverByteStream, GetBookCoverQuery,
            GetBookFileDescriptorQuery, GetBookNavigationQuery, GroupCommand, Phase1BridgeError,
            TagCommand,
        },
        stub_dtos::{
            ArchivedItemDto, BookDetailDto, BookNavigationOutput, BookSummaryDto,
            BookTagIndexEntryDto, BookmarkOutput, GroupTreeNodeOutput, HighlightOutput,
            TagTreeNodeOutput,
        },
    };

    #[derive(Debug, Default)]
    pub struct StubBookFileService;

    impl StubBookFileService {
        pub fn probe_book_file(&self, _hash: &str) -> Result<blake3::Hash, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub fn parse_existing_hash(&self, _hash: &str) -> Result<blake3::Hash, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub fn has_book_file(&self, _hash: &blake3::Hash) -> bool {
            false
        }

        pub async fn upload_book_file<R>(
            &self,
            _hash: String,
            _declared_size: u64,
            _reader: R,
        ) -> Result<(), Phase1BridgeError>
        where
            R: AsyncRead + Unpin + Send,
        {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn read_book_file_exact_at(
            &self,
            _hash: &blake3::Hash,
            _offset: u64,
            _len: usize,
        ) -> Result<Bytes, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct StubBookCommandService;

    impl StubBookCommandService {
        pub async fn execute(&self, _cmd: BookCommand) -> Result<(), Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct StubGroupCommandService;

    impl StubGroupCommandService {
        pub async fn execute(&self, _cmd: GroupCommand) -> Result<(), Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct StubTagCommandService;

    impl StubTagCommandService {
        pub async fn execute(&self, _cmd: TagCommand) -> Result<(), Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct StubBookQueryService;

    impl StubBookQueryService {
        pub async fn project_bookshelf(&self) -> Result<Vec<BookSummaryDto>, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn project_archived_items(
            &self,
        ) -> Result<Vec<ArchivedItemDto>, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn project_book_detail(
            &self,
            _id: BookId,
        ) -> Result<Option<BookDetailDto>, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn project_book_bookmarks(
            &self,
            _id: BookId,
        ) -> Result<Vec<BookmarkOutput>, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn project_book_highlights(
            &self,
            _id: BookId,
        ) -> Result<Vec<HighlightOutput>, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn get_book_navigation(
            &self,
            _q: GetBookNavigationQuery,
        ) -> Result<BookNavigationOutput, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn get_book_file_descriptor(
            &self,
            _q: GetBookFileDescriptorQuery,
        ) -> Result<BookFileDescriptor, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn get_cover(
            &self,
            _q: GetBookCoverQuery,
        ) -> Result<(CoverByteStream, String), Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct StubGroupQueryService;

    impl StubGroupQueryService {
        pub async fn project_group_tree(
            &self,
        ) -> Result<Vec<GroupTreeNodeOutput>, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct StubTagQueryService;

    impl StubTagQueryService {
        pub async fn project_tag_tree(&self) -> Result<Vec<TagTreeNodeOutput>, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn project_bookshelf_tag_index(
            &self,
        ) -> Result<Vec<BookTagIndexEntryDto>, Phase1BridgeError> {
            Err(Phase1BridgeError::RuntimeNotReady)
        }
    }

    #[derive(Debug)]
    pub struct StubLocalLibrary {
        root_dir: PathBuf,
        db_path: PathBuf,
        book_files: Arc<StubBookFileService>,
    }

    impl StubLocalLibrary {
        pub async fn open(
            root_dir: impl Into<PathBuf>,
            _pdfium: Option<Arc<Mutex<Pdfium>>>,
        ) -> Result<Self, Phase1BridgeError> {
            let _ = root_dir.into();
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub async fn open_with_invalidation_sender(
            root_dir: impl Into<PathBuf>,
            _pdfium: Option<Arc<Mutex<Pdfium>>>,
        ) -> Result<Self, Phase1BridgeError> {
            let _ = root_dir.into();
            Err(Phase1BridgeError::RuntimeNotReady)
        }

        pub fn root_dir(&self) -> &Path {
            &self.root_dir
        }

        pub fn db_path(&self) -> &Path {
            &self.db_path
        }

        pub fn book_file_service(&self) -> &Arc<StubBookFileService> {
            &self.book_files
        }

        pub fn book_command_service(&self) -> StubBookCommandService {
            StubBookCommandService
        }

        pub fn group_command_service(&self) -> StubGroupCommandService {
            StubGroupCommandService
        }

        pub fn tag_command_service(&self) -> StubTagCommandService {
            StubTagCommandService
        }

        pub fn book_query_service(&self) -> StubBookQueryService {
            StubBookQueryService
        }

        pub fn group_query_service(&self) -> StubGroupQueryService {
            StubGroupQueryService
        }

        pub fn tag_query_service(&self) -> StubTagQueryService {
            StubTagQueryService
        }
    }

    pub async fn stub_checkpoint_library_wal(_db_path: &Path) -> Result<(), Phase1BridgeError> {
        Ok(())
    }

    pub fn stub_detect_book_type(_file: &mut std::fs::File) -> Result<BookType, Phase1BridgeError> {
        Err(Phase1BridgeError::UnsupportedBookFile)
    }

    pub fn stub_extract_book_file_metadata_title(_file: &mut std::fs::File) -> Option<String> {
        None
    }
}
