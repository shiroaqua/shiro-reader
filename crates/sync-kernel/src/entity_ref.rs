//! Strongly-typed addressable entity reference used by sync adjudication and writeback planning.

use domain::{BookId, BookmarkId, GroupId, SpanId, TagId};
use serde::{Deserialize, Serialize};

/// Strongly-typed reference to any addressable domain entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum EntityRef {
    Book(BookId),
    Group(GroupId),
    Tag(TagId),
    Bookmark(BookmarkId),
    Span(SpanId),
}
