//! Tag color, compiled regex, immutable `TagValueRule` ADT (`VETO-1.1` / `Rule D-1(2)`),
//! and constrained `TagValue`.

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::DomainError;

/// Strict 7-byte `#RRGGBB` hexadecimal tag color.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TagColor(String);

impl TagColor {
    pub fn parse(raw: String) -> Result<Self, DomainError> { let _ = raw; todo!() }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for TagColor {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<TagColor> for String {
    fn from(value: TagColor) -> Self { value.0 }
}

/// Non-empty, bounded-complexity compiled regex for [`TagValueRule::RegexConstrained`].
/// Equality compares the source `pattern`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CompiledTagRegex {
    pattern: String,
    compiled: Regex,
}

impl CompiledTagRegex {
    pub fn compile(pattern: String) -> Result<Self, DomainError> { let _ = pattern; todo!() }
    pub fn pattern(&self) -> &str { &self.pattern }
    pub fn is_match(&self, input: &str) -> bool { self.compiled.is_match(input) }
}
impl PartialEq for CompiledTagRegex {
    fn eq(&self, other: &Self) -> bool { self.pattern == other.pattern }
}
impl Eq for CompiledTagRegex {}
impl TryFrom<String> for CompiledTagRegex {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::compile(value) }
}
impl From<CompiledTagRegex> for String {
    fn from(value: CompiledTagRegex) -> Self { value.pattern }
}

/// Closed ADT for immutable tag value rules (`Rule D-1(2)`, `VETO-1.1`).
/// Eliminates illegal `allows_value == false && value_regex.is_some()` states by construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "pattern", rename_all = "snake_case")]
pub enum TagValueRule {
    FlagOnly,
    FreeText,
    RegexConstrained(CompiledTagRegex),
}

impl TagValueRule {
    pub fn validate_value(&self, value: Option<&TagValue>) -> Result<(), DomainError> {
        match self {
            Self::FlagOnly => match value {
                None => Ok(()),
                Some(_) => Err(DomainError::TagRuleViolation),
            },
            Self::FreeText => { let _ = value; todo!() }
            Self::RegexConstrained(regex) => { let _ = (regex, value); todo!() }
        }
    }
}

/// Constrained non-empty, trimmed tag value without illegal control characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TagValue(String);

impl TagValue {
    pub fn parse(raw: String) -> Result<Self, DomainError> { let _ = raw; todo!() }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for TagValue {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<TagValue> for String {
    fn from(value: TagValue) -> Self { value.0 }
}
