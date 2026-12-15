//! Constrained domain name value objects (`Parse, Don't Validate`, `VETO-3.6`)
//! and canonical stem representation (`Rule G-7(2)`).

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::constants::RESERVED_TEMP_NAME_PREFIX;

fn validate_domain_name(
    raw: &str,
    reject_path_seps: bool,
    invalid_err: DomainError,
) -> Result<(), DomainError> {
    if raw.trim().starts_with(RESERVED_TEMP_NAME_PREFIX) {
        return Err(DomainError::ReservedNamePrefix);
    }
    if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
        return Err(invalid_err);
    }
    if reject_path_seps && raw.contains(['/', '\\']) {
        return Err(invalid_err);
    }
    Ok(())
}

/// Constrained book title: non-empty, trimmed, no control characters, and
/// must not start with [`RESERVED_TEMP_NAME_PREFIX`]. Permits ` (k)` split suffixes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookTitle(String);

impl BookTitle {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        validate_domain_name(&raw, false, DomainError::InvalidBookTitle)?;
        Ok(Self(raw))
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

/// Constrained tag name: non-empty, trimmed, no control characters, must not start with
/// [`RESERVED_TEMP_NAME_PREFIX`], and supports canonical ` (1)`, ` (2)` split suffixes (`§1.3.1`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TagName(String);

impl TagName {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        validate_domain_name(&raw, false, DomainError::InvalidTagName)?;
        Ok(Self(raw))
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
    pub fn parse_from_name(name: &str) -> Self {
        let literal = || Self {
            base: name.to_owned(),
            suffix: None,
        };
        let Some((prefix, digits)) = name
            .strip_suffix(')')
            .and_then(|without_rparen| without_rparen.rsplit_once(" ("))
        else {
            return literal();
        };

        let valid_canonical_decimal = !prefix.is_empty()
            && !digits.is_empty()
            && !digits.starts_with('0')
            && digits.bytes().all(|b| b.is_ascii_digit());
        if !valid_canonical_decimal {
            return literal();
        }

        match digits.parse::<NonZeroU64>() {
            Ok(nz) => Self {
                base: prefix.to_owned(),
                suffix: Some(nz),
            },
            Err(_overflow) => literal(),
        }
    }
    pub fn base(&self) -> &str { &self.base }
    pub const fn suffix(&self) -> Option<NonZeroU64> { self.suffix }
    pub fn format_with_suffix(&self, k: Option<NonZeroU64>) -> String {
        match k {
            None => self.base.clone(),
            Some(nz) => format!("{} ({})", self.base, nz.get()),
        }
    }
}
