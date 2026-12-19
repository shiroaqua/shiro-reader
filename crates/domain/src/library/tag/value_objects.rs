//! Tag aggregate value objects: `TagId`, `TagName`, `TagColor`, `CompiledTagRegex`,
//! immutable `TagValueRule` ADT (`Rule D-1(2)`), and constrained `TagValue`.

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::library::validate_domain_name;
use crate::macros::define_uuid_id;

const MAX_TAG_REGEX_LEN: usize = 1024;
const TAG_REGEX_SIZE_LIMIT_BYTES: usize = 64 * 1024;
const TAG_REGEX_DFA_SIZE_LIMIT_BYTES: usize = 64 * 1024;

define_uuid_id!(TagId);

/// Constrained tag name: non-empty, trimmed, no control characters, must not start with
/// [`crate::library::RESERVED_TEMP_NAME_PREFIX`], and supports canonical ` (1)`, ` (2)` split suffixes (`§1.3.1`).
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

/// Strict 7-byte `#RRGGBB` hexadecimal tag color.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TagColor(String);

impl TagColor {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let Some(hex) = raw.strip_prefix('#') else {
            return Err(DomainError::InvalidTagColor);
        };
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(DomainError::InvalidTagColor);
        }
        Ok(Self(raw))
    }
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
    pub fn compile(pattern: String) -> Result<Self, DomainError> {
        if pattern.is_empty() || pattern.len() > MAX_TAG_REGEX_LEN {
            return Err(DomainError::InvalidTagRegex(format!(
                "pattern length {} out of bounds 1..={MAX_TAG_REGEX_LEN}",
                pattern.len()
            )));
        }
        let compiled = RegexBuilder::new(&pattern)
            .size_limit(TAG_REGEX_SIZE_LIMIT_BYTES)
            .dfa_size_limit(TAG_REGEX_DFA_SIZE_LIMIT_BYTES)
            .build()
            .map_err(|err| DomainError::InvalidTagRegex(err.to_string()))?;
        Ok(Self { pattern, compiled })
    }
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

/// Closed ADT for immutable tag value rules (`Rule D-1(2)`).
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
            Self::FreeText => match value {
                Some(_) => Ok(()),
                None => Err(DomainError::TagRuleViolation),
            },
            Self::RegexConstrained(regex) => match value {
                Some(tag_value) if regex.is_match(tag_value.as_str()) => Ok(()),
                Some(_) | None => Err(DomainError::TagRuleViolation),
            },
        }
    }
}

/// Constrained non-empty, trimmed tag value without illegal control characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TagValue(String);

impl TagValue {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
            return Err(DomainError::InvalidTagValue);
        }
        Ok(Self(raw))
    }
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

#[cfg(test)]
mod tests {
    use super::{CompiledTagRegex, MAX_TAG_REGEX_LEN, TagColor, TagValue, TagValueRule};
    use crate::DomainError;

    #[test]
    fn tag_color_accepts_strict_rrggbb_and_rejects_malformed() -> Result<(), DomainError> {
        let upper = TagColor::parse("#1A2B3C".to_owned())?;
        assert_eq!(upper.as_str(), "#1A2B3C");
        let lower = TagColor::parse("#00ff99".to_owned())?;
        assert_eq!(lower.into_inner(), "#00ff99");

        for bad in ["1A2B3C", "#123", "#1A2B3CFF", "#1A2B3G", " #1A2B3C", "", "#1A2B3é"] {
            assert_eq!(TagColor::parse(bad.to_owned()), Err(DomainError::InvalidTagColor));
        }
        Ok(())
    }

    #[test]
    fn compiled_tag_regex_enforces_bounds_and_syntax() -> Result<(), DomainError> {
        for bad in [String::new(), "a".repeat(MAX_TAG_REGEX_LEN + 1), "[unclosed".to_owned(), "a{1000}{1000}".to_owned()] {
            assert!(matches!(CompiledTagRegex::compile(bad), Err(DomainError::InvalidTagRegex(_))));
        }

        let re_a = CompiledTagRegex::compile(r"^\d{4}$".to_owned())?;
        let re_b = CompiledTagRegex::compile(r"^\d{4}$".to_owned())?;
        assert_eq!(re_a, re_b);
        assert_eq!(re_a.pattern(), r"^\d{4}$");
        assert!(re_a.is_match("2025"));
        assert!(!re_a.is_match("2025a"));
        Ok(())
    }

    #[test]
    fn tag_value_and_three_state_rule_validation() -> Result<(), DomainError> {
        let year = TagValue::parse("2025".to_owned())?;
        let text = TagValue::parse("in progress".to_owned())?;
        assert_eq!(year.as_str(), "2025");
        assert_eq!(text.as_str(), "in progress");

        for bad in ["", "   ", " 2025", "2025 ", "\u{00A0}2025", "a\x00b", "a\nb"] {
            assert_eq!(TagValue::parse(bad.to_owned()), Err(DomainError::InvalidTagValue));
        }

        assert_eq!(TagValueRule::FlagOnly.validate_value(None), Ok(()));
        assert_eq!(TagValueRule::FlagOnly.validate_value(Some(&year)), Err(DomainError::TagRuleViolation));

        assert_eq!(TagValueRule::FreeText.validate_value(None), Err(DomainError::TagRuleViolation));
        assert_eq!(TagValueRule::FreeText.validate_value(Some(&text)), Ok(()));

        let rule = TagValueRule::RegexConstrained(CompiledTagRegex::compile(r"^\d{4}$".to_owned())?);
        assert_eq!(rule.validate_value(Some(&year)), Ok(()));
        assert_eq!(rule.validate_value(Some(&text)), Err(DomainError::TagRuleViolation));
        assert_eq!(rule.validate_value(None), Err(DomainError::TagRuleViolation));
        Ok(())
    }
}
