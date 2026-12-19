//! Bookmark annotation value objects (`BookmarkId`, `BookmarkLabel`).

use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::macros::{define_uuid_id, impl_string_value_object};

define_uuid_id!(BookmarkId);

/// Validated bookmark label text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct BookmarkLabel(String);

impl BookmarkLabel {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
            return Err(DomainError::InvalidAnnotation { kind: "bookmark_label" });
        }
        Ok(Self(raw))
    }
}
impl_string_value_object!(BookmarkLabel);
