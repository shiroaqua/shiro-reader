//! Hybrid Logical Clock (HLC) total-order timestamp primitive.
//!
//! Enforces `Rule G-5(2)`, `Rule D-6(1)`, `Rule D-9(2)`, and `Tier P-3` (`HLC::LOGICAL_MAX`).

use serde::{Deserialize, Serialize};
use shiro_domain::DeviceId;

use crate::ProtocolError;

/// Hybrid Logical Clock with strict lexicographical total order `(wall_ms, logical_u16, node_id)` (`Rule G-5(2)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Hlc {
    wall_ms: u64,
    logical_u16: u16,
    node_id: u128,
}

impl Hlc {
    /// Zero HLC watermark used for genesis/initial comparisons (`Rule D-9(2)`).
    pub const ZERO: Self = Self {
        wall_ms: 0,
        logical_u16: 0,
        node_id: 0,
    };

    /// Tier P-3 (`附录 C.3` `HLC::LOGICAL_MAX`): Rigidly coupled to `u16` bit width; MUST NOT be made configurable.
    pub const LOGICAL_MAX: u16 = u16::MAX;

    /// Constructs an `Hlc` from physical wall milliseconds, logical counter, and node identity.
    pub const fn new(wall_ms: u64, logical_u16: u16, node_id: DeviceId) -> Self {
        Self {
            wall_ms,
            logical_u16,
            node_id: node_id.as_u128(),
        }
    }

    /// Returns the physical wall-clock millisecond component.
    pub const fn wall_ms(self) -> u64 {
        self.wall_ms
    }

    /// Returns the 16-bit logical counter component.
    pub const fn logical(self) -> u16 {
        self.logical_u16
    }

    /// Returns the originating device identifier component.
    pub const fn node_id(self) -> DeviceId {
        DeviceId::from_u128(self.node_id)
    }

    /// Advances the HLC against an optional observed watermark and local wall clock (`Rule D-6(1)`).
    ///
    /// Implements 3-branch overflow carry into `wall_ms + 1` when `logical_u16 == Hlc::LOGICAL_MAX`.
    pub fn tick(
        watermark: Option<Hlc>,
        local_wall_ms: u64,
        local_node: DeviceId,
    ) -> Result<Hlc, ProtocolError> {
        match watermark {
            None => Ok(Self::new(local_wall_ms, 0, local_node)),
            Some(wm) if local_wall_ms > wm.wall_ms => Ok(Self::new(local_wall_ms, 0, local_node)),
            Some(wm) if wm.logical_u16 < Self::LOGICAL_MAX => {
                let next_logical = wm
                    .logical_u16
                    .checked_add(1)
                    .ok_or(ProtocolError::HlcOverflow)?;
                Ok(Self::new(wm.wall_ms, next_logical, local_node))
            }
            Some(wm) => {
                let next_wall = wm
                    .wall_ms
                    .checked_add(1)
                    .ok_or(ProtocolError::HlcOverflow)?;
                Ok(Self::new(next_wall, 0, local_node))
            }
        }
    }

    /// Encodes the HLC into a fixed 26-byte big-endian representation preserving total order.
    pub fn to_be_bytes(self) -> [u8; 26] {
        let [w0, w1, w2, w3, w4, w5, w6, w7] = self.wall_ms.to_be_bytes();
        let [l0, l1] = self.logical_u16.to_be_bytes();
        let [n0, n1, n2, n3, n4, n5, n6, n7, n8, n9, n10, n11, n12, n13, n14, n15] =
            self.node_id.to_be_bytes();
        [
            w0, w1, w2, w3, w4, w5, w6, w7, l0, l1, n0, n1, n2, n3, n4, n5, n6, n7, n8, n9, n10,
            n11, n12, n13, n14, n15,
        ]
    }

    /// Decodes an HLC from its 26-byte big-endian representation.
    pub fn try_from_be_bytes(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let arr: &[u8; 26] = bytes.try_into().map_err(|_| ProtocolError::InvalidHlcBytes {
            actual: bytes.len(),
        })?;
        let [w0, w1, w2, w3, w4, w5, w6, w7, l0, l1, node_bytes @ ..] = *arr;
        Ok(Self {
            wall_ms: u64::from_be_bytes([w0, w1, w2, w3, w4, w5, w6, w7]),
            logical_u16: u16::from_be_bytes([l0, l1]),
            node_id: u128::from_be_bytes(node_bytes),
        })
    }
}
