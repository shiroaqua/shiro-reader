//! Domain-separated BLAKE3 primitives for the Rule G-5(1) timeline hash chain.

use protocol::{ChainHash, CommandId, NonZeroServerSeq, ServerId, UserId};

/// Tier P-2 (`附录 C.2`): Global unique domain tag for genesis timeline chain hash.
pub const TIMELINE_CHAIN_DOMAIN_TAG: &[u8] = b"shiro-timeline-chain";

/// Rule G-5(1): `chain_hash_0 = BLAKE3(TIMELINE_CHAIN_DOMAIN_TAG || server_id || user_id)`
pub fn compute_genesis_chain_hash(server_id: ServerId, user_id: UserId) -> ChainHash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(TIMELINE_CHAIN_DOMAIN_TAG);
    hasher.update(server_id.into_inner().as_bytes());
    hasher.update(user_id.into_inner().as_bytes());
    ChainHash::from_bytes(*hasher.finalize().as_bytes())
}

/// Rule G-5(1) low-level primitive invoked by [`compute_next_chain_hash`]:
/// `chain_hash_n = BLAKE3(prev || server_seq_be || event_id || canonical_envelope_bytes)`
pub fn compute_chain_step_bytes(
    prev: ChainHash,
    server_seq_be: [u8; 8],
    event_id: CommandId,
    canonical_envelope_bytes: &[u8],
) -> ChainHash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(prev.as_bytes());
    hasher.update(&server_seq_be);
    hasher.update(event_id.into_inner().as_bytes());
    hasher.update(canonical_envelope_bytes);
    ChainHash::from_bytes(*hasher.finalize().as_bytes())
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
    compute_chain_step_bytes(
        prev,
        server_seq.to_be_bytes(),
        event_id,
        canonical_envelope_bytes,
    )
}
