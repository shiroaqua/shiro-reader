//! Pure `Group` entity snapshot.

use serde::{Deserialize, Serialize};

use super::value_objects::{GroupId, GroupName};
use crate::library::lifecycle::ArchiveState;
use crate::primitives::Timestamp;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSnapshot {
    pub id: GroupId,
    pub parent_id: Option<GroupId>,
    pub name: GroupName,
    pub archive_state: ArchiveState,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
