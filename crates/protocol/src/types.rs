//! Strongly-typed protocol identifiers, sequence numbers, and platform enums.

use std::fmt;
use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ProtocolError;

/// Identifies an in-flight client `Push` command batch.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PushBatchId(Uuid);

impl PushBatchId {
    pub const fn from_uuid(uuid: Uuid) -> Self { Self(uuid) }
    pub fn parse(raw: &str) -> Result<Self, ProtocolError> {
        Uuid::parse_str(raw).map(Self).map_err(|_| ProtocolError::InvalidUuid(raw.to_owned()))
    }
    pub const fn as_uuid(self) -> Uuid { self.0 }
}

impl fmt::Display for PushBatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.0.fmt(f) }
}

/// Correlates cross-device read-only progress query requests and replies.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct QueryId(Uuid);

impl QueryId {
    pub const fn from_uuid(uuid: Uuid) -> Self { Self(uuid) }
    pub fn parse(raw: &str) -> Result<Self, ProtocolError> {
        Uuid::parse_str(raw).map(Self).map_err(|_| ProtocolError::InvalidUuid(raw.to_owned()))
    }
    pub const fn as_uuid(self) -> Uuid { self.0 }
}

impl fmt::Display for QueryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.0.fmt(f) }
}

/// Monotonic server timeline transport sequence number (`0` denotes genesis).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ServerSeq(u64);

impl ServerSeq {
    pub const ZERO: Self = Self(0);
    pub const fn new(value: u64) -> Self { Self(value) }
    pub const fn as_u64(self) -> u64 { self.0 }
    pub const fn try_into_non_zero(self) -> Option<NonZeroServerSeq> {
        match NonZeroU64::new(self.0) {
            Some(nz) => Some(NonZeroServerSeq(nz)),
            None => None,
        }
    }
    pub fn next(self) -> Option<NonZeroServerSeq> {
        self.0.checked_add(1).and_then(NonZeroServerSeq::try_new)
    }
    pub const fn to_be_bytes(self) -> [u8; 8] { self.0.to_be_bytes() }
    pub const fn from_be_bytes(bytes: [u8; 8]) -> Self { Self(u64::from_be_bytes(bytes)) }
}

impl From<NonZeroServerSeq> for ServerSeq {
    fn from(seq: NonZeroServerSeq) -> Self { seq.as_server_seq() }
}

/// Strictly non-zero accepted server event sequence number (`>= 1`).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NonZeroServerSeq(NonZeroU64);

impl NonZeroServerSeq {
    pub const fn new(value: NonZeroU64) -> Self { Self(value) }
    pub const fn try_new(value: u64) -> Option<Self> {
        match NonZeroU64::new(value) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }
    pub const fn get(self) -> u64 { self.0.get() }
    pub const fn as_server_seq(self) -> ServerSeq { ServerSeq(self.0.get()) }
    pub fn next(self) -> Option<Self> { self.0.get().checked_add(1).and_then(Self::try_new) }
    pub const fn to_be_bytes(self) -> [u8; 8] { self.0.get().to_be_bytes() }
}

/// Monotonic client-local sequence number for outbox and raw telemetry streams.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LocalSeq(u64);

impl LocalSeq {
    pub const ZERO: Self = Self(0);
    pub const fn new(value: u64) -> Self { Self(value) }
    pub const fn as_u64(self) -> u64 { self.0 }
    pub fn next(self) -> Option<Self> { self.0.checked_add(1).map(Self) }
    pub const fn to_be_bytes(self) -> [u8; 8] { self.0.to_be_bytes() }
    pub const fn from_be_bytes(bytes: [u8; 8]) -> Self { Self(u64::from_be_bytes(bytes)) }
}

/// Monotonic per-connection clock-drift circuit-breaker epoch (`Rule D-7(3)`).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PauseEpoch(u64);

impl PauseEpoch {
    pub const ZERO: Self = Self(0);
    pub const fn new(value: u64) -> Self { Self(value) }
    pub const fn as_u64(self) -> u64 { self.0 }
    pub fn next(self) -> Option<Self> { self.0.checked_add(1).map(Self) }
}

/// Sequential chunk index for Path B prefix checkpoint streaming.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ChunkIndex(u32);

impl ChunkIndex {
    pub const fn new(value: u32) -> Self { Self(value) }
    pub const fn as_u32(self) -> u32 { self.0 }
}

/// Wire protocol version identifier (locked at `CURRENT = Self(1)`).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProtocolVersion(u32);

impl ProtocolVersion {
    pub const CURRENT: Self = Self(1);
    pub const fn new(value: u32) -> Self { Self(value) }
    pub const fn as_u32(self) -> u32 { self.0 }
}

/// Client-side monotonic clock reading in milliseconds.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MonotonicMillis(u64);

impl MonotonicMillis {
    pub const fn new(value: u64) -> Self { Self(value) }
    pub const fn as_u64(self) -> u64 { self.0 }
}

/// Validated UTC timezone offset in minutes (`-840..=840`).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "i16")]
pub struct TzOffsetMinutes(i16);

impl TzOffsetMinutes {
    pub const MIN_MINUTES: i16 = -840;
    pub const MAX_MINUTES: i16 = 840;
    pub const fn try_new(minutes: i16) -> Result<Self, ProtocolError> {
        if minutes >= Self::MIN_MINUTES && minutes <= Self::MAX_MINUTES {
            Ok(Self(minutes))
        } else {
            Err(ProtocolError::InvalidTzOffset(minutes))
        }
    }
    pub const fn as_i16(self) -> i16 { self.0 }
}

impl TryFrom<i16> for TzOffsetMinutes {
    type Error = ProtocolError;
    fn try_from(value: i16) -> Result<Self, Self::Error> { Self::try_new(value) }
}

/// Supported client host platforms (desktop and Android).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientPlatform {
    Windows,
    Linux,
    Macos,
    Android,
}

impl ClientPlatform {
    pub const CURRENT: Self = if cfg!(target_os = "windows") {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Macos
    } else if cfg!(target_os = "android") {
        Self::Android
    } else {
        Self::Linux
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_and_tz_invariants() {
        assert_eq!(ServerSeq::ZERO.try_into_non_zero(), None);
        let s1 = NonZeroServerSeq::try_new(1);
        assert_eq!(ServerSeq::ZERO.next(), s1);
        assert_eq!(s1.map(NonZeroServerSeq::get), Some(1));
        assert_eq!(s1.map(ServerSeq::from), Some(ServerSeq::new(1)));
        assert_eq!(ServerSeq::from_be_bytes(ServerSeq::new(42).to_be_bytes()), ServerSeq::new(42));
        assert_eq!(ServerSeq::new(u64::MAX).next(), None);
        assert_eq!(NonZeroServerSeq::try_new(0), None);
        assert_eq!(NonZeroServerSeq::try_new(u64::MAX).and_then(NonZeroServerSeq::next), None);
        assert_eq!(LocalSeq::ZERO.next(), Some(LocalSeq::new(1)));
        assert_eq!(LocalSeq::new(u64::MAX).next(), None);
        assert_eq!(PauseEpoch::ZERO.next(), Some(PauseEpoch::new(1)));
        assert_eq!(ProtocolVersion::CURRENT.as_u32(), 1);
        assert!(TzOffsetMinutes::try_new(-840).is_ok());
        assert!(TzOffsetMinutes::try_new(840).is_ok());
        assert!(matches!(TzOffsetMinutes::try_new(-841), Err(ProtocolError::InvalidTzOffset(-841))));
        assert!(matches!(TzOffsetMinutes::try_new(841), Err(ProtocolError::InvalidTzOffset(841))));
        assert!(serde_json::from_str::<TzOffsetMinutes>("841").is_err());
        assert_eq!(serde_json::from_str::<TzOffsetMinutes>("480").ok().map(TzOffsetMinutes::as_i16), Some(480));
        assert_eq!(serde_json::to_string(&ClientPlatform::Android).ok().as_deref(), Some("\"android\""));
        assert!(PushBatchId::parse("not-a-uuid").is_err());
        assert!(QueryId::parse("00000000-0000-0000-0000-000000000000").is_ok());
        assert!(!crate::RESERVED_TEMP_NAME_PREFIX.is_empty());
        assert!(!crate::TIMELINE_CHAIN_DOMAIN_TAG.is_empty());
    }
}
