use std::sync::LazyLock;

use derive_more::{AsRef, Display, Into};
use jiff::Timestamp;
use regex::Regex;
use uuid::Uuid;

use super::errors::TagDomainError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookTagStatus {
    Active,
    Archived { archived_at: Timestamp },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, AsRef, Into)]
pub struct TagId(Uuid);

impl TagId {
    pub const fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    pub const fn as_uuid(&self) -> Uuid {
        self.0
    }

    pub const fn into_inner(self) -> Uuid {
        self.0
    }

    pub fn parse(value: impl AsRef<str>) -> Result<Self, TagDomainError> {
        Uuid::parse_str(value.as_ref())
            .map(Self)
            .map_err(|_| TagDomainError::InvalidId)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, AsRef, Into)]
pub struct TagName(String);

impl TagName {
    pub fn parse(value: impl AsRef<str> + Into<String>) -> Result<Self, TagDomainError> {
        static NAME_REGEX: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\A[\p{L}\p{N}.]+\z").expect("valid tag name regex"));

        let raw = value.as_ref();
        if raw.is_empty() {
            return Err(TagDomainError::MissingName);
        }
        // 不修剪空白；除用于翻译 key 分段的点号外，符号、标点和空白均不允许。
        if !NAME_REGEX.is_match(raw) {
            return Err(TagDomainError::InvalidNameFormat);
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

#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, AsRef, Into)]
pub struct TagColor(String);

impl TagColor {
    pub fn parse(value: impl AsRef<str> + Into<String>) -> Result<Self, TagDomainError> {
        let raw = value.as_ref();
        let bytes = raw.as_bytes();
        if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit) {
            return Err(TagDomainError::InvalidColor);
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

const DATE_VALUE_REGEX: &str = "^[0-9]{4}-[0-9]{2}-[0-9]{2}$";
const ISSN_ISBN_VALUE_REGEX: &str =
    "^(?:97[89](-?[0-9]){10}|([0-9]-?){9}[0-9Xx]|[0-9]{4}-?[0-9]{3}[0-9Xx])$";

fn is_proleptic_gregorian_date(value: &str) -> bool {
    let Some((year_str, rest)) = value.split_once('-') else {
        return false;
    };
    let Some((month_str, day_str)) = rest.split_once('-') else {
        return false;
    };
    if year_str.len() != 4 || month_str.len() != 2 || day_str.len() != 2 {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        year_str.parse::<u32>(),
        month_str.parse::<u32>(),
        day_str.parse::<u32>(),
    ) else {
        return false;
    };

    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let is_leap =
                (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
            if is_leap { 29 } else { 28 }
        }
        _ => return false,
    };

    (1..=max_day).contains(&day)
}

fn is_valid_issn_isbn(value: &str) -> bool {
    let normalized: Vec<u8> = value
        .bytes()
        .filter(|&b| b != b'-')
        .map(|b| b.to_ascii_uppercase())
        .collect();

    if normalized.len() == 13
        && (normalized.starts_with(b"978") || normalized.starts_with(b"979"))
        && normalized.iter().all(u8::is_ascii_digit)
    {
        let sum: u32 = normalized[..12]
            .iter()
            .enumerate()
            .map(|(i, &b)| u32::from(b - b'0') * if i.is_multiple_of(2) { 1 } else { 3 })
            .sum();
        let expected = (10 - (sum % 10)) % 10;
        return expected == u32::from(normalized[12] - b'0');
    }

    if normalized.len() == 10
        && normalized[..9].iter().all(u8::is_ascii_digit)
        && (normalized[9].is_ascii_digit() || normalized[9] == b'X')
    {
        let sum: u32 = normalized
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                let digit = if b == b'X' { 10 } else { u32::from(b - b'0') };
                digit * (10 - i as u32)
            })
            .sum();
        return sum.is_multiple_of(11);
    }

    if normalized.len() == 8
        && normalized[..7].iter().all(u8::is_ascii_digit)
        && (normalized[7].is_ascii_digit() || normalized[7] == b'X')
    {
        let sum: u32 = normalized[..7]
            .iter()
            .enumerate()
            .map(|(i, &b)| u32::from(b - b'0') * (8 - i as u32))
            .sum();
        let expected = (11 - (sum % 11)) % 11;
        let actual = if normalized[7] == b'X' {
            10
        } else {
            u32::from(normalized[7] - b'0')
        };
        return expected == actual;
    }

    false
}

#[derive(Debug, Clone)]
pub struct TagValueRule {
    allows_value: bool,
    value_regex: Option<String>,
    compiled_regex: Option<Regex>,
}

impl PartialEq for TagValueRule {
    fn eq(&self, other: &Self) -> bool {
        self.allows_value == other.allows_value && self.value_regex == other.value_regex
    }
}

impl Eq for TagValueRule {}

impl TagValueRule {
    pub fn new(allows_value: bool, value_regex: Option<String>) -> Result<Self, TagDomainError> {
        if !allows_value && value_regex.is_some() {
            return Err(TagDomainError::ValueRegexNotAllowed);
        }

        let value_regex = value_regex.filter(|pattern| !pattern.is_empty());
        // 正则限制匹配整个标签值；空正则表示不限制非空字符串的内容。
        let compiled_regex = value_regex
            .as_ref()
            .map(|pattern| {
                // 先校验原始表达式，避免不配对的括号逃逸完整匹配的分组。
                Regex::new(pattern)?;
                Regex::new(&format!(r"\A(?:{pattern})\z")).or_else(|_| {
                    // (?x) 模式末尾的注释需要换行结束，才能闭合外围分组。
                    Regex::new(&format!("\\A(?:{pattern}\n)\\z"))
                })
            })
            .transpose()
            .map_err(|_| TagDomainError::InvalidValueRegex)?;

        Ok(Self {
            allows_value,
            value_regex,
            compiled_regex,
        })
    }

    pub fn allows_value(&self) -> bool {
        self.allows_value
    }

    pub fn value_regex(&self) -> Option<&str> {
        self.value_regex.as_deref()
    }

    pub fn into_inner(self) -> (bool, Option<String>) {
        (self.allows_value, self.value_regex)
    }

    pub fn validate(&self, value: Option<&str>) -> Result<(), TagDomainError> {
        if !self.allows_value {
            return if value.is_some() {
                Err(TagDomainError::ValueNotAllowed)
            } else {
                Ok(())
            };
        }

        let value = value
            .filter(|value| !value.is_empty())
            .ok_or(TagDomainError::ValueRequired)?;
        if self
            .compiled_regex
            .as_ref()
            .is_some_and(|regex| !regex.is_match(value))
        {
            return Err(TagDomainError::ValueRegexMismatch);
        }
        match self.value_regex.as_deref() {
            Some(DATE_VALUE_REGEX) if !is_proleptic_gregorian_date(value) => {
                return Err(TagDomainError::ValueRegexMismatch);
            }
            Some(ISSN_ISBN_VALUE_REGEX) if !is_valid_issn_isbn(value) => {
                return Err(TagDomainError::ValueRegexMismatch);
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagUndefineStrategy {
    Cascade,
    Promote,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gregorian_date_rule_validates_calendar_days_and_leap_years() {
        let rule = TagValueRule::new(true, Some(DATE_VALUE_REGEX.to_owned())).unwrap();

        for valid in [
            "0000-02-29",
            "0001-01-01",
            "2000-02-29",
            "2024-02-29",
            "2025-02-28",
            "2026-01-31",
            "2026-04-30",
            "9999-12-31",
        ] {
            assert_eq!(rule.validate(Some(valid)), Ok(()), "expected valid: {valid}");
        }

        for invalid in [
            "1900-02-29",
            "2100-02-29",
            "2025-02-29",
            "2026-02-30",
            "2026-02-31",
            "2026-04-31",
            "2026-06-31",
            "2026-09-31",
            "2026-11-31",
            "2026-00-15",
            "2026-13-01",
            "2026-01-00",
            "2026-01-32",
            "2026/01/15",
            "2026-1-5",
        ] {
            assert_eq!(
                rule.validate(Some(invalid)),
                Err(TagDomainError::ValueRegexMismatch),
                "expected invalid: {invalid}"
            );
        }

        assert_eq!(rule.validate(None), Err(TagDomainError::ValueRequired));
        assert_eq!(rule.validate(Some("")), Err(TagDomainError::ValueRequired));
    }

    #[test]
    fn issn_isbn_rule_validates_isbn13_isbn10_and_issn_check_digits() {
        let rule = TagValueRule::new(true, Some(ISSN_ISBN_VALUE_REGEX.to_owned())).unwrap();

        for valid in [
            // ISBN-13 (978 & 979 prefixes, hyphenated & unhyphenated, check digit 0 & non-zero)
            "978-0-306-40615-7",
            "9780306406157",
            "979-10-90636-07-1",
            "978-0-00-000004-0",
            // ISBN-10 (numeric, X, lowercase x, unhyphenated, check digit 0)
            "0-306-40615-2",
            "0306406152",
            "0-8044-2957-X",
            "0-8044-2957-x",
            "080442957x",
            "0-00-000000-0",
            // ISSN (numeric, X, lowercase x, unhyphenated, check digit 0)
            "0378-5955",
            "03785955",
            "2434-561X",
            "2434-561x",
            "2434561x",
            "0000-0450",
        ] {
            assert_eq!(rule.validate(Some(valid)), Ok(()), "expected valid: {valid}");
        }

        for invalid in [
            // Bad ISBN-13 check digits & prefix
            "978-0-306-40615-8",
            "979-10-90636-07-2",
            "978-0-00-000004-9",
            "977-0-306-40615-7",
            // Bad ISBN-10 check digits
            "0-306-40615-3",
            "0-8044-2957-9",
            "0-8044-2957-0",
            // Bad ISSN check digits
            "0378-5956",
            "2434-5610",
            "0000-045X",
            // Malformed lengths / characters
            "0378-59555",
            "not-an-isbn",
        ] {
            assert_eq!(
                rule.validate(Some(invalid)),
                Err(TagDomainError::ValueRegexMismatch),
                "expected invalid: {invalid}"
            );
        }
    }
}
