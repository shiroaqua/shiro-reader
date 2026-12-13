//! Three-gate catch-up planner and adaptive Path A / Path B frame streamer
//! (`§1.2.2`, `Rule D-8(1)-(3)`, `VETO-6.3`).
//!
//! Enforces the mandatory catch-up sequence before streaming frames to a subscribed session:
//! - Budget pre-check: rejects `ever_sent_cmd_ids.len() > cfg.max_unacked_ever_sent().get()`
//!   with `ErrorCode::SubscribeBudgetExceeded`.
//! - Gate ① (`Device Connection Fencing`): revokes any prior active session for `(user_id,
//!   device_id)` with `ErrorCode::DeviceFenced` and resets `SessionDriftLatch::initial()`.
//! - Gate ② (`Reverse Lock-Free Snapshot`): pins projection watermark `K` via
//!   [`crate::db::projection_db::ProjectionReadTx::pin_watermark_first`] before capturing
//!   `ServerLsmStore::snapshot()`, guaranteeing `0 <= K <= head_seq`.
//! - Gate ③ (`O(1) Prefix Chain Verification`): validates `TimelineCursor::try_from_wire` and
//!   point-checks `ServerLsmSnapshot::get_event(after_seq)`, rejecting divergence with
//!   `ErrorCode::TimelineDiverged`.

use shiro_domain::{ChainHash, CommandId, Timestamp};
use shiro_protocol::{
    AppliedCommandReceipt, HistoricalCasManifestEntry, Hlc, NonZeroServerSeq, ServerSeq,
    ServerWsFrame, TimelineCursor, ValidatedRuntimeConfig,
};
use shiro_telemetry::ServerLsmSnapshot;
use tokio::sync::mpsc;

use crate::{
    ServerError,
    cas::CasRegistry,
    db::projection_db::{PinnedProjectionTx, PinnedWatermarkAnchor},
};

/// Pure domain/protocol catch-up plan (zero `Db*` / `toasty` types; publicly re-exported via
/// `actor::CatchUpPlan`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatchUpPlan {
    PathAIncremental {
        after_cursor: TimelineCursor,
        head_cursor: TimelineCursor,
        server_now_ms: Timestamp,
    },
    PathBPrefixCheckpoint {
        checkpoint_seq: NonZeroServerSeq,
        event_id_k: CommandId,
        chain_hash_k: ChainHash,
        max_hlc_k: Hlc,
        head_cursor: TimelineCursor,
        reconciled_commands: Vec<AppliedCommandReceipt>,
        historical_cas_manifests: Vec<HistoricalCasManifestEntry>,
        server_now_ms: Timestamp,
    },
}

/// Rule D-8(2)-(3): Evaluates Gate ③ (`TimelineDiverged`) and selects Path A vs Path B.
pub(crate) fn plan_catchup_after_gate2(
    after_cursor: TimelineCursor,
    ever_sent_cmd_ids: &[CommandId],
    pinned_anchor: PinnedWatermarkAnchor,
    lsm_snapshot: &ServerLsmSnapshot,
    cas_registry: &CasRegistry,
    cfg: &ValidatedRuntimeConfig,
    server_now_ms: Timestamp,
) -> Result<CatchUpPlan, ServerError> {
    let _ = (
        after_cursor,
        ever_sent_cmd_ids,
        pinned_anchor,
        lsm_snapshot,
        cas_registry,
        cfg,
        server_now_ms,
    );
    todo!()
}

/// Streams Path A (`ServerDelta* -> CaughtUp`) or Path B
/// (`SnapshotBegin -> SnapshotChunk* -> SnapshotEnd -> Tail -> CaughtUp`),
/// releasing [`PinnedProjectionTx`] immediately on Path A or right after `SnapshotChunk*` on
/// Path B.
pub(crate) async fn stream_catchup_frames(
    plan: CatchUpPlan,
    pinned_tx: PinnedProjectionTx<'_>,
    lsm_snapshot: ServerLsmSnapshot,
    cfg: &ValidatedRuntimeConfig,
    outbound_tx: &mpsc::Sender<ServerWsFrame>,
    after_seq: ServerSeq,
) -> Result<(), ServerError> {
    let _ = (pinned_tx, lsm_snapshot, cfg, outbound_tx, after_seq);
    match plan {
        CatchUpPlan::PathAIncremental {
            after_cursor,
            head_cursor,
            server_now_ms,
        } => {
            let _ = (after_cursor, head_cursor, server_now_ms);
            todo!()
        }
        CatchUpPlan::PathBPrefixCheckpoint {
            checkpoint_seq,
            event_id_k,
            chain_hash_k,
            max_hlc_k,
            head_cursor,
            reconciled_commands,
            historical_cas_manifests,
            server_now_ms,
        } => {
            let _ = (
                checkpoint_seq,
                event_id_k,
                chain_hash_k,
                max_hlc_k,
                head_cursor,
                reconciled_commands,
                historical_cas_manifests,
                server_now_ms,
            );
            todo!()
        }
    }
}
