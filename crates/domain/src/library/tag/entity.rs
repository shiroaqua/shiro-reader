//! Pure `Tag` and `BookTag` entity snapshots.

use serde::{Deserialize, Serialize};

use super::value_objects::{TagColor, TagId, TagName, TagValue, TagValueRule};
use crate::library::book::BookId;
use crate::primitives::Timestamp;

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
