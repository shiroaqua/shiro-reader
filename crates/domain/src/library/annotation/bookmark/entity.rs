//! Pure `Bookmark` entity snapshot.

use serde::{Deserialize, Serialize};

use super::value_objects::{BookmarkId, BookmarkLabel};
use crate::library::book::BookId;
use crate::primitives::Timestamp;
use crate::reading::{BookProgression, BookmarkLocator};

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
