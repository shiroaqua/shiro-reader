//! Constrained user and device identity value objects (`Parse, Don't Validate`).

use serde::{Deserialize, Serialize};

use crate::DomainError;

/// Constrained account user name: non-empty, trimmed, no control characters, bounded length.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct UserName(String);

impl UserName {
    pub fn parse(raw: String) -> Result<Self, DomainError> { let _ = raw; todo!() }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for UserName {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<UserName> for String {
    fn from(value: UserName) -> Self { value.0 }
}

/// Constrained device model identifier: non-empty, trimmed, no control characters, bounded length.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DeviceModel(String);

impl DeviceModel {
    pub fn parse(raw: String) -> Result<Self, DomainError> { let _ = raw; todo!() }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for DeviceModel {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<DeviceModel> for String {
    fn from(value: DeviceModel) -> Self { value.0 }
}

/// Constrained user-facing device alias: non-empty, trimmed, no control characters, bounded length.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DeviceAlias(String);

impl DeviceAlias {
    pub fn parse(raw: String) -> Result<Self, DomainError> { let _ = raw; todo!() }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for DeviceAlias {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<DeviceAlias> for String {
    fn from(value: DeviceAlias) -> Self { value.0 }
}
