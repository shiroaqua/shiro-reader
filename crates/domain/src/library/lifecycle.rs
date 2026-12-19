//! Library lifecycle value objects (`ArchiveState`).

use serde::{Deserialize, Serialize};

use crate::primitives::Timestamp;

/// Visibility archive state ADT (`Rule G-5(3)` / `Rule G-9`).
/// Makes archived/timestamp mismatches unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum ArchiveState {
    Active,
    Archived { archived_at: Timestamp },
}

impl ArchiveState {
    pub const fn is_archived(self) -> bool {
        matches!(self, Self::Archived { .. })
    }

    pub const fn archived_at(self) -> Option<Timestamp> {
        match self {
            Self::Active => None,
            Self::Archived { archived_at } => Some(archived_at),
        }
    }
}
