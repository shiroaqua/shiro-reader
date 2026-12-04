use derive_more::{AsRef, Display, From, Into};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::errors::GroupDomainError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupStatus {
    Active,
    Archived {
        archived_at: Timestamp,
        archived_root_group_id: Option<GroupId>,
    },
}

impl GroupStatus {
    pub const fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, From, AsRef, Into, Serialize, Deserialize)]
pub struct GroupId(Uuid);

impl GroupId {
    pub const fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    pub const fn as_uuid(&self) -> Uuid {
        self.0
    }

    pub const fn into_inner(self) -> Uuid {
        self.0
    }

    pub fn parse(value: impl AsRef<str>) -> Result<Self, GroupDomainError> {
        Uuid::parse_str(value.as_ref())
            .map(Self)
            .map_err(|_| GroupDomainError::InvalidId)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, AsRef, Into)]
pub struct GroupName(String);

impl GroupName {
    pub fn parse(value: impl AsRef<str> + Into<String>) -> Result<Self, GroupDomainError> {
        let raw = value.as_ref();
        if raw.is_empty() {
            return Err(GroupDomainError::MissingName);
        }
        if raw.trim() != raw || raw.chars().any(char::is_control) || raw.contains(['\\', '/']) {
            return Err(GroupDomainError::InvalidNameFormat);
        }
        Ok(Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}
