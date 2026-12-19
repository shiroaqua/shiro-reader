//! Six text `BookMetadata` value objects (`Rule D-1(1)`) and [`MAX_BOOK_AUTHORS`].
//!
//! Excludes read-only intrinsic book attributes owned directly by `Book`.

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
        if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
            return Err(DomainError::InvalidBookMetadata { field: "subtitle" });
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
        if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
            return Err(DomainError::InvalidBookMetadata { field: "authors" });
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
        if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
            return Err(DomainError::InvalidBookMetadata { field: "publisher" });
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

        Ok(Self(normalized))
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
        if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
            return Err(DomainError::InvalidBookMetadata { field: "identifier" });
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

#[cfg(test)]
mod tests {
    use super::{
        BookAuthor, BookDescription, BookIdentifier, BookLanguage, BookPublisher, BookSubtitle,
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
}
