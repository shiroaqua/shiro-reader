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
        let _ = raw;
        todo!()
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
        let _ = raw;
        todo!()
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
        let _ = raw;
        todo!()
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
        let _ = raw;
        todo!()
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
        let _ = raw;
        todo!()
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
        let _ = raw;
        todo!()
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "precision", content = "value", rename_all = "snake_case")]
pub enum BookPublishedDate {
    Year(i16),
    YearMonth { year: i16, month: u8 },
    Date { year: i16, month: u8, day: u8 },
}

impl BookPublishedDate {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let _ = (raw, CivilDate::new);
        todo!()
    }

    pub fn format_iso(&self) -> String {
        let _ = self;
        todo!()
    }
}
