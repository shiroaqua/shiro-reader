//! Zero-I/O three-path Scoped Rebase and atomic `Prefix Checkpoint` `SnapshotEnd` landing
//! (`§1.4.3`, `Rule D-4`, `Rule D-5(1)-(4)`, `VETO-2.3`).

use std::collections::{BTreeMap, HashMap};

use shiro_domain::{BookId, BookTitle, ChainHash, CommandId, GroupId, TagId};
use shiro_protocol::{
    AppliedCommandReceipt, CommandEnvelope, Hlc, HistoricalCasManifestEntry, NonZeroServerSeq,
    SnapshotChunkPayload, ValidatedRuntimeConfig,
};
use shiro_sync_kernel::{Footprint, FootprintTopologyLookup};

use crate::{
    ClientEngineError,
    cas::LocalCasRegistry,
    db::{LocalWriteTx, write_db::SyncWriteTx},
    eviction::BookEvictionNotice,
    rebase::four_phase::FourPhaseWritePlan,
};

/// Zero-I/O 3-column live book directory topology provider (`&impl FootprintTopologyLookup`).
#[derive(Debug, Clone, Default)]
pub struct InMemoryTopologyView {
    pub book_directory: BTreeMap<BookId, (Option<GroupId>, BookTitle)>,
    pub books_by_tag: HashMap<TagId, Vec<BookId>>,
}

impl FootprintTopologyLookup for InMemoryTopologyView {
    fn live_books_in_group(&self, group_id: Option<GroupId>) -> Vec<(BookId, BookTitle)> {
        let _ = (&self.book_directory, group_id);
        todo!()
    }

    fn book_group_and_title(&self, book_id: BookId) -> Option<(Option<GroupId>, BookTitle)> {
        let _ = (&self.book_directory, book_id);
        todo!()
    }

    fn live_book_ids_with_tag(&self, tag_id: TagId) -> Vec<BookId> {
        let _ = (&self.books_by_tag, tag_id);
        todo!()
    }
}

/// Closed ADT modeling the deterministic Scoped Rebase and checkpoint landing paths (`Rule D-5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebasePath {
    /// Path ①: outbox head exact echo short-circuit, skipping `work_*` rewrite and UI diff.
    AckShortCircuit,
    /// Path ②: disjoint footprint symmetric pass-through writeback to `base_*` and `work_*`.
    DisjointPassThrough,
    /// Path ③: colliding fixpoint closure `(R, Q_replay)` scoped replay with zero disk I/O.
    CollidingScopedReplay,
    /// `Rule D-5(4)`: atomic `Prefix Checkpoint` `SnapshotEnd` landing.
    PrefixCheckpointLanded,
}

/// Summary emitted after a local replay, inbound delta rebase, or atomic checkpoint landing.
#[derive(Debug, Clone, PartialEq)]
pub struct RebaseOutcome {
    pub path_taken: RebasePath,
    pub evicted_to_inbox: Vec<CommandId>,
    pub affected_footprint: Footprint,
    pub eviction_notice: Option<BookEvictionNotice>,
}

/// Inbound server timeline delta validated for Scoped Rebase application.
#[derive(Debug, Clone, PartialEq)]
pub struct InboundServerDelta {
    pub server_seq: NonZeroServerSeq,
    pub event_id: CommandId,
    pub chain_hash: ChainHash,
    pub envelope: CommandEnvelope,
}

/// Staged `Prefix Checkpoint` bundle ready for single-transaction `SnapshotEnd` landing.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedCheckpointBundle {
    pub checkpoint_seq: NonZeroServerSeq,
    pub event_id_k: CommandId,
    pub chain_hash_k: ChainHash,
    pub max_hlc_k: Hlc,
    pub reconciled_commands: Vec<AppliedCommandReceipt>,
    pub historical_cas_manifests: Vec<HistoricalCasManifestEntry>,
    pub chunks: Vec<SnapshotChunkPayload>,
}

/// Write Path A work-only Path ③ replay (used after local compaction/eviction; zero `base_*` write!).
pub async fn execute_local_work_replay(
    tx: &mut LocalWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    seed_footprint: Footprint,
) -> Result<RebaseOutcome, ClientEngineError> {
    let _ = (
        tx,
        cas,
        cfg,
        seed_footprint,
        FourPhaseWritePlan::build_for_mutation,
        execute_remote_delta_rebase,
        land_prefix_checkpoint_atomic,
    );
    todo!()
}

/// Write Path B (`pub(crate)`): 3-path Scoped Rebase for inbound `ServerDelta` / `PushAck`.
pub(crate) async fn execute_remote_delta_rebase(
    tx: &mut SyncWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    delta: &InboundServerDelta,
) -> Result<RebaseOutcome, ClientEngineError> {
    let _ = (tx, cas, cfg, delta);
    todo!()
}

/// Write Path B (`pub(crate)`): Rule D-5(4) atomic `SnapshotEnd` landing after live CAS strong-gate.
pub(crate) async fn land_prefix_checkpoint_atomic(
    tx: &mut SyncWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    bundle: &StagedCheckpointBundle,
) -> Result<RebaseOutcome, ClientEngineError> {
    let _ = (tx, cas, cfg, bundle);
    todo!()
}
