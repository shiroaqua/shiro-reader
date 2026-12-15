//! Sync timeline cursor ADT and strongly-typed chain hash wrapper (`Rule G-5(1)`, `Rule D-8(2)`).

use serde::{Deserialize, Serialize};
pub use shiro_crypto::timeline::compute_genesis_chain_hash;
use shiro_domain::{ChainHash, CommandId};
use shiro_error_catalog::ErrorCode;

use crate::{NonZeroServerSeq, ServerSeq};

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

/// Computes the next cumulative BLAKE3 timeline chain hash (`Rule G-5(1)`).
///
/// `chain_hash_n = BLAKE3(prev || server_seq_be || event_id || canonical_envelope_bytes)`
pub fn compute_next_chain_hash(
    prev: ChainHash,
    server_seq: NonZeroServerSeq,
    event_id: CommandId,
    canonical_envelope_bytes: &[u8],
) -> ChainHash {
    shiro_crypto::timeline::compute_chain_step_bytes(
        prev,
        server_seq.to_be_bytes(),
        event_id,
        canonical_envelope_bytes,
    )
}
