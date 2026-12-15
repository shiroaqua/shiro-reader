//! Core domain primitives (`L1: shiro-domain::primitives`).
//!
//! Includes fixed-width hashes, pure business timestamps (zero system clock),
//! bounded file/page metrics, book container types, and the closed `ArchiveState` ADT.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::DomainError;

fn encode_hex_nibble(nibble: u8) -> char {
    let n = nibble & 0x0f;
    if n < 10 { char::from(b'0' + n) } else { char::from(b'a' + (n - 10)) }
}

fn encode_hex_32(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for &byte in bytes {
        out.push(encode_hex_nibble(byte >> 4));
        out.push(encode_hex_nibble(byte & 0x0f));
    }
    out
}

fn decode_hex_nibble(byte: u8) -> Result<u8, DomainError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(DomainError::InvalidHashFormat),
    }
}

fn decode_hex_32(raw: &str) -> Result<[u8; 32], DomainError> {
    if raw.len() != 64 || !raw.is_ascii() {
        return Err(DomainError::InvalidHashFormat);
    }
    let (chunks, remainder) = raw.as_bytes().as_chunks::<2>();
    if chunks.len() != 32 || !remainder.is_empty() {
        return Err(DomainError::InvalidHashFormat);
    }
    let mut out = [0u8; 32];
    for (slot, &[hi_byte, lo_byte]) in out.iter_mut().zip(chunks) {
        *slot = (decode_hex_nibble(hi_byte)? << 4) | decode_hex_nibble(lo_byte)?;
    }
    Ok(out)
}

fn deserialize_hex_with<'de, D: Deserializer<'de>, T>(
    deserializer: D,
    expected: &'static str,
    parse: fn(&str) -> Result<T, DomainError>,
) -> Result<T, D::Error> {
    struct HexVisitor<T>(&'static str, fn(&str) -> Result<T, DomainError>);
    impl<T> serde::de::Visitor<'_> for HexVisitor<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
            (self.1)(value).map_err(E::custom)
        }
    }
    deserializer.deserialize_str(HexVisitor(expected, parse))
}

/// 32-byte BLAKE3 header-bound content hash (`Rule G-3`, 64-char lowercase hex on wire).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self { Self(bytes) }
    pub fn parse_hex(raw: &str) -> Result<Self, DomainError> {
        decode_hex_32(raw).map(Self)
    }
    pub const fn as_bytes(&self) -> &[u8; 32] { &self.0 }
    pub fn to_hex(&self) -> String {
        encode_hex_32(&self.0)
    }
    pub fn shard_prefix(&self) -> String {
        let [first, ..] = self.0;
        format!("{first:02x}")
    }
}

impl Serialize for ContentHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_hex_with(
            deserializer,
            "a 64-character hexadecimal content hash string",
            Self::parse_hex,
        )
    }
}

/// 32-byte BLAKE3 cumulative prefix chain hash (`Rule G-5(1)`, 64-char lowercase hex on wire).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChainHash([u8; 32]);

impl ChainHash {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self { Self(bytes) }
    pub fn parse_hex(raw: &str) -> Result<Self, DomainError> {
        decode_hex_32(raw).map(Self)
    }
    pub const fn as_bytes(&self) -> &[u8; 32] { &self.0 }
    pub fn to_hex(&self) -> String {
        encode_hex_32(&self.0)
    }
}

impl Serialize for ChainHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ChainHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_hex_with(
            deserializer,
            "a 64-character hexadecimal chain hash string",
            Self::parse_hex,
        )
    }
}

/// Pure business Unix timestamp in milliseconds (`Rule G-5(3)`, zero system clock).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Timestamp(i64);

impl Timestamp {
    pub const fn from_millis(ms: i64) -> Self { Self(ms) }
    pub const fn as_millis(self) -> i64 { self.0 }
    pub const fn max(self, other: Self) -> Self {
        if self.0 >= other.0 { self } else { other }
    }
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

/// Visibility archive state ADT (`Rule G-5(3)` / `Rule G-9`).
/// Makes archived/timestamp mismatches unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum ArchiveState {
    Active,
    Archived { archived_at: Timestamp },
}

impl ArchiveState {
    pub const fn is_archived(self) -> bool {
        matches!(self, Self::Archived { .. })
    }

    pub const fn archived_at(self) -> Option<Timestamp> {
        match self {
            Self::Active => None,
            Self::Archived { archived_at } => Some(archived_at),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BookType, ChainHash, ContentHash, FileSize};
    use crate::DomainError;

    #[test]
    fn hashes_hex_and_serde_roundtrip() -> Result<(), serde_json::Error> {
        let bytes = [
            0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f, 0x60, 0x71, 0x82, 0x93, 0xa4, 0xb5, 0xc6, 0xd7,
            0xe8, 0xf9, 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb,
            0xcc, 0xdd, 0xee, 0xff,
        ];
        let content = ContentHash::from_bytes(bytes);
        let hex = content.to_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(content.shard_prefix(), "0a");
        assert_eq!(ContentHash::parse_hex(&hex), Ok(content));
        assert_eq!(ContentHash::parse_hex(&hex.to_ascii_uppercase()), Err(DomainError::InvalidHashFormat));
        assert_eq!(ChainHash::parse_hex(&hex.to_ascii_uppercase()), Err(DomainError::InvalidHashFormat));

        let json = serde_json::to_string(&content)?;
        assert_eq!(json, format!("\"{hex}\""));
        assert_eq!(serde_json::to_string(&ChainHash::from_bytes(bytes))?, json);
        assert_eq!(serde_json::from_str::<ContentHash>(&json)?, content);
        assert_eq!(serde_json::from_str::<ChainHash>(&json)?, ChainHash::from_bytes(bytes));
        for bad in ["", "0a", &"0".repeat(63), &"0".repeat(65), &"g".repeat(64)] {
            assert_eq!(ContentHash::parse_hex(bad), Err(DomainError::InvalidHashFormat));
            assert_eq!(ChainHash::parse_hex(bad), Err(DomainError::InvalidHashFormat));
            let bad_json = serde_json::to_string(bad)?;
            assert!(serde_json::from_str::<ContentHash>(&bad_json).is_err());
            assert!(serde_json::from_str::<ChainHash>(&bad_json).is_err());
        }
        Ok(())
    }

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
