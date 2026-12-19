//! Pure `Book` and `BookMetadata` entity snapshots.

use serde::{Deserialize, Serialize};

use super::metadata::{
    BookAuthor, BookDescription, BookIdentifier, BookLanguage, BookPublisher, BookSubtitle,
};
use super::published_date::BookPublishedDate;
use super::value_objects::{BookId, BookTitle, BookType, FileSize, PageCount};
use crate::library::group::GroupId;
use crate::library::lifecycle::ArchiveState;
use crate::primitives::{ContentHash, Timestamp};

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
