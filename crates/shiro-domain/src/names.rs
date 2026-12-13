//! Constrained domain name value objects (`Parse, Don't Validate`, `VETO-3.6`)
//! and canonical stem representation (`Rule G-7(2)`).

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::{DomainError, RESERVED_TEMP_NAME_PREFIX};

/// Constrained book title: non-empty, trimmed, no control characters, and
/// must not start with [`RESERVED_TEMP_NAME_PREFIX`]. Permits ` (k)` split suffixes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookTitle(String);

impl BookTitle {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.starts_with(RESERVED_TEMP_NAME_PREFIX) {
            return Err(DomainError::ReservedNamePrefix);
        }
        todo!()
    }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for BookTitle {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<BookTitle> for String {
    fn from(value: BookTitle) -> Self { value.0 }
}

/// Constrained group name: non-empty, trimmed, no control characters, no `/` or `\`,
/// and must not start with [`RESERVED_TEMP_NAME_PREFIX`]. Permits ` (k)` split suffixes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GroupName(String);

impl GroupName {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.starts_with(RESERVED_TEMP_NAME_PREFIX) {
            return Err(DomainError::ReservedNamePrefix);
        }
        todo!()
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

/// Constrained tag name: non-empty, trimmed, no control characters, must not start with
/// [`RESERVED_TEMP_NAME_PREFIX`], and supports canonical ` (1)`, ` (2)` split suffixes (`§1.3.1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TagName(String);

impl TagName {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.starts_with(RESERVED_TEMP_NAME_PREFIX) {
            return Err(DomainError::ReservedNamePrefix);
        }
        todo!()
    }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for TagName {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<TagName> for String {
    fn from(value: TagName) -> Self { value.0 }
}

/// Canonical stem parsed per `Rule G-7(2)`: strips a rightmost `" (<m>)"` suffix only when
/// `<m>` is a canonical decimal integer without leading zeros in `1..=u64::MAX`.
/// Zero, leading zeros, or overflow are treated as literal `(s, None)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CanonicalStem {
    base: String,
    suffix: Option<NonZeroU64>,
}

impl CanonicalStem {
    pub fn parse_from_name(name: &str) -> Self { let _ = name; todo!() }
    pub fn base(&self) -> &str { &self.base }
    pub const fn suffix(&self) -> Option<NonZeroU64> { self.suffix }
    pub fn format_with_suffix(&self, k: Option<NonZeroU64>) -> String { let _ = k; todo!() }
}
