use std::{
    collections::{HashMap, HashSet},
    ops::ControlFlow,
    sync::Arc,
};

use serde::{Deserialize, Serialize, Serializer};
use shiro_core::{
    application::library::{
        book::dto::{
            ArchivedBookDto, BookDetailDto, BookSummaryDto, BookmarkOutput, HighlightOutput,
        },
        scheduler::{
            CoreRegionFrame, CoreRegionKeyedDiff, CoreRegionSnapshot,
            LibraryRegion as CoreLibraryRegion, LibrarySchedulerHandle, SessionId,
        },
        tag::dto::BookTagIndexEntryDto,
    },
    domain::library::book::value_objects::BookId,
};
use shiro_error_catalog::ErrorCode;
use tokio::sync::{mpsc, oneshot};

use crate::dto::TagTreeNodeDto;

/// Wire representation of `LibraryRegion` matching `@shiro/ui-shared/region/types.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireLibraryRegion {
    Bookshelf,
    ArchivedBooks,
    TagTree,
    BookshelfTagIndex,
    BookDetail {
        #[serde(rename = "bookId")]
        book_id: String,
    },
    BookBookmarks {
        #[serde(rename = "bookId")]
        book_id: String,
    },
    BookHighlights {
        #[serde(rename = "bookId")]
        book_id: String,
    },
}

impl TryFrom<WireLibraryRegion> for CoreLibraryRegion {
    type Error = ErrorCode;

    fn try_from(value: WireLibraryRegion) -> Result<Self, Self::Error> {
        let parse_id = |raw: &str| BookId::parse(raw).map_err(|_| ErrorCode::BookInvalidId);
        match value {
            WireLibraryRegion::Bookshelf => Ok(Self::Bookshelf),
            WireLibraryRegion::ArchivedBooks => Ok(Self::ArchivedBooks),
            WireLibraryRegion::TagTree => Ok(Self::TagTree),
            WireLibraryRegion::BookshelfTagIndex => Ok(Self::BookshelfTagIndex),
            WireLibraryRegion::BookDetail { book_id } => Ok(Self::BookDetail {
                book_id: parse_id(&book_id)?,
            }),
            WireLibraryRegion::BookBookmarks { book_id } => Ok(Self::BookBookmarks {
                book_id: parse_id(&book_id)?,
            }),
            WireLibraryRegion::BookHighlights { book_id } => Ok(Self::BookHighlights {
                book_id: parse_id(&book_id)?,
            }),
        }
    }
}

impl From<&CoreLibraryRegion> for WireLibraryRegion {
    fn from(region: &CoreLibraryRegion) -> Self {
        match region {
            CoreLibraryRegion::Bookshelf => Self::Bookshelf,
            CoreLibraryRegion::ArchivedBooks => Self::ArchivedBooks,
            CoreLibraryRegion::TagTree => Self::TagTree,
            CoreLibraryRegion::BookshelfTagIndex => Self::BookshelfTagIndex,
            CoreLibraryRegion::BookDetail { book_id } => Self::BookDetail {
                book_id: book_id.to_string(),
            },
            CoreLibraryRegion::BookBookmarks { book_id } => Self::BookBookmarks {
                book_id: book_id.to_string(),
            },
            CoreLibraryRegion::BookHighlights { book_id } => Self::BookHighlights {
                book_id: book_id.to_string(),
            },
        }
    }
}

impl From<CoreLibraryRegion> for WireLibraryRegion {
    fn from(region: CoreLibraryRegion) -> Self {
        Self::from(&region)
    }
}

/// Strongly-typed snapshot payload serialized directly without `serde_json::Value`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum WireSnapshotData {
    Bookshelf(Vec<BookSummaryDto>),
    ArchivedBooks(Vec<ArchivedBookDto>),
    TagTree(Vec<TagTreeNodeDto>),
    BookshelfTagIndex(Vec<BookTagIndexEntryDto>),
    BookDetail(Option<Box<BookDetailDto>>),
    BookBookmarks(Vec<BookmarkOutput>),
    BookHighlights(Vec<HighlightOutput>),
}

/// Strongly-typed keyed-diff upsert array serialized directly without `serde_json::Value`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum WireDiffUpserts {
    Bookshelf(Vec<BookSummaryDto>),
    ArchivedBooks(Vec<ArchivedBookDto>),
    BookshelfTagIndex(Vec<BookTagIndexEntryDto>),
    BookBookmarks(Vec<BookmarkOutput>),
    BookHighlights(Vec<HighlightOutput>),
}

/// Outbound wire frame matching TypeScript `LibraryRegionFrame`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum WireLibraryRegionFrame {
    Snapshot {
        region: WireLibraryRegion,
        rev: u64,
        data: WireSnapshotData,
    },
    KeyedDiff {
        region: WireLibraryRegion,
        #[serde(rename = "baseRev")]
        base_rev: u64,
        rev: u64,
        upserts: WireDiffUpserts,
        removed: Vec<String>,
    },
}

impl WireLibraryRegionFrame {
    pub fn from_core(frame: &CoreRegionFrame) -> Self {
        match frame {
            CoreRegionFrame::Snapshot { rev, payload } => {
                let region = WireLibraryRegion::from(&payload.region());
                let data = match payload {
                    CoreRegionSnapshot::Bookshelf(items) => {
                        WireSnapshotData::Bookshelf(items.clone())
                    }
                    CoreRegionSnapshot::ArchivedBooks(items) => {
                        WireSnapshotData::ArchivedBooks(items.clone())
                    }
                    CoreRegionSnapshot::TagTree(nodes) => WireSnapshotData::TagTree(
                        nodes.iter().cloned().map(TagTreeNodeDto::from).collect(),
                    ),
                    CoreRegionSnapshot::BookshelfTagIndex(items) => {
                        WireSnapshotData::BookshelfTagIndex(items.clone())
                    }
                    CoreRegionSnapshot::BookDetail { data, .. } => {
                        WireSnapshotData::BookDetail(data.clone())
                    }
                    CoreRegionSnapshot::BookBookmarks { data, .. } => {
                        WireSnapshotData::BookBookmarks(data.clone())
                    }
                    CoreRegionSnapshot::BookHighlights { data, .. } => {
                        WireSnapshotData::BookHighlights(data.clone())
                    }
                };
                Self::Snapshot {
                    region,
                    rev: *rev,
                    data,
                }
            }
            CoreRegionFrame::KeyedDiff {
                base_rev,
                rev,
                payload,
            } => {
                let region = WireLibraryRegion::from(&payload.region());
                let (upserts, removed) = match payload {
                    CoreRegionKeyedDiff::Bookshelf { upserts, removed } => (
                        WireDiffUpserts::Bookshelf(upserts.clone()),
                        removed.clone(),
                    ),
                    CoreRegionKeyedDiff::ArchivedBooks { upserts, removed } => (
                        WireDiffUpserts::ArchivedBooks(upserts.clone()),
                        removed.clone(),
                    ),
                    CoreRegionKeyedDiff::BookshelfTagIndex { upserts, removed } => (
                        WireDiffUpserts::BookshelfTagIndex(upserts.clone()),
                        removed.clone(),
                    ),
                    CoreRegionKeyedDiff::BookBookmarks {
                        upserts, removed, ..
                    } => (
                        WireDiffUpserts::BookBookmarks(upserts.clone()),
                        removed.clone(),
                    ),
                    CoreRegionKeyedDiff::BookHighlights {
                        upserts, removed, ..
                    } => (
                        WireDiffUpserts::BookHighlights(upserts.clone()),
                        removed.clone(),
                    ),
                };
                Self::KeyedDiff {
                    region,
                    base_rev: *base_rev,
                    rev: *rev,
                    upserts,
                    removed,
                }
            }
        }
    }

    pub fn region(&self) -> &WireLibraryRegion {
        match self {
            Self::Snapshot { region, .. } | Self::KeyedDiff { region, .. } => region,
        }
    }
}

/// Zero-copy shared wrapper around [`WireLibraryRegionFrame`] for multi-window Tauri `Channel` fan-out.
#[derive(Debug, Clone)]
pub struct SharedWireFrame(pub Arc<WireLibraryRegionFrame>);

impl Serialize for SharedWireFrame {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        (*self.0).serialize(serializer)
    }
}

enum FrameSink {
    Tauri(tauri::ipc::Channel<SharedWireFrame>),
    Memory(mpsc::UnboundedSender<SharedWireFrame>),
}

impl FrameSink {
    fn send(&self, frame: SharedWireFrame) -> bool {
        match self {
            Self::Tauri(channel) => channel.send(frame).is_ok(),
            Self::Memory(tx) => tx.send(frame).is_ok(),
        }
    }
}

enum BridgeCommand {
    Connect {
        window_label: String,
        sink: FrameSink,
        ack: oneshot::Sender<()>,
    },
    Subscribe {
        window_label: String,
        region: CoreLibraryRegion,
        ack: oneshot::Sender<()>,
    },
    Unsubscribe {
        window_label: String,
        region: CoreLibraryRegion,
        ack: oneshot::Sender<()>,
    },
    RemoveWindow {
        window_label: String,
        ack: Option<oneshot::Sender<()>>,
    },
    AttachLibrary {
        handle: LibrarySchedulerHandle,
        ack: oneshot::Sender<()>,
    },
    DetachLibrary {
        ack: oneshot::Sender<()>,
    },
}

/// Cloneable handle to the single-owner [`SessionBridgeActor`].
#[derive(Clone, Debug)]
pub struct SessionBridgeHandle {
    cmd_tx: mpsc::UnboundedSender<BridgeCommand>,
}

impl SessionBridgeHandle {
    pub fn new(initial_scheduler: Option<LibrarySchedulerHandle>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let actor = SessionBridgeActor::new(cmd_rx, initial_scheduler);
        tokio::spawn(actor.run());
        Self { cmd_tx }
    }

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
            .send(BridgeCommand::Connect {
                window_label,
                sink,
                ack: ack_tx,
            })
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    pub async fn subscribe(&self, window_label: impl Into<String>, region: CoreLibraryRegion) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(BridgeCommand::Subscribe {
                window_label: window_label.into(),
                region,
                ack: ack_tx,
            })
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    pub async fn unsubscribe(&self, window_label: impl Into<String>, region: CoreLibraryRegion) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(BridgeCommand::Unsubscribe {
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
        let _ = self.cmd_tx.send(BridgeCommand::RemoveWindow {
            window_label: window_label.into(),
            ack: None,
        });
    }

    /// Awaited window cleanup for deterministic tests.
    pub async fn remove_window_and_wait(&self, window_label: impl Into<String>) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(BridgeCommand::RemoveWindow {
                window_label: window_label.into(),
                ack: Some(ack_tx),
            })
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Drops the actor's `LibrarySchedulerHandle` and inbound frame receiver while preserving
    /// every active window's channel and subscription set for seamless reattachment.
    pub async fn detach_library(&self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(BridgeCommand::DetachLibrary { ack: ack_tx })
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }

    /// Binds a new `LibrarySchedulerHandle`, registers all active window sessions, and replays
    /// their subscriptions so each window receives fresh initial `Snapshot` frames.
    pub async fn attach_library(&self, handle: LibrarySchedulerHandle) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(BridgeCommand::AttachLibrary {
                handle,
                ack: ack_tx,
            })
            .is_ok()
        {
            let _ = ack_rx.await;
        }
    }
}

struct WindowSession {
    session_id: SessionId,
    sink: FrameSink,
    subscriptions: HashSet<CoreLibraryRegion>,
}

struct AttachedScheduler {
    handle: LibrarySchedulerHandle,
    frame_tx: mpsc::UnboundedSender<(SessionId, Arc<CoreRegionFrame>)>,
    frame_rx: mpsc::UnboundedReceiver<(SessionId, Arc<CoreRegionFrame>)>,
}

impl AttachedScheduler {
    fn new(handle: LibrarySchedulerHandle) -> Self {
        let (frame_tx, frame_rx) = mpsc::unbounded_channel();
        Self {
            handle,
            frame_tx,
            frame_rx,
        }
    }
}

/// Single-owner window session bridge actor.
///
/// Owns all window sessions, pending subscriptions, scheduler handle, and zero-copy broadcast
/// cache exclusively by value via `&mut self` without any `Mutex` or `RwLock`.
struct SessionBridgeActor {
    cmd_rx: mpsc::UnboundedReceiver<BridgeCommand>,
    sessions: HashMap<String, WindowSession>,
    session_to_window: HashMap<SessionId, String>,
    next_session_seq: u64,
    scheduler: Option<AttachedScheduler>,
    last_converted: Option<(Arc<CoreRegionFrame>, SharedWireFrame)>,
}

impl SessionBridgeActor {
    fn new(
        cmd_rx: mpsc::UnboundedReceiver<BridgeCommand>,
        initial_scheduler: Option<LibrarySchedulerHandle>,
    ) -> Self {
        Self {
            cmd_rx,
            sessions: HashMap::new(),
            session_to_window: HashMap::new(),
            next_session_seq: 0,
            scheduler: initial_scheduler.map(AttachedScheduler::new),
            last_converted: None,
        }
    }

    async fn run(mut self) {
        loop {
            tokio::select! {
                maybe_cmd = self.cmd_rx.recv() => {
                    let Some(cmd) = maybe_cmd else {
                        break;
                    };
                    if self.handle_command(cmd) == ControlFlow::Break(()) {
                        break;
                    }
                }
                (session_id, core_frame) = recv_scheduler_frame(&mut self.scheduler) => {
                    self.forward_frame(session_id, core_frame);
                }
            }
        }
    }

    fn allocate_session_id(&mut self, window_label: &str) -> SessionId {
        self.next_session_seq = self.next_session_seq.wrapping_add(1);
        SessionId::new(format!("{window_label}#{}", self.next_session_seq))
    }

    fn handle_command(&mut self, command: BridgeCommand) -> ControlFlow<()> {
        match command {
            BridgeCommand::Connect {
                window_label,
                sink,
                ack,
            } => {
                if let Some(previous) = self.sessions.remove(&window_label) {
                    self.session_to_window.remove(&previous.session_id);
                    if let Some(attached) = &self.scheduler {
                        attached.handle.disconnect_session(previous.session_id);
                    }
                }

                let session_id = self.allocate_session_id(&window_label);
                if let Some(attached) = &self.scheduler {
                    attached
                        .handle
                        .connect_tagged_session(session_id.clone(), attached.frame_tx.clone());
                }
                self.session_to_window
                    .insert(session_id.clone(), window_label.clone());
                self.sessions.insert(
                    window_label,
                    WindowSession {
                        session_id,
                        sink,
                        subscriptions: HashSet::new(),
                    },
                );
                let _ = ack.send(());
            }
            BridgeCommand::Subscribe {
                window_label,
                region,
                ack,
            } => {
                if let Some(window) = self.sessions.get_mut(&window_label) {
                    window.subscriptions.insert(region.clone());
                    if let Some(attached) = &self.scheduler {
                        attached
                            .handle
                            .subscribe(window.session_id.clone(), region);
                    }
                }
                let _ = ack.send(());
            }
            BridgeCommand::Unsubscribe {
                window_label,
                region,
                ack,
            } => {
                if let Some(window) = self.sessions.get_mut(&window_label) {
                    window.subscriptions.remove(&region);
                    if let Some(attached) = &self.scheduler {
                        attached
                            .handle
                            .unsubscribe(window.session_id.clone(), region);
                    }
                }
                let _ = ack.send(());
            }
            BridgeCommand::RemoveWindow { window_label, ack } => {
                if let Some(removed) = self.sessions.remove(&window_label) {
                    self.session_to_window.remove(&removed.session_id);
                    if let Some(attached) = &self.scheduler {
                        attached.handle.disconnect_session(removed.session_id);
                    }
                    if self.sessions.is_empty() {
                        self.last_converted = None;
                    }
                }
                if let Some(ack) = ack {
                    let _ = ack.send(());
                }
            }
            BridgeCommand::DetachLibrary { ack } => {
                self.last_converted = None;
                if let Some(previous) = self.scheduler.take() {
                    for window in self.sessions.values() {
                        previous
                            .handle
                            .disconnect_session(window.session_id.clone());
                    }
                    drop(previous);
                }
                let _ = ack.send(());
            }
            BridgeCommand::AttachLibrary { handle, ack } => {
                self.last_converted = None;
                if let Some(previous) = self.scheduler.take() {
                    for window in self.sessions.values() {
                        previous
                            .handle
                            .disconnect_session(window.session_id.clone());
                    }
                    drop(previous);
                }

                let attached = AttachedScheduler::new(handle);
                self.session_to_window.clear();

                let mut labels: Vec<String> = self.sessions.keys().cloned().collect();
                labels.sort();
                for label in labels {
                    let new_session_id = self.allocate_session_id(&label);
                    if let Some(window) = self.sessions.get_mut(&label) {
                        window.session_id = new_session_id.clone();
                        self.session_to_window
                            .insert(new_session_id.clone(), label.clone());
                        attached
                            .handle
                            .connect_tagged_session(new_session_id.clone(), attached.frame_tx.clone());

                        let mut regions: Vec<CoreLibraryRegion> =
                            window.subscriptions.iter().cloned().collect();
                        regions.sort_by_key(region_sort_key);
                        for region in regions {
                            attached.handle.subscribe(new_session_id.clone(), region);
                        }
                    }
                }

                self.scheduler = Some(attached);
                let _ = ack.send(());
            }
        }
        ControlFlow::Continue(())
    }

    fn convert_or_reuse_wire_frame(&mut self, core_frame: &Arc<CoreRegionFrame>) -> SharedWireFrame {
        if let Some((cached_core, cached_wire)) = &self.last_converted
            && Arc::ptr_eq(cached_core, core_frame)
        {
            return cached_wire.clone();
        }
        let wire = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(core_frame)));
        self.last_converted = Some((Arc::clone(core_frame), wire.clone()));
        wire
    }

    fn forward_frame(&mut self, session_id: SessionId, core_frame: Arc<CoreRegionFrame>) {
        let Some(window_label) = self.session_to_window.get(&session_id).cloned() else {
            return;
        };
        let region = core_frame.region();
        let should_send = self
            .sessions
            .get(&window_label)
            .is_some_and(|w| w.session_id == session_id && w.subscriptions.contains(&region));
        if !should_send {
            return;
        }

        let shared = self.convert_or_reuse_wire_frame(&core_frame);
        let delivered = self
            .sessions
            .get(&window_label)
            .is_some_and(|w| w.sink.send(shared));

        if !delivered && let Some(dead) = self.sessions.remove(&window_label) {
            self.session_to_window.remove(&dead.session_id);
            if let Some(attached) = &self.scheduler {
                attached.handle.disconnect_session(dead.session_id);
            }
        }
    }
}

async fn recv_scheduler_frame(
    scheduler: &mut Option<AttachedScheduler>,
) -> (SessionId, Arc<CoreRegionFrame>) {
    match scheduler {
        Some(attached) => match attached.frame_rx.recv().await {
            Some(item) => item,
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

fn region_sort_key(region: &CoreLibraryRegion) -> (u8, uuid::Uuid) {
    match region {
        CoreLibraryRegion::TagTree => (0, uuid::Uuid::nil()),
        CoreLibraryRegion::Bookshelf => (1, uuid::Uuid::nil()),
        CoreLibraryRegion::ArchivedBooks => (2, uuid::Uuid::nil()),
        CoreLibraryRegion::BookshelfTagIndex => (3, uuid::Uuid::nil()),
        CoreLibraryRegion::BookDetail { book_id } => (4, book_id.as_uuid()),
        CoreLibraryRegion::BookBookmarks { book_id } => (5, book_id.as_uuid()),
        CoreLibraryRegion::BookHighlights { book_id } => (6, book_id.as_uuid()),
    }
}

#[cfg(test)]
mod tests {
    use shiro_core::application::library::{
        book::dto::{
            BookMetadataOutput, BookSyncState, BookmarkLocatorDto, EpubPointTargetDto,
            EpubRangeTargetDto, HighlightAppearanceDto, HighlightLocatorDto, HighlightStyleDto,
        },
        tag::dto::{BookTagOutput, TagDefinitionOutput, TagTreeNodeOutput},
    };
    use uuid::Uuid;

    use super::*;
    use crate::tag_value::TagValueType;

    #[test]
    fn wire_library_region_roundtrips_all_seven_variants_and_validates_book_id() {
        let bid = Uuid::now_v7();
        let bid_str = bid.to_string();

        let cases = vec![
            (
                WireLibraryRegion::Bookshelf,
                serde_json::json!({ "kind": "bookshelf" }),
                CoreLibraryRegion::Bookshelf,
            ),
            (
                WireLibraryRegion::ArchivedBooks,
                serde_json::json!({ "kind": "archived_books" }),
                CoreLibraryRegion::ArchivedBooks,
            ),
            (
                WireLibraryRegion::TagTree,
                serde_json::json!({ "kind": "tag_tree" }),
                CoreLibraryRegion::TagTree,
            ),
            (
                WireLibraryRegion::BookshelfTagIndex,
                serde_json::json!({ "kind": "bookshelf_tag_index" }),
                CoreLibraryRegion::BookshelfTagIndex,
            ),
            (
                WireLibraryRegion::BookDetail {
                    book_id: bid_str.clone(),
                },
                serde_json::json!({ "kind": "book_detail", "bookId": bid_str }),
                CoreLibraryRegion::BookDetail {
                    book_id: BookId::from_uuid(bid),
                },
            ),
            (
                WireLibraryRegion::BookBookmarks {
                    book_id: bid_str.clone(),
                },
                serde_json::json!({ "kind": "book_bookmarks", "bookId": bid_str }),
                CoreLibraryRegion::BookBookmarks {
                    book_id: BookId::from_uuid(bid),
                },
            ),
            (
                WireLibraryRegion::BookHighlights {
                    book_id: bid_str.clone(),
                },
                serde_json::json!({ "kind": "book_highlights", "bookId": bid_str }),
                CoreLibraryRegion::BookHighlights {
                    book_id: BookId::from_uuid(bid),
                },
            ),
        ];

        for (wire, expected_json, expected_core) in cases {
            assert_eq!(serde_json::to_value(&wire).unwrap(), expected_json);
            let parsed_wire: WireLibraryRegion = serde_json::from_value(expected_json).unwrap();
            assert_eq!(parsed_wire, wire);
            let core = CoreLibraryRegion::try_from(parsed_wire).unwrap();
            assert_eq!(core, expected_core);
            assert_eq!(WireLibraryRegion::from(&core), wire);
        }

        for bad in ["", "not-a-uuid", "../etc"] {
            let err = CoreLibraryRegion::try_from(WireLibraryRegion::BookDetail {
                book_id: bad.to_owned(),
            })
            .unwrap_err();
            assert_eq!(err, ErrorCode::BookInvalidId);
        }
    }

    #[test]
    fn shared_wire_frame_serializes_all_snapshots_and_keyed_diffs_matching_ts_contract() {
        let book_uuid = Uuid::now_v7();
        let book_id = BookId::from_uuid(book_uuid);
        let book_id_str = book_uuid.to_string();

        let summary = BookSummaryDto {
            id: book_id_str.clone(),
            title: "Cloud Book".to_owned(),
            file_hash: "a".repeat(64),
            book_type: "EPUB".to_owned(),
            file_size: 4096,
            sync_state: BookSyncState::CloudSynced,
            has_local_file: false,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            updated_at: "2026-01-02T00:00:00Z".to_owned(),
        };

        // 1. Bookshelf Snapshot + KeyedDiff (baseRev camelCase)
        let shelf_snap = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::Snapshot {
                rev: 1,
                payload: CoreRegionSnapshot::Bookshelf(vec![summary.clone()]),
            },
        )));
        let v = serde_json::to_value(&shelf_snap).unwrap();
        assert_eq!(v["frame"], "snapshot");
        assert_eq!(v["region"], serde_json::json!({ "kind": "bookshelf" }));
        assert_eq!(v["rev"], 1);
        assert_eq!(v["data"][0]["sync_state"], "cloud_synced");
        assert_eq!(v["data"][0]["has_local_file"], false);
        assert_eq!(v["data"][0]["file_size"], 4096);

        let shelf_diff = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::KeyedDiff {
                base_rev: 1,
                rev: 2,
                payload: CoreRegionKeyedDiff::Bookshelf {
                    upserts: vec![summary.clone()],
                    removed: vec!["old-id".to_owned()],
                },
            },
        )));
        let vd = serde_json::to_value(&shelf_diff).unwrap();
        assert_eq!(vd["frame"], "keyed_diff");
        assert_eq!(vd["baseRev"], 1);
        assert!(vd.get("base_rev").is_none());
        assert_eq!(vd["rev"], 2);
        assert_eq!(vd["upserts"][0]["id"], book_id_str);
        assert_eq!(vd["removed"], serde_json::json!(["old-id"]));

        // 2. ArchivedBooks Snapshot (flattened BookSummaryDto + archived_at)
        let archived_snap = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::Snapshot {
                rev: 3,
                payload: CoreRegionSnapshot::ArchivedBooks(vec![ArchivedBookDto {
                    book: summary,
                    archived_at: "2026-01-03T00:00:00Z".to_owned(),
                }]),
            },
        )));
        let va = serde_json::to_value(&archived_snap).unwrap();
        assert_eq!(va["data"][0]["id"], book_id_str);
        assert_eq!(va["data"][0]["archived_at"], "2026-01-03T00:00:00Z");

        // 3. TagTree Snapshot converts TagTreeNodeOutput -> TagTreeNodeDto with value_type
        let tag_snap = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::Snapshot {
                rev: 4,
                payload: CoreRegionSnapshot::TagTree(vec![TagTreeNodeOutput {
                    tag: TagDefinitionOutput {
                        id: "t-root".to_owned(),
                        name: "Volume".to_owned(),
                        parent_id: None,
                        color: "#112233".to_owned(),
                        allows_value: true,
                        value_regex: TagValueType::Number.default_regex().map(str::to_owned),
                        created_at: "2026-01-01T00:00:00Z".to_owned(),
                        updated_at: "2026-01-01T00:00:00Z".to_owned(),
                    },
                    children: vec![],
                }]),
            },
        )));
        let vt = serde_json::to_value(&tag_snap).unwrap();
        assert_eq!(vt["data"][0]["value_type"], "number");
        assert!(vt["data"][0].get("allows_value").is_none());

        // 4. BookshelfTagIndex Snapshot
        let idx_snap = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::Snapshot {
                rev: 5,
                payload: CoreRegionSnapshot::BookshelfTagIndex(vec![BookTagIndexEntryDto {
                    book_id: book_id_str.clone(),
                    tags: vec![BookTagOutput {
                        tag_id: "t-root".to_owned(),
                        value: Some("42".to_owned()),
                    }],
                }]),
            },
        )));
        let vi = serde_json::to_value(&idx_snap).unwrap();
        assert_eq!(vi["data"][0]["book_id"], book_id_str);
        assert_eq!(vi["data"][0]["tags"][0]["tag_id"], "t-root");
        assert_eq!(vi["data"][0]["tags"][0]["value"], "42");

        // 5. BookDetail Snapshot: Some(detail) and None -> null
        let detail_none = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::Snapshot {
                rev: 6,
                payload: CoreRegionSnapshot::BookDetail {
                    book_id: book_id.clone(),
                    data: None,
                },
            },
        )));
        let vdn = serde_json::to_value(&detail_none).unwrap();
        assert_eq!(
            vdn["region"],
            serde_json::json!({ "kind": "book_detail", "bookId": book_id_str })
        );
        assert!(vdn["data"].is_null());

        let detail_some = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::Snapshot {
                rev: 7,
                payload: CoreRegionSnapshot::BookDetail {
                    book_id: book_id.clone(),
                    data: Some(Box::new(BookDetailDto {
                        title: "Cloud Book".to_owned(),
                        file_hash: "a".repeat(64),
                        metadata: BookMetadataOutput {
                            book_id: book_id_str.clone(),
                            subtitle: None,
                            authors: vec!["Author".to_owned()],
                            publisher: None,
                            published_date: None,
                            language: None,
                            description: None,
                            identifier: None,
                            book_type: "EPUB".to_owned(),
                            file_size: 4096,
                            page_count: None,
                            created_at: "2026-01-01T00:00:00Z".to_owned(),
                            updated_at: "2026-01-01T00:00:00Z".to_owned(),
                        },
                        tags: vec![],
                        sync_state: BookSyncState::LocalOnly,
                        has_local_file: true,
                    })),
                },
            },
        )));
        let vds = serde_json::to_value(&detail_some).unwrap();
        assert_eq!(vds["data"]["title"], "Cloud Book");
        assert_eq!(vds["data"]["sync_state"], "local_only");
        assert_eq!(vds["data"]["has_local_file"], true);
        assert_eq!(vds["data"]["metadata"]["book_id"], book_id_str);

        // 6. BookBookmarks & BookHighlights KeyedDiff
        let bm_diff = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::KeyedDiff {
                base_rev: 2,
                rev: 3,
                payload: CoreRegionKeyedDiff::BookBookmarks {
                    book_id: book_id.clone(),
                    upserts: vec![BookmarkOutput {
                        id: "bm-1".to_owned(),
                        book_id: book_id_str.clone(),
                        locator: BookmarkLocatorDto::Epub {
                            spine_index: Some(0),
                            href: "EPUB/ch1.xhtml".to_owned(),
                            target: EpubPointTargetDto::UnitOffset { offset: 0.5 },
                        },
                        progression: Some(0.5),
                        label: Some("Halfway".to_owned()),
                        created_at: "2026-01-01T00:00:00Z".to_owned(),
                        updated_at: "2026-01-01T00:00:00Z".to_owned(),
                    }],
                    removed: vec![],
                },
            },
        )));
        let vbm = serde_json::to_value(&bm_diff).unwrap();
        assert_eq!(
            vbm["region"],
            serde_json::json!({ "kind": "book_bookmarks", "bookId": book_id_str })
        );
        assert_eq!(vbm["upserts"][0]["id"], "bm-1");

        let hl_diff = SharedWireFrame(Arc::new(WireLibraryRegionFrame::from_core(
            &CoreRegionFrame::KeyedDiff {
                base_rev: 4,
                rev: 5,
                payload: CoreRegionKeyedDiff::BookHighlights {
                    book_id,
                    upserts: vec![HighlightOutput {
                        id: "hl-1".to_owned(),
                        book_id: book_id_str.clone(),
                        locator: HighlightLocatorDto::Epub {
                            spine_index: Some(0),
                            href: "EPUB/ch1.xhtml".to_owned(),
                            target: EpubRangeTargetDto {
                                cfi: "epubcfi(/6/2!/4/2,/1:0,/1:5)".to_owned(),
                            },
                        },
                        progression: Some(0.2),
                        quote: "Hello".to_owned(),
                        appearance: HighlightAppearanceDto {
                            style: HighlightStyleDto::Highlight,
                            color: Some("#ffeb3b".to_owned()),
                        },
                        created_at: "2026-01-01T00:00:00Z".to_owned(),
                        updated_at: "2026-01-01T00:00:00Z".to_owned(),
                    }],
                    removed: vec!["hl-old".to_owned()],
                },
            },
        )));
        let vhl = serde_json::to_value(&hl_diff).unwrap();
        assert_eq!(
            vhl["region"],
            serde_json::json!({ "kind": "book_highlights", "bookId": book_id_str })
        );
        assert_eq!(vhl["upserts"][0]["quote"], "Hello");
        assert_eq!(vhl["removed"], serde_json::json!(["hl-old"]));
    }
}
