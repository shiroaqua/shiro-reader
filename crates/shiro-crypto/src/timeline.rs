//! Domain-separated BLAKE3 primitives for the Rule G-5(1) timeline hash chain.

use shiro_domain::{ChainHash, CommandId, ServerId, UserId};

/// Tier P-2 (`附录 C.2`): Global unique domain tag for genesis timeline chain hash.
pub const TIMELINE_CHAIN_DOMAIN_TAG: &[u8] = b"shiro-timeline-chain";

/// Rule G-5(1): `chain_hash_0 = BLAKE3(TIMELINE_CHAIN_DOMAIN_TAG || server_id || user_id)`
pub fn compute_genesis_chain_hash(server_id: ServerId, user_id: UserId) -> ChainHash {
    let _ = (
        TIMELINE_CHAIN_DOMAIN_TAG,
        blake3::Hasher::new,
        server_id,
        user_id,
    );
    todo!()
}

/// Rule G-5(1) low-level primitive invoked by `shiro_protocol::timeline::compute_next_chain_hash`:
/// `chain_hash_n = BLAKE3(prev || server_seq_be || event_id || canonical_envelope_bytes)`
pub fn compute_chain_step_bytes(
    prev: ChainHash,
    server_seq_be: [u8; 8],
    event_id: CommandId,
    canonical_envelope_bytes: &[u8],
) -> ChainHash {
    let _ = (prev, server_seq_be, event_id, canonical_envelope_bytes);
    todo!()
}
