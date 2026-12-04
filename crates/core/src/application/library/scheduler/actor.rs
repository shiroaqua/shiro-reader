use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

use crate::application::library::{
    book::service::BookQueryService,
    ports::{BookFileStore, InvalidationSink, LibraryInvalidation},
    scheduler::{
        cache::{KeyedCollectionCache, RegionCacheStore, SnapshotRegionCache},
        region::{
            CoreRegionFrame, CoreRegionKeyedDiff, CoreRegionSnapshot, LibraryRegion,
            SchedulerDiagnostics, SessionId,
        },
    },
    tag::service::TagQueryService,
};

/// Default micro-batch coalescing window for dirty region invalidations (`15ms`).
pub const DEFAULT_COALESCE_WINDOW: Duration = Duration::from_millis(15);

#[derive(Debug)]
pub(crate) enum SessionSink {
    Direct(mpsc::UnboundedSender<Arc<CoreRegionFrame>>),
    Tagged(mpsc::UnboundedSender<(SessionId, Arc<CoreRegionFrame>)>),
}

impl SessionSink {
    fn is_closed(&self) -> bool {
        match self {
            Self::Direct(tx) => tx.is_closed(),
            Self::Tagged(tx) => tx.is_closed(),
        }
    }

    fn send(&self, session_id: &SessionId, frame: Arc<CoreRegionFrame>) -> bool {
        match self {
            Self::Direct(tx) => tx.send(frame).is_ok(),
            Self::Tagged(tx) => tx.send((session_id.clone(), frame)).is_ok(),
        }
    }
}

#[derive(Debug)]
pub(crate) enum SchedulerCommand {
    ConnectSession {
        session_id: SessionId,
        sink: SessionSink,
    },
    Subscribe {
        session_id: SessionId,
        region: LibraryRegion,
    },
    Unsubscribe {
        session_id: SessionId,
        region: LibraryRegion,
    },
    DisconnectSession {
        session_id: SessionId,
    },
    Invalidate(LibraryInvalidation),
    Diagnostics(oneshot::Sender<SchedulerDiagnostics>),
    Shutdown,
}

#[derive(Debug, Clone)]
enum SchedulerSender {
    Strong(mpsc::UnboundedSender<SchedulerCommand>),
    Weak(mpsc::WeakUnboundedSender<SchedulerCommand>),
}

impl SchedulerSender {
    fn send(&self, command: SchedulerCommand) -> bool {
        match self {
            Self::Strong(tx) => tx.send(command).is_ok(),
            Self::Weak(weak) => weak.upgrade().is_some_and(|tx| tx.send(command).is_ok()),
        }
    }
}

/// Lightweight cloneable handle to `SchedulerActor`.
///
/// Implements `InvalidationSink` by moving `LibraryInvalidation` messages across
/// an unbounded MPSC channel without blocking callers or introducing shared locks.
#[derive(Debug, Clone)]
pub struct LibrarySchedulerHandle {
    tx: SchedulerSender,
}

impl LibrarySchedulerHandle {
    pub(crate) fn channel() -> (Self, mpsc::UnboundedReceiver<SchedulerCommand>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                tx: SchedulerSender::Strong(tx),
            },
            rx,
        )
    }

    /// Creates a weak handle that does not keep `SchedulerActor`'s channel open by itself.
    ///
    /// Used when injecting the sink into `BookFileService`, which is also held by
    /// `BookQueryService` inside `SchedulerActor`, avoiding any strong reference cycle.
    pub(crate) fn weak_clone(&self) -> Self {
        let weak = match &self.tx {
            SchedulerSender::Strong(tx) => tx.downgrade(),
            SchedulerSender::Weak(weak) => weak.clone(),
        };
        Self {
            tx: SchedulerSender::Weak(weak),
        }
    }

    /// Connects or replaces a session with a dedicated per-session frame receiver.
    ///
    /// If `session_id` already exists, its previous subscriptions and channel are
    /// cleaned up before binding the new channel.
    pub fn connect_session(
        &self,
        session_id: impl Into<SessionId>,
    ) -> mpsc::UnboundedReceiver<Arc<CoreRegionFrame>> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.connect_session_sender(session_id, tx);
        rx
    }

    /// Connects or replaces a session using a caller-supplied frame sender.
    pub fn connect_session_sender(
        &self,
        session_id: impl Into<SessionId>,
        sender: mpsc::UnboundedSender<Arc<CoreRegionFrame>>,
    ) {
        let _ = self.tx.send(SchedulerCommand::ConnectSession {
            session_id: session_id.into(),
            sink: SessionSink::Direct(sender),
        });
    }

    /// Connects or replaces a session delivering `(SessionId, Arc<CoreRegionFrame>)` tuples
    /// into a shared multiplexed channel (such as `SessionBridgeActor`'s inbox).
    pub fn connect_tagged_session(
        &self,
        session_id: impl Into<SessionId>,
        sender: mpsc::UnboundedSender<(SessionId, Arc<CoreRegionFrame>)>,
    ) {
        let _ = self.tx.send(SchedulerCommand::ConnectSession {
            session_id: session_id.into(),
            sink: SessionSink::Tagged(sender),
        });
    }

    /// Idempotently subscribes `session_id` to `region` and unconditionally pushes
    /// a current `Snapshot` frame to `session_id`.
    pub fn subscribe(&self, session_id: impl Into<SessionId>, region: LibraryRegion) {
        let _ = self.tx.send(SchedulerCommand::Subscribe {
            session_id: session_id.into(),
            region,
        });
    }

    /// Unsubscribes `session_id` from `region`, immediately freeing the region's cache
    /// when its subscriber set becomes empty.
    pub fn unsubscribe(&self, session_id: impl Into<SessionId>, region: LibraryRegion) {
        let _ = self.tx.send(SchedulerCommand::Unsubscribe {
            session_id: session_id.into(),
            region,
        });
    }

    /// Removes `session_id` and cleans up all of its active region subscriptions.
    pub fn disconnect_session(&self, session_id: impl Into<SessionId>) {
        let _ = self.tx.send(SchedulerCommand::DisconnectSession {
            session_id: session_id.into(),
        });
    }

    /// Signals `SchedulerActor` to terminate immediately and release its database handles.
    pub fn shutdown(&self) {
        let _ = self.tx.send(SchedulerCommand::Shutdown);
    }

    /// Queries point-in-time scheduler diagnostics after processing all previously queued commands.
    pub async fn diagnostics(&self) -> Option<SchedulerDiagnostics> {
        let (tx, rx) = oneshot::channel();
        if !self.tx.send(SchedulerCommand::Diagnostics(tx)) {
            return None;
        }
        rx.await.ok()
    }
}

impl InvalidationSink for LibrarySchedulerHandle {
    #[inline]
    fn invalidate(&self, invalidation: LibraryInvalidation) {
        let _ = self.tx.send(SchedulerCommand::Invalidate(invalidation));
    }
}

#[derive(Debug)]
struct SessionState {
    sink: SessionSink,
    subscriptions: HashSet<LibraryRegion>,
}

/// Single-owner reactive region scheduler actor.
///
/// Exclusively owns session tables, monomorphized keyed/snapshot caches, dirty-region
/// coalescing state, and read-side query services via `&mut self` with zero locks.
pub struct SchedulerActor<F, S = LibrarySchedulerHandle> {
    command_rx: mpsc::UnboundedReceiver<SchedulerCommand>,
    book_queries: BookQueryService<F, S>,
    tag_queries: TagQueryService,
    sessions: HashMap<SessionId, SessionState>,
    region_subscribers: HashMap<LibraryRegion, HashSet<SessionId>>,
    caches: RegionCacheStore,
    dirty_regions: HashSet<LibraryRegion>,
    flush_deadline: Option<Instant>,
    coalesce_window: Duration,
    projection_queries: u64,
}

impl<F, S> SchedulerActor<F, S>
where
    F: BookFileStore + Send + Sync + 'static,
    S: Send + Sync + 'static,
{
    pub(crate) fn new(
        command_rx: mpsc::UnboundedReceiver<SchedulerCommand>,
        book_queries: BookQueryService<F, S>,
        tag_queries: TagQueryService,
    ) -> Self {
        Self::with_coalesce_window(
            command_rx,
            book_queries,
            tag_queries,
            DEFAULT_COALESCE_WINDOW,
        )
    }

    pub(crate) fn with_coalesce_window(
        command_rx: mpsc::UnboundedReceiver<SchedulerCommand>,
        book_queries: BookQueryService<F, S>,
        tag_queries: TagQueryService,
        coalesce_window: Duration,
    ) -> Self {
        Self {
            command_rx,
            book_queries,
            tag_queries,
            sessions: HashMap::new(),
            region_subscribers: HashMap::new(),
            caches: RegionCacheStore::default(),
            dirty_regions: HashSet::new(),
            flush_deadline: None,
            coalesce_window,
            projection_queries: 0,
        }
    }

    /// Spawns a `SchedulerActor` on the current Tokio runtime and returns its handle and task.
    pub fn spawn(
        book_queries: BookQueryService<F, S>,
        tag_queries: TagQueryService,
    ) -> (LibrarySchedulerHandle, tokio::task::JoinHandle<()>) {
        Self::spawn_with_coalesce_window(book_queries, tag_queries, DEFAULT_COALESCE_WINDOW)
    }

    /// Spawns a `SchedulerActor` with a custom coalescing window.
    pub fn spawn_with_coalesce_window(
        book_queries: BookQueryService<F, S>,
        tag_queries: TagQueryService,
        coalesce_window: Duration,
    ) -> (LibrarySchedulerHandle, tokio::task::JoinHandle<()>) {
        let (handle, command_rx) = LibrarySchedulerHandle::channel();
        let actor = Self::with_coalesce_window(
            command_rx,
            book_queries,
            tag_queries,
            coalesce_window,
        );
        let task = tokio::spawn(actor.run());
        (handle, task)
    }

    pub async fn run(mut self) {
        loop {
            let maybe_deadline = self.flush_deadline;
            tokio::select! {
                biased;

                maybe_cmd = self.command_rx.recv() => {
                    match maybe_cmd {
                        Some(SchedulerCommand::Shutdown) | None => {
                            break;
                        }
                        Some(cmd) => {
                            self.handle_command(cmd).await;
                        }
                    }
                }
                () = async {
                    match maybe_deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    self.flush_deadline = None;
                    self.flush_all_dirty().await;
                }
            }
        }
    }

    async fn handle_command(&mut self, command: SchedulerCommand) {
        match command {
            SchedulerCommand::ConnectSession { session_id, sink } => {
                self.remove_session(&session_id);
                if !sink.is_closed() {
                    self.sessions.insert(
                        session_id,
                        SessionState {
                            sink,
                            subscriptions: HashSet::new(),
                        },
                    );
                }
            }
            SchedulerCommand::Subscribe { session_id, region } => {
                self.handle_subscribe(session_id, region).await;
            }
            SchedulerCommand::Unsubscribe { session_id, region } => {
                self.unsubscribe_session(&session_id, &region);
                self.prune_closed_sessions();
            }
            SchedulerCommand::DisconnectSession { session_id } => {
                self.remove_session(&session_id);
            }
            SchedulerCommand::Invalidate(invalidation) => {
                self.prune_closed_sessions();
                self.handle_invalidation(invalidation);
            }
            SchedulerCommand::Diagnostics(reply) => {
                self.prune_closed_sessions();
                let _ = reply.send(SchedulerDiagnostics {
                    active_sessions: self.sessions.len(),
                    subscribed_regions: self.region_subscribers.len(),
                    cached_regions: self.caches.cached_region_count(),
                    dirty_regions: self.dirty_regions.len(),
                    projection_queries: self.projection_queries,
                });
            }
            SchedulerCommand::Shutdown => {}
        }
    }

    async fn handle_subscribe(&mut self, session_id: SessionId, region: LibraryRegion) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return;
        };
        if session.sink.is_closed() {
            self.remove_session(&session_id);
            return;
        }

        session.subscriptions.insert(region.clone());
        self.region_subscribers
            .entry(region.clone())
            .or_default()
            .insert(session_id.clone());

        if !self.caches.contains(&region) {
            self.dirty_regions.remove(&region);
            if self.dirty_regions.is_empty() {
                self.flush_deadline = None;
            }
            if let Some(snapshot_frame) = self.initialize_region_cache(&region).await {
                self.send_to_session(&session_id, snapshot_frame);
            }
            return;
        }

        if self.dirty_regions.remove(&region) {
            if self.dirty_regions.is_empty() {
                self.flush_deadline = None;
            }
            self.flush_region_for_subscribe(&session_id, &region).await;
            return;
        }

        if let Some(snapshot_frame) = self.caches.snapshot_frame(&region) {
            self.send_to_session(&session_id, snapshot_frame);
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
                self.mark_region_dirty(LibraryRegion::ArchivedBooks);
                self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
            }
            LibraryInvalidation::BookMetadataEdited { book_id } => {
                self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
            }
            LibraryInvalidation::BookSyncStateChanged { book_id } => {
                self.mark_region_dirty(LibraryRegion::Bookshelf);
                self.mark_region_dirty(LibraryRegion::ArchivedBooks);
                self.mark_region_dirty(LibraryRegion::BookDetail { book_id });
            }
            LibraryInvalidation::BooksArchived { book_ids } => {
                self.mark_region_dirty(LibraryRegion::Bookshelf);
                self.mark_region_dirty(LibraryRegion::ArchivedBooks);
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
                self.mark_region_dirty(LibraryRegion::ArchivedBooks);
                self.mark_region_dirty(LibraryRegion::BookshelfTagIndex);
                self.mark_region_dirty(LibraryRegion::BookDetail {
                    book_id: book_id.clone(),
                });
                self.mark_region_dirty(LibraryRegion::BookBookmarks {
                    book_id: book_id.clone(),
                });
                self.mark_region_dirty(LibraryRegion::BookHighlights { book_id });
            }
            LibraryInvalidation::ArchivedBooksPurged { .. } => {
                self.mark_region_dirty(LibraryRegion::ArchivedBooks);
            }
            LibraryInvalidation::BookBookmarksChanged { book_id } => {
                self.mark_region_dirty(LibraryRegion::BookBookmarks { book_id });
            }
            LibraryInvalidation::BookHighlightsChanged { book_id } => {
                self.mark_region_dirty(LibraryRegion::BookHighlights { book_id });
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
            LibraryInvalidation::BookFileStored { .. } => {
                self.mark_region_dirty(LibraryRegion::Bookshelf);
                self.mark_region_dirty(LibraryRegion::ArchivedBooks);
                self.mark_all_subscribed_book_details_dirty();
            }
        }

        if !self.dirty_regions.is_empty() && self.flush_deadline.is_none() {
            self.flush_deadline = Some(Instant::now() + self.coalesce_window);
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

    async fn initialize_region_cache(
        &mut self,
        region: &LibraryRegion,
    ) -> Option<Arc<CoreRegionFrame>> {
        self.projection_queries += 1;
        match region {
            LibraryRegion::Bookshelf => match self.book_queries.project_bookshelf().await {
                Ok(items) => {
                    let cache = KeyedCollectionCache::new(items);
                    let frame = Arc::new(CoreRegionFrame::Snapshot {
                        rev: cache.rev(),
                        payload: CoreRegionSnapshot::Bookshelf(cache.snapshot_items()),
                    });
                    self.caches.bookshelf = Some(cache);
                    Some(frame)
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to project bookshelf snapshot");
                    None
                }
            },
            LibraryRegion::ArchivedBooks => {
                match self.book_queries.project_archived_books().await {
                    Ok(items) => {
                        let cache = KeyedCollectionCache::new(items);
                        let frame = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::ArchivedBooks(cache.snapshot_items()),
                        });
                        self.caches.archived_books = Some(cache);
                        Some(frame)
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to project archived books snapshot");
                        None
                    }
                }
            }
            LibraryRegion::TagTree => match self.tag_queries.project_tag_tree().await {
                Ok(nodes) => {
                    let cache = SnapshotRegionCache::new(nodes);
                    let frame = Arc::new(CoreRegionFrame::Snapshot {
                        rev: cache.rev(),
                        payload: CoreRegionSnapshot::TagTree(cache.snapshot_value()),
                    });
                    self.caches.tag_tree = Some(cache);
                    Some(frame)
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to project tag tree snapshot");
                    None
                }
            },
            LibraryRegion::BookshelfTagIndex => {
                match self.tag_queries.project_bookshelf_tag_index().await {
                    Ok(entries) => {
                        let cache = KeyedCollectionCache::new(entries);
                        let frame = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::BookshelfTagIndex(cache.snapshot_items()),
                        });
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
                match self.book_queries.project_book_detail(book_id.clone()).await {
                    Ok(detail) => {
                        let cache = SnapshotRegionCache::new(detail.map(Box::new));
                        let frame = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::BookDetail {
                                book_id: book_id.clone(),
                                data: cache.snapshot_value(),
                            },
                        });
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
                match self
                    .book_queries
                    .project_book_bookmarks(book_id.clone())
                    .await
                {
                    Ok(items) => {
                        let cache = KeyedCollectionCache::new(items);
                        let frame = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::BookBookmarks {
                                book_id: book_id.clone(),
                                data: cache.snapshot_items(),
                            },
                        });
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
                match self
                    .book_queries
                    .project_book_highlights(book_id.clone())
                    .await
                {
                    Ok(items) => {
                        let cache = KeyedCollectionCache::new(items);
                        let frame = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::BookHighlights {
                                book_id: book_id.clone(),
                                data: cache.snapshot_items(),
                            },
                        });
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
        if self.dirty_regions.is_empty() {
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

        self.projection_queries += 1;
        match region {
            LibraryRegion::Bookshelf => match self.book_queries.project_bookshelf().await {
                Ok(items) => {
                    let Some(cache) = self.caches.bookshelf.as_mut() else {
                        return;
                    };
                    if let Some(diff) = cache.reconcile(items) {
                        let frame = Arc::new(CoreRegionFrame::KeyedDiff {
                            base_rev: diff.base_rev,
                            rev: diff.rev,
                            payload: CoreRegionKeyedDiff::Bookshelf {
                                upserts: diff.upserts,
                                removed: diff.removed,
                            },
                        });
                        self.broadcast_to_region(region, frame, None);
                    }
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to flush bookshelf region");
                    self.caches.evict(region);
                }
            },
            LibraryRegion::ArchivedBooks => {
                match self.book_queries.project_archived_books().await {
                    Ok(items) => {
                        let Some(cache) = self.caches.archived_books.as_mut() else {
                            return;
                        };
                        if let Some(diff) = cache.reconcile(items) {
                            let frame = Arc::new(CoreRegionFrame::KeyedDiff {
                                base_rev: diff.base_rev,
                                rev: diff.rev,
                                payload: CoreRegionKeyedDiff::ArchivedBooks {
                                    upserts: diff.upserts,
                                    removed: diff.removed,
                                },
                            });
                            self.broadcast_to_region(region, frame, None);
                        }
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to flush archived books region");
                        self.caches.evict(region);
                    }
                }
            }
            LibraryRegion::TagTree => match self.tag_queries.project_tag_tree().await {
                Ok(nodes) => {
                    let Some(cache) = self.caches.tag_tree.as_mut() else {
                        return;
                    };
                    if let Some(rev) = cache.reconcile(nodes) {
                        let frame = Arc::new(CoreRegionFrame::Snapshot {
                            rev,
                            payload: CoreRegionSnapshot::TagTree(cache.snapshot_value()),
                        });
                        self.broadcast_to_region(region, frame, None);
                    }
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to flush tag tree region");
                    self.caches.evict(region);
                }
            },
            LibraryRegion::BookshelfTagIndex => {
                match self.tag_queries.project_bookshelf_tag_index().await {
                    Ok(entries) => {
                        let Some(cache) = self.caches.bookshelf_tag_index.as_mut() else {
                            return;
                        };
                        if let Some(diff) = cache.reconcile(entries) {
                            let frame = Arc::new(CoreRegionFrame::KeyedDiff {
                                base_rev: diff.base_rev,
                                rev: diff.rev,
                                payload: CoreRegionKeyedDiff::BookshelfTagIndex {
                                    upserts: diff.upserts,
                                    removed: diff.removed,
                                },
                            });
                            self.broadcast_to_region(region, frame, None);
                        }
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to flush bookshelf tag index region");
                        self.caches.evict(region);
                    }
                }
            }
            LibraryRegion::BookDetail { book_id } => {
                match self.book_queries.project_book_detail(book_id.clone()).await {
                    Ok(detail) => {
                        let Some(cache) = self.caches.book_details.get_mut(book_id) else {
                            return;
                        };
                        if let Some(rev) = cache.reconcile(detail.map(Box::new)) {
                            let frame = Arc::new(CoreRegionFrame::Snapshot {
                                rev,
                                payload: CoreRegionSnapshot::BookDetail {
                                    book_id: book_id.clone(),
                                    data: cache.snapshot_value(),
                                },
                            });
                            self.broadcast_to_region(region, frame, None);
                        }
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to flush book detail region");
                        self.caches.evict(region);
                    }
                }
            }
            LibraryRegion::BookBookmarks { book_id } => {
                match self
                    .book_queries
                    .project_book_bookmarks(book_id.clone())
                    .await
                {
                    Ok(items) => {
                        let Some(cache) = self.caches.book_bookmarks.get_mut(book_id) else {
                            return;
                        };
                        if let Some(diff) = cache.reconcile(items) {
                            let frame = Arc::new(CoreRegionFrame::KeyedDiff {
                                base_rev: diff.base_rev,
                                rev: diff.rev,
                                payload: CoreRegionKeyedDiff::BookBookmarks {
                                    book_id: book_id.clone(),
                                    upserts: diff.upserts,
                                    removed: diff.removed,
                                },
                            });
                            self.broadcast_to_region(region, frame, None);
                        }
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to flush book bookmarks region");
                        self.caches.evict(region);
                    }
                }
            }
            LibraryRegion::BookHighlights { book_id } => {
                match self
                    .book_queries
                    .project_book_highlights(book_id.clone())
                    .await
                {
                    Ok(items) => {
                        let Some(cache) = self.caches.book_highlights.get_mut(book_id) else {
                            return;
                        };
                        if let Some(diff) = cache.reconcile(items) {
                            let frame = Arc::new(CoreRegionFrame::KeyedDiff {
                                base_rev: diff.base_rev,
                                rev: diff.rev,
                                payload: CoreRegionKeyedDiff::BookHighlights {
                                    book_id: book_id.clone(),
                                    upserts: diff.upserts,
                                    removed: diff.removed,
                                },
                            });
                            self.broadcast_to_region(region, frame, None);
                        }
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to flush book highlights region");
                        self.caches.evict(region);
                    }
                }
            }
        }
    }

    /// Early-flushes a region that was waiting in the `15ms` dirty window when a `Subscribe`
    /// arrives, preventing any `baseRev` discontinuity between existing and new subscribers.
    async fn flush_region_for_subscribe(&mut self, requester: &SessionId, region: &LibraryRegion) {
        self.projection_queries += 1;
        match region {
            LibraryRegion::Bookshelf => match self.book_queries.project_bookshelf().await {
                Ok(items) => {
                    let Some(cache) = self.caches.bookshelf.as_mut() else {
                        return;
                    };
                    let maybe_diff = cache.reconcile(items);
                    let snapshot = Arc::new(CoreRegionFrame::Snapshot {
                        rev: cache.rev(),
                        payload: CoreRegionSnapshot::Bookshelf(cache.snapshot_items()),
                    });
                    if let Some(diff) = maybe_diff {
                        let diff_frame = Arc::new(CoreRegionFrame::KeyedDiff {
                            base_rev: diff.base_rev,
                            rev: diff.rev,
                            payload: CoreRegionKeyedDiff::Bookshelf {
                                upserts: diff.upserts,
                                removed: diff.removed,
                            },
                        });
                        self.broadcast_to_region(region, diff_frame, Some(requester));
                    }
                    self.send_to_session(requester, snapshot);
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to early-flush bookshelf on subscribe");
                    self.caches.evict(region);
                }
            },
            LibraryRegion::ArchivedBooks => {
                match self.book_queries.project_archived_books().await {
                    Ok(items) => {
                        let Some(cache) = self.caches.archived_books.as_mut() else {
                            return;
                        };
                        let maybe_diff = cache.reconcile(items);
                        let snapshot = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::ArchivedBooks(cache.snapshot_items()),
                        });
                        if let Some(diff) = maybe_diff {
                            let diff_frame = Arc::new(CoreRegionFrame::KeyedDiff {
                                base_rev: diff.base_rev,
                                rev: diff.rev,
                                payload: CoreRegionKeyedDiff::ArchivedBooks {
                                    upserts: diff.upserts,
                                    removed: diff.removed,
                                },
                            });
                            self.broadcast_to_region(region, diff_frame, Some(requester));
                        }
                        self.send_to_session(requester, snapshot);
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to early-flush archived books on subscribe");
                        self.caches.evict(region);
                    }
                }
            }
            LibraryRegion::TagTree => match self.tag_queries.project_tag_tree().await {
                Ok(nodes) => {
                    let Some(cache) = self.caches.tag_tree.as_mut() else {
                        return;
                    };
                    let changed = cache.reconcile(nodes).is_some();
                    let snapshot = Arc::new(CoreRegionFrame::Snapshot {
                        rev: cache.rev(),
                        payload: CoreRegionSnapshot::TagTree(cache.snapshot_value()),
                    });
                    if changed {
                        self.broadcast_to_region(region, snapshot, None);
                    } else {
                        self.send_to_session(requester, snapshot);
                    }
                }
                Err(err) => {
                    tracing::error!(?region, error = %err, "failed to early-flush tag tree on subscribe");
                    self.caches.evict(region);
                }
            },
            LibraryRegion::BookshelfTagIndex => {
                match self.tag_queries.project_bookshelf_tag_index().await {
                    Ok(entries) => {
                        let Some(cache) = self.caches.bookshelf_tag_index.as_mut() else {
                            return;
                        };
                        let maybe_diff = cache.reconcile(entries);
                        let snapshot = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::BookshelfTagIndex(cache.snapshot_items()),
                        });
                        if let Some(diff) = maybe_diff {
                            let diff_frame = Arc::new(CoreRegionFrame::KeyedDiff {
                                base_rev: diff.base_rev,
                                rev: diff.rev,
                                payload: CoreRegionKeyedDiff::BookshelfTagIndex {
                                    upserts: diff.upserts,
                                    removed: diff.removed,
                                },
                            });
                            self.broadcast_to_region(region, diff_frame, Some(requester));
                        }
                        self.send_to_session(requester, snapshot);
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to early-flush bookshelf tag index on subscribe");
                        self.caches.evict(region);
                    }
                }
            }
            LibraryRegion::BookDetail { book_id } => {
                match self.book_queries.project_book_detail(book_id.clone()).await {
                    Ok(detail) => {
                        let Some(cache) = self.caches.book_details.get_mut(book_id) else {
                            return;
                        };
                        let changed = cache.reconcile(detail.map(Box::new)).is_some();
                        let snapshot = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::BookDetail {
                                book_id: book_id.clone(),
                                data: cache.snapshot_value(),
                            },
                        });
                        if changed {
                            self.broadcast_to_region(region, snapshot, None);
                        } else {
                            self.send_to_session(requester, snapshot);
                        }
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to early-flush book detail on subscribe");
                        self.caches.evict(region);
                    }
                }
            }
            LibraryRegion::BookBookmarks { book_id } => {
                match self
                    .book_queries
                    .project_book_bookmarks(book_id.clone())
                    .await
                {
                    Ok(items) => {
                        let Some(cache) = self.caches.book_bookmarks.get_mut(book_id) else {
                            return;
                        };
                        let maybe_diff = cache.reconcile(items);
                        let snapshot = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::BookBookmarks {
                                book_id: book_id.clone(),
                                data: cache.snapshot_items(),
                            },
                        });
                        if let Some(diff) = maybe_diff {
                            let diff_frame = Arc::new(CoreRegionFrame::KeyedDiff {
                                base_rev: diff.base_rev,
                                rev: diff.rev,
                                payload: CoreRegionKeyedDiff::BookBookmarks {
                                    book_id: book_id.clone(),
                                    upserts: diff.upserts,
                                    removed: diff.removed,
                                },
                            });
                            self.broadcast_to_region(region, diff_frame, Some(requester));
                        }
                        self.send_to_session(requester, snapshot);
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to early-flush book bookmarks on subscribe");
                        self.caches.evict(region);
                    }
                }
            }
            LibraryRegion::BookHighlights { book_id } => {
                match self
                    .book_queries
                    .project_book_highlights(book_id.clone())
                    .await
                {
                    Ok(items) => {
                        let Some(cache) = self.caches.book_highlights.get_mut(book_id) else {
                            return;
                        };
                        let maybe_diff = cache.reconcile(items);
                        let snapshot = Arc::new(CoreRegionFrame::Snapshot {
                            rev: cache.rev(),
                            payload: CoreRegionSnapshot::BookHighlights {
                                book_id: book_id.clone(),
                                data: cache.snapshot_items(),
                            },
                        });
                        if let Some(diff) = maybe_diff {
                            let diff_frame = Arc::new(CoreRegionFrame::KeyedDiff {
                                base_rev: diff.base_rev,
                                rev: diff.rev,
                                payload: CoreRegionKeyedDiff::BookHighlights {
                                    book_id: book_id.clone(),
                                    upserts: diff.upserts,
                                    removed: diff.removed,
                                },
                            });
                            self.broadcast_to_region(region, diff_frame, Some(requester));
                        }
                        self.send_to_session(requester, snapshot);
                    }
                    Err(err) => {
                        tracing::error!(?region, error = %err, "failed to early-flush book highlights on subscribe");
                        self.caches.evict(region);
                    }
                }
            }
        }
    }

    fn send_to_session(&mut self, session_id: &SessionId, frame: Arc<CoreRegionFrame>) {
        let is_dead = match self.sessions.get(session_id) {
            Some(session) => !session.sink.send(session_id, frame),
            None => false,
        };
        if is_dead {
            self.remove_session(session_id);
        }
    }

    fn broadcast_to_region(
        &mut self,
        region: &LibraryRegion,
        frame: Arc<CoreRegionFrame>,
        exclude: Option<&SessionId>,
    ) {
        let Some(subscribers) = self.region_subscribers.get(region) else {
            return;
        };
        let mut dead_sessions = Vec::new();
        for session_id in subscribers {
            if exclude.is_some_and(|ex| ex == session_id) {
                continue;
            }
            let delivered = self
                .sessions
                .get(session_id)
                .is_some_and(|session| session.sink.send(session_id, Arc::clone(&frame)));
            if !delivered {
                dead_sessions.push(session_id.clone());
            }
        }
        for dead_id in dead_sessions {
            self.remove_session(&dead_id);
        }
    }

    fn unsubscribe_session(&mut self, session_id: &SessionId, region: &LibraryRegion) {
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.subscriptions.remove(region);
        }
        let became_empty = match self.region_subscribers.get_mut(region) {
            Some(subs) => {
                subs.remove(session_id);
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

    fn remove_session(&mut self, session_id: &SessionId) {
        let Some(session) = self.sessions.remove(session_id) else {
            return;
        };
        for region in session.subscriptions {
            let became_empty = match self.region_subscribers.get_mut(&region) {
                Some(subs) => {
                    subs.remove(session_id);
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
        let closed_ids: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, state)| state.sink.is_closed())
            .map(|(id, _)| id.clone())
            .collect();
        for id in closed_ids {
            self.remove_session(&id);
        }
    }
}
