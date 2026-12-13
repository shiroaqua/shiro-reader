//! Sync state ADTs for attribute HLC watermarks, deletion clear scopes, and
//! entity tombstones.
//!
//! Defined in `L2: shiro-protocol::sync_state` and re-exported verbatim by
//! `L3: shiro-sync-kernel` so wire checkpoint payloads (`SnapshotChunkPayload`)
//! and isomorphic sync kernel adjudication share identical strongly typed
//! definitions without circular dependencies.

use serde::{Deserialize, Serialize};
use shiro_domain::{
    AnnotationId, ArchiveState, BookId, BookmarkId, GroupId, GroupName, SpanId, TagId, Timestamp,
};

use crate::Hlc;

/// Composite attribute HLC watermark key covering all 24 mutable and creation
/// attributes across books, metadata, groups, tags, book-tag bindings, and
/// reading annotations.
///
/// Aligns with Rule G-8(2), Rule D-11(1), Rule D-12(2), and the 14-family
/// domain adjudication rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "attr", content = "key", rename_all = "snake_case")]
pub enum AttrKey {
    // Book & Metadata (11)
    BookCreate(BookId),
    BookTitle(BookId),
    BookGroup(BookId),
    BookArchive(BookId),
    BookSubtitle(BookId),
    BookAuthors(BookId),
    BookPublisher(BookId),
    BookPublishedDate(BookId),
    BookLanguage(BookId),
    BookDescription(BookId),
    BookIdentifier(BookId),
    // Group Tree (4) - Rule G-8(2): NEVER cleared on DeleteGroup
    GroupCreate(GroupId),
    GroupName(GroupId),
    GroupParent(GroupId),
    GroupArchive(GroupId),
    // Tag Tree & Binding (5)
    TagCreate(TagId),
    TagName(TagId),
    TagParent(TagId),
    TagColor(TagId),
    /// Rule D-12(2): Persistent shared bind/unbind watermark retained inside
    /// its owning `BookSlice`; never cleared on `DeleteTag`.
    BookTagVal {
        book_id: BookId,
        tag_id: TagId,
    },
    // Annotations (4)
    BookmarkCreate {
        book_id: BookId,
        bookmark_id: BookmarkId,
    },
    BookmarkLabel {
        book_id: BookId,
        bookmark_id: BookmarkId,
    },
    SpanCreate {
        book_id: BookId,
        span_id: SpanId,
    },
    SpanAppearance {
        book_id: BookId,
        span_id: SpanId,
    },
}

/// Scopes whose `attr_hlc` watermarks may be cleared upon entity deletion.
///
/// Deliberately omits any `Group` variant to enforce Rule G-8(2) at compile
/// time (deleting a group must never clear group attribute watermarks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttrClearScope {
    /// `DeleteBook(B)`: clears all entity, annotation, and tag-binding
    /// attribute watermarks inside `BookSlice(B)`.
    BookSlice(BookId),
    /// `DeleteTag(T)`: clears only `(Tag(T), *)` while preserving persistent
    /// `BookTagVal` watermarks inside each `BookSlice`.
    TagOwnAttrs(TagId),
    /// `DeleteBookmark` / `DeleteBookSpan`: clears `(Ann(B, id), *)`.
    Annotation {
        book_id: BookId,
        annotation_id: AnnotationId,
    },
}

/// Rule G-8(2): Rich group tombstone payload synced natively via Prefix
/// Checkpoint `S_K` and client/server `tombstones` tables to support
/// deterministic ancestor-chain group resurrection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichGroupTombstone {
    pub group_id: GroupId,
    pub deleted_hlc: Hlc,
    pub last_name: GroupName,
    pub last_parent_id: Option<GroupId>,
    pub last_created_at: Timestamp,
    pub last_updated_at: Timestamp,
    pub last_archive_state: ArchiveState,
}

/// Rule D-12(1): Tag tombstone payload carrying `last_parent_id` for
/// ancestor-chain cycle-prevention backtracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagTombstone {
    pub tag_id: TagId,
    pub deleted_hlc: Hlc,
    pub last_parent_id: Option<TagId>,
}

/// Closed entity tombstone ADT (`VETO-1.1`): each variant carries only the
/// exact payload valid for its entity class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum Tombstone {
    Book {
        book_id: BookId,
        deleted_hlc: Hlc,
    },
    RichGroup(RichGroupTombstone),
    Tag(TagTombstone),
    Annotation {
        book_id: BookId,
        annotation_id: AnnotationId,
        deleted_hlc: Hlc,
    },
}
