//! Core domain primitives (`L1: domain::primitives`).
//!
//! Includes fixed-width content hashes and pure business timestamps (zero system clock).

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::DomainError;

fn encode_hex_nibble(nibble: u8) -> char {
    let n = nibble & 0x0f;
    if n < 10 { char::from(b'0' + n) } else { char::from(b'a' + (n - 10)) }
}

fn decode_hex_nibble(byte: u8) -> Result<u8, DomainError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(DomainError::InvalidHashFormat),
    }
}

/// 32-byte BLAKE3 header-bound content hash (`Rule G-3`, 64-char lowercase hex on wire).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self { Self(bytes) }
    pub fn parse_hex(raw: &str) -> Result<Self, DomainError> {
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
        Ok(Self(out))
    }
    pub const fn as_bytes(&self) -> &[u8; 32] { &self.0 }
    pub fn to_hex(&self) -> String {
        let mut out = String::with_capacity(64);
        for &byte in &self.0 {
            out.push(encode_hex_nibble(byte >> 4));
            out.push(encode_hex_nibble(byte & 0x0f));
        }
        out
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
        struct HexVisitor;
        impl serde::de::Visitor<'_> for HexVisitor {
            type Value = ContentHash;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a 64-character hexadecimal content hash string")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                ContentHash::parse_hex(value).map_err(E::custom)
            }
        }
        deserializer.deserialize_str(HexVisitor)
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

#[cfg(test)]
mod tests {
    use super::ContentHash;
    use crate::DomainError;

    #[test]
    fn content_hash_hex_and_serde_roundtrip() -> Result<(), serde_json::Error> {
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

        let json = serde_json::to_string(&content)?;
        assert_eq!(json, format!("\"{hex}\""));
        assert_eq!(serde_json::from_str::<ContentHash>(&json)?, content);
        for bad in ["", "0a", &"0".repeat(63), &"0".repeat(65), &"g".repeat(64)] {
            assert_eq!(ContentHash::parse_hex(bad), Err(DomainError::InvalidHashFormat));
            let bad_json = serde_json::to_string(bad)?;
            assert!(serde_json::from_str::<ContentHash>(&bad_json).is_err());
        }
        Ok(())
    }
}
