//! Server-only projection metadata Toasty model (`projection_meta`).

use crate::scalars::{DbChainHash, DbHlc, DbServerSeq};

/// Tracks the server projection watermark (`projected_seq`, `projected_chain_hash`, `projected_max_hlc`).
#[derive(Debug, toasty::Model)]
#[table = "projection_meta"]
pub struct ProjectionMetaRecord {
    #[key]
    pub singleton_id: u32,
    pub projected_seq: DbServerSeq,
    pub projected_chain_hash: Option<DbChainHash>,
    pub projected_max_hlc: DbHlc,
}
