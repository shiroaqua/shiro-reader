//! Core domain primitives (`L1: shiro-domain::primitives`).
//!
//! Includes fixed-width hashes, pure business timestamps (zero system clock),
//! bounded file/page metrics, book container types, and the closed `ArchiveState` ADT.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::DomainError;

/// 32-byte BLAKE3 header-bound content hash (`Rule G-3`, 64-char lowercase hex on wire).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self { Self(bytes) }
    pub fn parse_hex(raw: &str) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }
    pub const fn as_bytes(&self) -> &[u8; 32] { &self.0 }
    pub fn to_hex(&self) -> String { todo!() }
    pub fn shard_prefix(&self) -> String { todo!() }
}

impl Serialize for ContentHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let _ = serializer;
        todo!()
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let _ = deserializer;
        todo!()
    }
}

/// 32-byte BLAKE3 cumulative prefix chain hash (`Rule G-5(1)`, 64-char lowercase hex on wire).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChainHash([u8; 32]);

impl ChainHash {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self { Self(bytes) }
    pub fn parse_hex(raw: &str) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }
    pub const fn as_bytes(&self) -> &[u8; 32] { &self.0 }
    pub fn to_hex(&self) -> String { todo!() }
}

impl Serialize for ChainHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let _ = serializer;
        todo!()
    }
}

impl<'de> Deserialize<'de> for ChainHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let _ = deserializer;
        todo!()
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

/// Raw payload byte length (bounded to `<= i64::MAX as u64` for SQLite compatibility).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FileSize(u64);

impl FileSize {
    pub fn try_new(bytes: u64) -> Result<Self, DomainError> {
        let _ = bytes;
        todo!()
    }

    /// Reconstructs from a boundary-validated `0..=i64::MAX` persisted value
    /// (saturating clamp enforces the `<= i64::MAX` invariant with zero panics).
    pub const fn from_clamped_persisted(bytes: u64) -> Self {
        if bytes > i64::MAX as u64 { Self(i64::MAX as u64) } else { Self(bytes) }
    }

    pub const fn as_u64(self) -> u64 { self.0 }
    pub fn as_i64(self) -> i64 { todo!() }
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
        let _ = byte;
        todo!()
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
        let _ = raw;
        todo!()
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
