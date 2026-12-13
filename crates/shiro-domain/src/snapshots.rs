//! Pure business entity snapshots (`L1: shiro-domain::snapshots`).
//!
//! Strictly free of logical clock watermarks, ORM macros, and redundant archive-root fields.

use serde::{Deserialize, Serialize};

use crate::{
    ArchiveState, BookAuthor, BookDescription, BookId, BookIdentifier, BookLanguage,
    BookProgression, BookPublishedDate, BookPublisher, BookSubtitle, BookTitle, BookType,
    BookmarkId, BookmarkLabel, BookmarkLocator, ContentHash, FileSize, GroupId, GroupName,
    HighlightAppearance, HighlightLocator, PageCount, SectionKey, SpanId, SpanQuote, TagColor,
    TagId, TagName, TagValue, TagValueRule, Timestamp,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookSnapshot {
    pub id: BookId,
    pub group_id: Option<GroupId>,
    pub file_hash: ContentHash,
    pub book_type: BookType,
    pub file_size: FileSize,
    pub page_count: PageCount,
    pub title: BookTitle,
    pub archive_state: ArchiveState,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookMetadataSnapshot {
    pub subtitle: Option<BookSubtitle>,
    pub authors: Vec<BookAuthor>,
    pub publisher: Option<BookPublisher>,
    pub published_date: Option<BookPublishedDate>,
    pub language: Option<BookLanguage>,
    pub description: Option<BookDescription>,
    pub identifier: Option<BookIdentifier>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSnapshot {
    pub id: GroupId,
    pub parent_id: Option<GroupId>,
    pub name: GroupName,
    pub archive_state: ArchiveState,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagSnapshot {
    pub id: TagId,
    pub parent_id: Option<TagId>,
    pub name: TagName,
    pub color: TagColor,
    pub value_rule: TagValueRule,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookTagSnapshot {
    pub book_id: BookId,
    pub tag_id: TagId,
    pub value: Option<TagValue>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookmarkSnapshot {
    pub id: BookmarkId,
    pub book_id: BookId,
    pub locator: BookmarkLocator,
    pub progression: Option<BookProgression>,
    pub label: Option<BookmarkLabel>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookSpanSnapshot {
    pub id: SpanId,
    pub book_id: BookId,
    pub locator: HighlightLocator,
    pub progression: Option<BookProgression>,
    pub quote: SpanQuote,
    pub appearance: HighlightAppearance,
    pub section_keys: Vec<SectionKey>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
