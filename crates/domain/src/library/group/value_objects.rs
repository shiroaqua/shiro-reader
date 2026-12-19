//! Group aggregate value objects (`GroupId`, `GroupName`).

use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::library::validate_domain_name;
use crate::macros::define_uuid_id;

define_uuid_id!(GroupId);

/// Constrained group name: non-empty, trimmed, no control characters, no `/` or `\`,
/// and must not start with [`crate::library::RESERVED_TEMP_NAME_PREFIX`]. Permits ` (k)` split suffixes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GroupName(String);

impl GroupName {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        validate_domain_name(&raw, true, DomainError::InvalidGroupName)?;
        Ok(Self(raw))
    }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for GroupName {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<GroupName> for String {
    fn from(value: GroupName) -> Self { value.0 }
}
