//! Sync timeline cursor ADT and strongly-typed chain hash wrapper (`Rule G-5(1)`, `Rule D-8(2)`).

use domain::DomainError;
use error_catalog::ErrorCode;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{CommandId, NonZeroServerSeq, ServerSeq};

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

/// 32-byte BLAKE3 cumulative prefix chain hash (`Rule G-5(1)`, 64-char lowercase hex on wire).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChainHash([u8; 32]);

impl ChainHash {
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
}

impl Serialize for ChainHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ChainHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct HexVisitor;
        impl serde::de::Visitor<'_> for HexVisitor {
            type Value = ChainHash;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a 64-character hexadecimal chain hash string")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                ChainHash::parse_hex(value).map_err(E::custom)
            }
        }
        deserializer.deserialize_str(HexVisitor)
    }
}

/// Closed ADT representing a client's sync timeline cursor (`Rule D-8(2)` gate ③ / `Rule D-9(2)`).
///
/// Makes illegal combinations (`after_seq == 0` with `Some(event_id)`/`Some(chain_hash)` or
/// `after_seq > 0` missing anchors) unrepresentable in the type system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TimelineCursor {
    /// Empty genesis state (`server_seq == 0`, no event or chain hash anchor).
    Genesis,
    /// Positioned at a strictly non-zero accepted server sequence with its anchor event and chain hash.
    At {
        server_seq: NonZeroServerSeq,
        event_id: CommandId,
        chain_hash: ChainHash,
    },
}

impl TimelineCursor {
    /// Returns the underlying `ServerSeq` (`ServerSeq::ZERO` for `Genesis`).
    pub const fn server_seq(&self) -> ServerSeq {
        match self {
            Self::Genesis => ServerSeq::ZERO,
            Self::At { server_seq, .. } => server_seq.as_server_seq(),
        }
    }

    /// Projects this cursor into wire-level subscribe fields `(after_seq, after_event_id, after_chain_hash)`.
    pub const fn to_subscribe_fields(self) -> (ServerSeq, Option<CommandId>, Option<ChainHash>) {
        match self {
            Self::Genesis => (ServerSeq::ZERO, None, None),
            Self::At {
                server_seq,
                event_id,
                chain_hash,
            } => (server_seq.as_server_seq(), Some(event_id), Some(chain_hash)),
        }
    }

    /// Parses wire-level subscribe cursor fields into a validated `TimelineCursor`.
    ///
    /// Illegal combinations return `Err(ErrorCode::TimelineDiverged)`.
    pub fn try_from_wire(
        after_seq: ServerSeq,
        after_event_id: Option<CommandId>,
        after_chain_hash: Option<ChainHash>,
    ) -> Result<Self, ErrorCode> {
        match (
            after_seq.try_into_non_zero(),
            after_event_id,
            after_chain_hash,
        ) {
            (None, None, None) => Ok(Self::Genesis),
            (Some(server_seq), Some(event_id), Some(chain_hash)) => Ok(Self::At {
                server_seq,
                event_id,
                chain_hash,
            }),
            (None, Some(_), _)
            | (None, None, Some(_))
            | (Some(_), None, _)
            | (Some(_), Some(_), None) => Err(ErrorCode::TimelineDiverged),
        }
    }
}

#[cfg(test)]
mod tests {
    use domain::DomainError;

    use super::ChainHash;

    #[test]
    fn chain_hash_hex_and_serde_roundtrip() -> Result<(), serde_json::Error> {
        let bytes = [
            0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f, 0x60, 0x71, 0x82, 0x93, 0xa4, 0xb5, 0xc6, 0xd7,
            0xe8, 0xf9, 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb,
            0xcc, 0xdd, 0xee, 0xff,
        ];
        let chain = ChainHash::from_bytes(bytes);
        let hex = chain.to_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(ChainHash::parse_hex(&hex), Ok(chain));
        assert_eq!(ChainHash::parse_hex(&hex.to_ascii_uppercase()), Err(DomainError::InvalidHashFormat));

        let json = serde_json::to_string(&chain)?;
        assert_eq!(json, format!("\"{hex}\""));
        assert_eq!(serde_json::from_str::<ChainHash>(&json)?, chain);
        for bad in ["", "0a", &"0".repeat(63), &"0".repeat(65), &"g".repeat(64)] {
            assert_eq!(ChainHash::parse_hex(bad), Err(DomainError::InvalidHashFormat));
            let bad_json = serde_json::to_string(bad)?;
            assert!(serde_json::from_str::<ChainHash>(&bad_json).is_err());
        }
        Ok(())
    }
}
