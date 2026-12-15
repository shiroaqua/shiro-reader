//! Seven orthogonal `BookMetadata` value objects (`Rule D-1(1)`) and the CQRS read-path
//! `BookAuthorsView` DTO.
//!
//! Excludes read-only intrinsic book attributes owned directly by `Book`.

use jiff::civil::Date as CivilDate;
use serde::{Deserialize, Serialize};

use crate::DomainError;

/// Maximum number of authors allowed in an atomic book author list update (`Rule D-1(1)`).
pub const MAX_BOOK_AUTHORS: usize = 64;

/// Constrained book subtitle metadata value object.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookSubtitle(String);

impl BookSubtitle {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        parse_single_line_metadata(raw, "subtitle").map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl TryFrom<String> for BookSubtitle {
    type Error = DomainError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(raw)
    }
}

impl From<BookSubtitle> for String {
    fn from(value: BookSubtitle) -> Self {
        value.into_inner()
    }
}

/// Constrained single book author metadata value object.
///
/// Author lists (`Vec<BookAuthor>`) are atomically replaced as a single attribute with an upper
/// bound of [`MAX_BOOK_AUTHORS`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookAuthor(String);

impl BookAuthor {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        parse_single_line_metadata(raw, "authors").map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl TryFrom<String> for BookAuthor {
    type Error = DomainError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(raw)
    }
}

impl From<BookAuthor> for String {
    fn from(value: BookAuthor) -> Self {
        value.into_inner()
    }
}

/// Constrained book publisher metadata value object.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookPublisher(String);

impl BookPublisher {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        parse_single_line_metadata(raw, "publisher").map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl TryFrom<String> for BookPublisher {
    type Error = DomainError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(raw)
    }
}

impl From<BookPublisher> for String {
    fn from(value: BookPublisher) -> Self {
        value.into_inner()
    }
}

/// Constrained book language metadata value object normalized to BCP 47.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookLanguage(String);

impl BookLanguage {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        parse_bcp47_language(&raw).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl TryFrom<String> for BookLanguage {
    type Error = DomainError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(raw)
    }
}

impl From<BookLanguage> for String {
    fn from(value: BookLanguage) -> Self {
        value.into_inner()
    }
}

/// Constrained book description metadata value object.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookDescription(String);

impl BookDescription {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let has_illegal_ctrl = raw
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'));
        if raw.is_empty() || raw.trim() != raw || has_illegal_ctrl {
            return Err(DomainError::InvalidBookMetadata { field: "description" });
        }
        Ok(Self(raw))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl TryFrom<String> for BookDescription {
    type Error = DomainError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(raw)
    }
}

impl From<BookDescription> for String {
    fn from(value: BookDescription) -> Self {
        value.into_inner()
    }
}

/// Constrained book identifier metadata value object (e.g., ISBN or DOI).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BookIdentifier(String);

impl BookIdentifier {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        parse_single_line_metadata(raw, "identifier").map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl TryFrom<String> for BookIdentifier {
    type Error = DomainError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(raw)
    }
}

impl From<BookIdentifier> for String {
    fn from(value: BookIdentifier) -> Self {
        value.into_inner()
    }
}

/// CQRS read-path display view of book authors without re-running write-side domain validation.
///
/// Decouples query view DTOs from ORM persistence wrapper scalars (`VETO-6.2`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookAuthorsView(Vec<String>);

impl BookAuthorsView {
    pub fn from_persisted_strings(authors: Vec<String>) -> Self {
        Self(authors)
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    pub fn into_inner(self) -> Vec<String> {
        self.0
    }
}

/// Calendar-validated book publication date with year, year-month, or full calendar date precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(tag = "precision", content = "value", rename_all = "snake_case")]
pub enum BookPublishedDate {
    Year(i16),
    YearMonth { year: i16, month: u8 },
    Date { year: i16, month: u8, day: u8 },
}

const _: () = {
    #[derive(serde::Deserialize)]
    #[serde(tag = "precision", content = "value", rename_all = "snake_case")]
    enum RawBookPublishedDate {
        Year(i16),
        YearMonth { year: i16, month: u8 },
        Date { year: i16, month: u8, day: u8 },
    }

    impl<'de> serde::Deserialize<'de> for BookPublishedDate {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let raw = RawBookPublishedDate::deserialize(deserializer)?;
            let check_date = |year: i16, month: u8, day: u8| -> Result<(), D::Error> {
                if !(0..=9999).contains(&year) {
                    return Err(serde::de::Error::custom(invalid_published_date()));
                }
                let month_i8 =
                    i8::try_from(month).map_err(|_| serde::de::Error::custom(invalid_published_date()))?;
                let day_i8 =
                    i8::try_from(day).map_err(|_| serde::de::Error::custom(invalid_published_date()))?;
                CivilDate::new(year, month_i8, day_i8)
                    .map(|_| ())
                    .map_err(|_| serde::de::Error::custom(invalid_published_date()))
            };
            match raw {
                RawBookPublishedDate::Year(year) => {
                    check_date(year, 1, 1)?;
                    Ok(Self::Year(year))
                }
                RawBookPublishedDate::YearMonth { year, month } => {
                    check_date(year, month, 1)?;
                    Ok(Self::YearMonth { year, month })
                }
                RawBookPublishedDate::Date { year, month, day } => {
                    check_date(year, month, day)?;
                    Ok(Self::Date { year, month, day })
                }
            }
        }
    }
};

impl BookPublishedDate {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let mut parts = raw.split('-');
        let Some(year_part) = parts.next() else {
            return Err(invalid_published_date());
        };
        let year: i16 = parse_fixed_ascii_digits(year_part, 4)?;
        let Some(month_part) = parts.next() else {
            let date = CivilDate::new(year, 1, 1).map_err(|_| invalid_published_date())?;
            return Ok(Self::Year(date.year()));
        };
        let month_i8: i8 = parse_fixed_ascii_digits(month_part, 2)?;
        let Some(day_part) = parts.next() else {
            let date = CivilDate::new(year, month_i8, 1).map_err(|_| invalid_published_date())?;
            let month = u8::try_from(date.month()).map_err(|_| invalid_published_date())?;
            return Ok(Self::YearMonth { year: date.year(), month });
        };
        if parts.next().is_some() {
            return Err(invalid_published_date());
        }
        let day_i8: i8 = parse_fixed_ascii_digits(day_part, 2)?;
        let date = CivilDate::new(year, month_i8, day_i8).map_err(|_| invalid_published_date())?;
        let month = u8::try_from(date.month()).map_err(|_| invalid_published_date())?;
        let day = u8::try_from(date.day()).map_err(|_| invalid_published_date())?;
        Ok(Self::Date { year: date.year(), month, day })
    }

    pub fn format_iso(&self) -> String {
        match self {
            Self::Year(year) => format!("{year:04}"),
            Self::YearMonth { year, month } => format!("{year:04}-{month:02}"),
            Self::Date { year, month, day } => format!("{year:04}-{month:02}-{day:02}"),
        }
    }
}

fn parse_single_line_metadata(raw: String, field: &'static str) -> Result<String, DomainError> {
    if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
        return Err(DomainError::InvalidBookMetadata { field });
    }
    Ok(raw)
}

fn parse_bcp47_language(raw: &str) -> Result<String, DomainError> {
    if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
        return Err(DomainError::InvalidBookMetadata { field: "language" });
    }

    let mut subtags = raw.split(['-', '_']);
    let Some(primary) = subtags.next() else {
        return Err(DomainError::InvalidBookMetadata { field: "language" });
    };
    if !(2..=8).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(DomainError::InvalidBookMetadata { field: "language" });
    }

    let mut normalized = String::with_capacity(raw.len());
    normalized.push_str(&primary.to_ascii_lowercase());

    let mut in_extension = false;
    for subtag in subtags {
        if !(1..=8).contains(&subtag.len()) || !subtag.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(DomainError::InvalidBookMetadata { field: "language" });
        }
        normalized.push('-');
        if subtag.len() == 1 {
            in_extension = true;
            normalized.push_str(&subtag.to_ascii_lowercase());
        } else if !in_extension
            && subtag.len() == 2
            && subtag.bytes().all(|b| b.is_ascii_alphabetic())
        {
            normalized.push_str(&subtag.to_ascii_uppercase());
        } else if !in_extension
            && subtag.len() == 4
            && subtag.bytes().all(|b| b.is_ascii_alphabetic())
        {
            let mut bytes = subtag.bytes();
            if let Some(first) = bytes.next() {
                normalized.push(char::from(first.to_ascii_uppercase()));
                for byte in bytes {
                    normalized.push(char::from(byte.to_ascii_lowercase()));
                }
            }
        } else {
            normalized.push_str(&subtag.to_ascii_lowercase());
        }
    }

    Ok(normalized)
}

fn invalid_published_date() -> DomainError {
    DomainError::InvalidBookMetadata { field: "published_date" }
}

fn parse_fixed_ascii_digits<T: std::str::FromStr>(segment: &str, len: usize) -> Result<T, DomainError> {
    if segment.len() != len || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid_published_date());
    }
    segment.parse::<T>().map_err(|_| invalid_published_date())
}

#[cfg(test)]
mod tests {
    use super::{
        BookAuthor, BookDescription, BookIdentifier, BookLanguage, BookPublishedDate,
        BookPublisher, BookSubtitle,
    };
    use crate::DomainError;

    #[test]
    fn six_text_metadata_value_objects_enforce_boundaries() -> Result<(), DomainError> {
        assert_eq!(BookSubtitle::parse("A Novel".to_owned())?.as_str(), "A Novel");
        assert_eq!(BookAuthor::parse("Frank Herbert".to_owned())?.as_str(), "Frank Herbert");
        assert_eq!(BookPublisher::parse("Chilton Books".to_owned())?.as_str(), "Chilton Books");
        assert_eq!(BookIdentifier::parse("978-0-441-17271-9".to_owned())?.as_str(), "978-0-441-17271-9");
        assert_eq!(BookDescription::parse("Line 1\n\tLine 2\r\nLine 3".to_owned())?.as_str(), "Line 1\n\tLine 2\r\nLine 3");

        for bad in ["", "   ", " lead", "trail ", "bad\x00char", "a\nb"] {
            assert_eq!(BookSubtitle::parse(bad.to_owned()), Err(DomainError::InvalidBookMetadata { field: "subtitle" }));
            assert_eq!(BookAuthor::parse(bad.to_owned()), Err(DomainError::InvalidBookMetadata { field: "authors" }));
            assert_eq!(BookPublisher::parse(bad.to_owned()), Err(DomainError::InvalidBookMetadata { field: "publisher" }));
            assert_eq!(BookIdentifier::parse(bad.to_owned()), Err(DomainError::InvalidBookMetadata { field: "identifier" }));
        }
        for bad in ["", "   ", " lead", "\nlead", "trail\t", "bad\x00desc", "bad\x1fdesc"] {
            assert_eq!(BookDescription::parse(bad.to_owned()), Err(DomainError::InvalidBookMetadata { field: "description" }));
        }

        for (raw, expected) in [("en", "en"), ("en-US", "en-US"), ("en_us", "en-US"), ("zh-Hans", "zh-Hans"), ("zh_hans_cn", "zh-Hans-CN"), ("zh-CN", "zh-CN"), ("es-419", "es-419")] {
            assert_eq!(BookLanguage::parse(raw.to_owned())?.as_str(), expected);
        }
        for bad in ["", " ", " en", "e", "12", "en-", "-en", "en--US", "en-123456789", "zh-中文", "en\x00US"] {
            assert_eq!(BookLanguage::parse(bad.to_owned()), Err(DomainError::InvalidBookMetadata { field: "language" }));
        }
        Ok(())
    }

    #[test]
    fn published_date_validates_calendar_and_roundtrips_iso() -> Result<(), DomainError> {
        let year = BookPublishedDate::parse("2024")?;
        assert_eq!((year, year.format_iso().as_str()), (BookPublishedDate::Year(2024), "2024"));
        let ym = BookPublishedDate::parse("2024-02")?;
        assert_eq!((ym, ym.format_iso().as_str()), (BookPublishedDate::YearMonth { year: 2024, month: 2 }, "2024-02"));
        let leap = BookPublishedDate::parse("2024-02-29")?;
        assert_eq!((leap, leap.format_iso().as_str()), (BookPublishedDate::Date { year: 2024, month: 2, day: 29 }, "2024-02-29"));
        assert_eq!(BookPublishedDate::parse("2000-02-29")?.format_iso(), "2000-02-29");

        for bad in ["", "202", "20245", "2024-2", "2024-02-9", "2024-00", "2024-13", "2023-02-29", "1900-02-29", "2024-04-31", "2024-02-29-01", "-2024"] {
            assert_eq!(BookPublishedDate::parse(bad), Err(DomainError::InvalidBookMetadata { field: "published_date" }));
        }
        Ok(())
    }

    #[test]
    fn published_date_deserialize_validates_calendar_and_year_bounds() -> Result<(), serde_json::Error> {
        let valid = [
            BookPublishedDate::Year(0),
            BookPublishedDate::Year(2024),
            BookPublishedDate::Year(9999),
            BookPublishedDate::YearMonth { year: 2024, month: 2 },
            BookPublishedDate::Date { year: 2024, month: 2, day: 29 },
        ];
        for date in valid {
            let wire = serde_json::to_string(&date)?;
            let decoded: BookPublishedDate = serde_json::from_str(&wire)?;
            assert_eq!(decoded, date);
            assert_eq!(BookPublishedDate::parse(&decoded.format_iso()), Ok(date));
        }

        for bad_json in [
            r#"{"precision":"year","value":-1}"#,
            r#"{"precision":"year","value":-500}"#,
            r#"{"precision":"year","value":10000}"#,
            r#"{"precision":"year_month","value":{"year":2024,"month":0}}"#,
            r#"{"precision":"year_month","value":{"year":2024,"month":13}}"#,
            r#"{"precision":"year_month","value":{"year":2024,"month":99}}"#,
            r#"{"precision":"year_month","value":{"year":2024,"month":255}}"#,
            r#"{"precision":"date","value":{"year":2023,"month":2,"day":29}}"#,
            r#"{"precision":"date","value":{"year":2023,"month":2,"day":31}}"#,
            r#"{"precision":"date","value":{"year":2024,"month":4,"day":31}}"#,
            r#"{"precision":"date","value":{"year":10000,"month":1,"day":1}}"#,
            r#"{"precision":"date","value":{"year":-1,"month":1,"day":1}}"#,
            r#"{"precision":"date","value":{"year":2024,"month":1,"day":255}}"#,
        ] {
            assert!(serde_json::from_str::<BookPublishedDate>(bad_json).is_err(), "expected reject: {bad_json}");
        }
        Ok(())
    }
}
