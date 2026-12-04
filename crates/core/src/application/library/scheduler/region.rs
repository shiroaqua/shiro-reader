use derive_more::{AsRef, Display, From, Into};
use uuid::Uuid;

use crate::{
    application::library::{
        book::dto::{
            ArchivedBookDto, BookDetailDto, BookSummaryDto, BookmarkOutput, HighlightOutput,
        },
        tag::dto::{BookTagIndexEntryDto, TagTreeNodeOutput},
    },
    domain::library::book::value_objects::BookId,
};

/// Identifier of an attached reactive subscription session (e.g., a window label or test client).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Display, From, AsRef, Into)]
pub struct SessionId(String);

impl SessionId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SessionId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<&String> for SessionId {
    fn from(value: &String) -> Self {
        Self(value.clone())
    }
}

/// Strongly-typed library subscription region.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LibraryRegion {
    Bookshelf,
    ArchivedBooks,
    TagTree,
    BookshelfTagIndex,
    BookDetail { book_id: BookId },
    BookBookmarks { book_id: BookId },
    BookHighlights { book_id: BookId },
}

impl LibraryRegion {
    pub(crate) fn sort_key(&self) -> (u8, Uuid) {
        match self {
            Self::TagTree => (0, Uuid::nil()),
            Self::Bookshelf => (1, Uuid::nil()),
            Self::ArchivedBooks => (2, Uuid::nil()),
            Self::BookshelfTagIndex => (3, Uuid::nil()),
            Self::BookDetail { book_id } => (4, book_id.as_uuid()),
            Self::BookBookmarks { book_id } => (5, book_id.as_uuid()),
            Self::BookHighlights { book_id } => (6, book_id.as_uuid()),
        }
    }
}

/// Typed snapshot payload covering all 7 `LibraryRegion` variants.
#[derive(Debug, Clone, PartialEq)]
pub enum CoreRegionSnapshot {
    Bookshelf(Vec<BookSummaryDto>),
    ArchivedBooks(Vec<ArchivedBookDto>),
    TagTree(Vec<TagTreeNodeOutput>),
    BookshelfTagIndex(Vec<BookTagIndexEntryDto>),
    BookDetail {
        book_id: BookId,
        data: Option<Box<BookDetailDto>>,
    },
    BookBookmarks {
        book_id: BookId,
        data: Vec<BookmarkOutput>,
    },
    BookHighlights {
        book_id: BookId,
        data: Vec<HighlightOutput>,
    },
}

impl CoreRegionSnapshot {
    pub fn region(&self) -> LibraryRegion {
        match self {
            Self::Bookshelf(_) => LibraryRegion::Bookshelf,
            Self::ArchivedBooks(_) => LibraryRegion::ArchivedBooks,
            Self::TagTree(_) => LibraryRegion::TagTree,
            Self::BookshelfTagIndex(_) => LibraryRegion::BookshelfTagIndex,
            Self::BookDetail { book_id, .. } => LibraryRegion::BookDetail {
                book_id: book_id.clone(),
            },
            Self::BookBookmarks { book_id, .. } => LibraryRegion::BookBookmarks {
                book_id: book_id.clone(),
            },
            Self::BookHighlights { book_id, .. } => LibraryRegion::BookHighlights {
                book_id: book_id.clone(),
            },
        }
    }
}

/// Typed keyed-diff payload covering the 5 flat keyed-collection `LibraryRegion` variants.
#[derive(Debug, Clone, PartialEq)]
pub enum CoreRegionKeyedDiff {
    Bookshelf {
        upserts: Vec<BookSummaryDto>,
        removed: Vec<String>,
    },
    ArchivedBooks {
        upserts: Vec<ArchivedBookDto>,
        removed: Vec<String>,
    },
    BookshelfTagIndex {
        upserts: Vec<BookTagIndexEntryDto>,
        removed: Vec<String>,
    },
    BookBookmarks {
        book_id: BookId,
        upserts: Vec<BookmarkOutput>,
        removed: Vec<String>,
    },
    BookHighlights {
        book_id: BookId,
        upserts: Vec<HighlightOutput>,
        removed: Vec<String>,
    },
}

impl CoreRegionKeyedDiff {
    pub fn region(&self) -> LibraryRegion {
        match self {
            Self::Bookshelf { .. } => LibraryRegion::Bookshelf,
            Self::ArchivedBooks { .. } => LibraryRegion::ArchivedBooks,
            Self::BookshelfTagIndex { .. } => LibraryRegion::BookshelfTagIndex,
            Self::BookBookmarks { book_id, .. } => LibraryRegion::BookBookmarks {
                book_id: book_id.clone(),
            },
            Self::BookHighlights { book_id, .. } => LibraryRegion::BookHighlights {
                book_id: book_id.clone(),
            },
        }
    }
}

/// Outbound reactive frame produced by `SchedulerActor` and shared via `Arc<CoreRegionFrame>`.
#[derive(Debug, Clone, PartialEq)]
pub enum CoreRegionFrame {
    Snapshot {
        rev: u64,
        payload: CoreRegionSnapshot,
    },
    KeyedDiff {
        base_rev: u64,
        rev: u64,
        payload: CoreRegionKeyedDiff,
    },
}

impl CoreRegionFrame {
    pub fn region(&self) -> LibraryRegion {
        match self {
            Self::Snapshot { payload, .. } => payload.region(),
            Self::KeyedDiff { payload, .. } => payload.region(),
        }
    }

    pub const fn rev(&self) -> u64 {
        match self {
            Self::Snapshot { rev, .. } | Self::KeyedDiff { rev, .. } => *rev,
        }
    }

    pub const fn base_rev(&self) -> Option<u64> {
        match self {
            Self::Snapshot { .. } => None,
            Self::KeyedDiff { base_rev, .. } => Some(*base_rev),
        }
    }

    pub const fn is_snapshot(&self) -> bool {
        matches!(self, Self::Snapshot { .. })
    }

    pub const fn is_keyed_diff(&self) -> bool {
        matches!(self, Self::KeyedDiff { .. })
    }
}

/// Point-in-time scheduler state snapshot for observability and deterministic testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerDiagnostics {
    pub active_sessions: usize,
    pub subscribed_regions: usize,
    pub cached_regions: usize,
    pub dirty_regions: usize,
    pub projection_queries: u64,
}
