//! 8 reactive `RegionStore` definitions (`§1.4.4`: 5 `KeyedDiff` + 3 `Snapshot`) and client notification events.

use serde::{Deserialize, Serialize};
use shiro_domain::{BookId, BookmarkId, NonEmptyVec, SpanId, TagId};
use shiro_protocol::DeviceBookProgressDto;
use shiro_sync_kernel::Footprint;

use crate::db::{
    BookDetailView, BookSpanItemView, BookTagBindingView, BookmarkItemView, BookshelfCardView,
    ConflictInboxItemView, GroupTreeNodeView, TagTreeNodeView,
};

#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegionSubscriptionId(u64);

impl RegionSubscriptionId {
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

/// §1.4.4: 8 `RegionStore`s (5 `KeyedDiff` + 3 `Snapshot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "region", content = "book_id", rename_all = "snake_case")]
pub enum RegionKind {
    // 5 KeyedDiff regions
    Bookshelf,
    ArchivedBooks,
    BookTagIndex,
    Bookmarks(BookId),
    BookSpans(BookId),
    // 3 Snapshot regions
    GroupTree,
    TagTree,
    BookDetail(BookId),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum RegionSnapshotPayload {
    Bookshelf(Vec<BookshelfCardView>),
    ArchivedBooks(Vec<BookshelfCardView>),
    BookTagIndex(Vec<BookTagBindingView>),
    Bookmarks { book_id: BookId, items: Vec<BookmarkItemView> },
    BookSpans { book_id: BookId, items: Vec<BookSpanItemView> },
    GroupTree(Vec<GroupTreeNodeView>),
    TagTree(Vec<TagTreeNodeView>),
    BookDetail { book_id: BookId, detail: Option<Box<BookDetailView>> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "diff", rename_all = "snake_case")]
pub enum RegionBatchDiffPayload {
    Bookshelf { upserted: Vec<BookshelfCardView>, removed: Vec<BookId> },
    ArchivedBooks { upserted: Vec<BookshelfCardView>, removed: Vec<BookId> },
    BookTagIndex { upserted: Vec<BookTagBindingView>, removed: Vec<(BookId, TagId)> },
    Bookmarks { book_id: BookId, upserted: Vec<BookmarkItemView>, removed: Vec<BookmarkId> },
    BookSpans { book_id: BookId, upserted: Vec<BookSpanItemView>, removed: Vec<SpanId> },
    ReplaceSnapshot(RegionSnapshotPayload),
}

/// Atomic initial snapshot (exempt from `UI_DIFF_COALESCE_WINDOW`) vs. coalesced incremental diffs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", content = "payload", rename_all = "snake_case")]
pub enum RegionFrame {
    InitialSnapshot(RegionSnapshotPayload),
    CoalescedBatchDiff(RegionBatchDiffPayload),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossDeviceProgressPrompt {
    pub book_id: BookId,
    pub newer_remote_devices: NonEmptyVec<DeviceBookProgressDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
pub enum ClientNotificationEvent {
    ConflictInboxUpdated(Vec<ConflictInboxItemView>),
    CrossDeviceProgress(CrossDeviceProgressPrompt),
    CasTransferProgress { total_pending: usize, completed: usize },
}

/// Pure mapping from a sync/write [`Footprint`] to the affected [`RegionKind`] entries.
#[must_use]
pub fn map_footprint_to_regions(footprint: &Footprint) -> Vec<RegionKind> {
    let _ = footprint;
    todo!()
}
