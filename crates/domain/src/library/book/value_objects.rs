//! Book aggregate core value objects (`BookId`, `BookTitle`, `FileSize`, `PageCount`, `BookType`).

use serde::{Deserialize, Deserializer, Serialize};

use crate::DomainError;
use crate::library::validate_domain_name;
use crate::macros::define_uuid_id;

define_uuid_id!(BookId);

/// Constrained book title: non-empty, trimmed, no control characters, and
/// must not start with [`crate::library::RESERVED_TEMP_NAME_PREFIX`]. Permits ` (k)` split suffixes.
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

fn deserialize_file_size_u64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let raw = u64::deserialize(deserializer)?;
    FileSize::try_new(raw).map(FileSize::as_u64).map_err(serde::de::Error::custom)
}

/// Raw payload byte length (bounded to `<= i64::MAX as u64` for SQLite compatibility).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FileSize(#[serde(deserialize_with = "deserialize_file_size_u64")] u64);

impl FileSize {
    pub fn try_new(bytes: u64) -> Result<Self, DomainError> {
        if bytes > i64::MAX.cast_unsigned() {
            Err(DomainError::FileSizeOutOfRange(bytes))
        } else {
            Ok(Self(bytes))
        }
    }

    /// Reconstructs from a boundary-validated `0..=i64::MAX` persisted value
    /// (saturating clamp enforces the `<= i64::MAX` invariant with zero panics).
    pub const fn from_clamped_persisted(bytes: u64) -> Self {
        if bytes > i64::MAX as u64 { Self(i64::MAX as u64) } else { Self(bytes) }
    }

    pub const fn as_u64(self) -> u64 { self.0 }
    pub fn as_i64(self) -> i64 {
        i64::try_from(self.0).unwrap_or(i64::MAX)
    }
}

/// Immutable total page count assigned at book creation (`Rule D-1(1)`).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PageCount(u32);

impl PageCount {
    pub const fn new(pages: u32) -> Self { Self(pages) }
    pub const fn as_u32(self) -> u32 { self.0 }
}

/// Supported book document container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum BookType {
    Pdf,
    Epub,
}

impl BookType {
    pub fn from_container_byte(byte: u8) -> Result<Self, DomainError> {
        match byte {
            0 => Ok(Self::Pdf),
            1 => Ok(Self::Epub),
            other => Err(DomainError::UnsupportedBookTypeByte(other)),
        }
    }

    pub const fn to_container_byte(self) -> u8 {
        match self {
            Self::Pdf => 0,
            Self::Epub => 1,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Epub => "EPUB",
        }
    }

    pub fn parse_str(raw: &str) -> Result<Self, DomainError> {
        match raw {
            "PDF" => Ok(Self::Pdf),
            "EPUB" => Ok(Self::Epub),
            other => Err(DomainError::UnsupportedBookTypeLabel(other.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BookType, FileSize};
    use crate::DomainError;

    #[test]
    fn file_size_and_book_type_boundaries() {
        let max_u64 = i64::MAX.cast_unsigned();
        assert_eq!(FileSize::try_new(max_u64).map(FileSize::as_i64), Ok(i64::MAX));
        assert_eq!(FileSize::try_new(max_u64 + 1), Err(DomainError::FileSizeOutOfRange(max_u64 + 1)));
        assert_eq!(FileSize::from_clamped_persisted(u64::MAX).as_i64(), i64::MAX);
        assert_eq!(serde_json::from_str::<FileSize>(&max_u64.to_string()).ok(), FileSize::try_new(max_u64).ok());
        assert!(serde_json::from_str::<FileSize>(&(max_u64 + 1).to_string()).is_err());
        assert!(serde_json::from_str::<FileSize>(&u64::MAX.to_string()).is_err());
        assert_eq!(BookType::from_container_byte(0), Ok(BookType::Pdf));
        assert_eq!(BookType::from_container_byte(1), Ok(BookType::Epub));
        assert_eq!(BookType::from_container_byte(2), Err(DomainError::UnsupportedBookTypeByte(2)));
        assert_eq!(BookType::parse_str("PDF"), Ok(BookType::Pdf));
        assert_eq!(BookType::parse_str("EPUB"), Ok(BookType::Epub));
        assert_eq!(BookType::parse_str("pdf"), Err(DomainError::UnsupportedBookTypeLabel("pdf".to_owned())));
    }
}
