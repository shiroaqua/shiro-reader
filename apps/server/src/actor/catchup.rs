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

use std::collections::BTreeSet;

use shiro_domain::{BookId, ChainHash, CommandId, Timestamp};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    AppliedCommandReceipt, ChunkIndex, HistoricalCasManifestEntry, Hlc, LibraryCommand,
    NonZeroServerSeq, ServerSeq, ServerWsFrame, TimelineCursor, ValidatedRuntimeConfig,
};
use shiro_sync_kernel::CasLookup;
use shiro_telemetry::{ProjectedWatermark, ServerLsmSnapshot};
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

impl CatchUpPlan {
    /// Returns the authoritative head cursor captured at Gate ② for sequencing live broadcasts.
    #[must_use]
    pub(crate) const fn head_cursor(&self) -> TimelineCursor {
        match self {
            Self::PathAIncremental { head_cursor, .. }
            | Self::PathBPrefixCheckpoint { head_cursor, .. } => *head_cursor,
        }
    }
}

/// Rule D-8(2)-(3): Evaluates Gate ③ (`TimelineDiverged`) and selects Path A vs Path B.
#[cfg(test)]
pub(crate) fn plan_catchup_after_gate2(
    after_cursor: TimelineCursor,
    ever_sent_cmd_ids: &[CommandId],
    pinned_anchor: PinnedWatermarkAnchor,
    lsm_snapshot: &ServerLsmSnapshot,
    cas_registry: &CasRegistry,
    cfg: &ValidatedRuntimeConfig,
    server_now_ms: Timestamp,
) -> Result<CatchUpPlan, ServerError> {
    let anchor_with_tombs = Gate2Anchor { anchor: pinned_anchor, tombstoned_book_ids: None };
    plan_catchup_after_gate2_with_tombstones(
        after_cursor,
        ever_sent_cmd_ids,
        anchor_with_tombs,
        lsm_snapshot,
        cas_registry,
        cfg,
        server_now_ms,
    )
}

/// Pinned projection watermark together with optional pre-extracted `T_K` book tombstones.
pub(crate) struct Gate2Anchor<'a> {
    pub(crate) anchor: PinnedWatermarkAnchor,
    pub(crate) tombstoned_book_ids: Option<&'a [BookId]>,
}

/// Rule D-8(2)-(3): Evaluates Gate ③ (`TimelineDiverged`) and selects Path A vs Path B using
/// pre-extracted `T_K` book tombstones when available so `Path B` avoids scanning `ks_event_log`.
pub(crate) fn plan_catchup_after_gate2_with_tombstones(
    after_cursor: TimelineCursor,
    ever_sent_cmd_ids: &[CommandId],
    pinned: Gate2Anchor<'_>,
    lsm_snapshot: &ServerLsmSnapshot,
    cas_registry: &CasRegistry,
    cfg: &ValidatedRuntimeConfig,
    server_now_ms: Timestamp,
) -> Result<CatchUpPlan, ServerError> {
    let pinned_anchor = pinned.anchor;
    let tombstoned_book_ids = pinned.tombstoned_book_ids;
    let head_cursor = lsm_snapshot.read_head_state()?.head_cursor;
    let head_seq = head_cursor.server_seq().as_u64();

    // Gate ③: O(1) prefix chain verification (Rule D-8(2)).
    if let TimelineCursor::At { server_seq, event_id, chain_hash } = after_cursor {
        if server_seq.get() > head_seq {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::TimelineDiverged });
        }
        let Some(ev) = lsm_snapshot.get_event(server_seq)? else {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::TimelineDiverged });
        };
        if ev.event_id != event_id || ev.chain_hash != chain_hash {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::TimelineDiverged });
        }
    }

    // Rule D-8(3): Path B iff K > after_seq && (after_seq == 0 || lag > threshold).
    let after_seq_u64 = after_cursor.server_seq().as_u64();
    let lag = head_seq.saturating_sub(after_seq_u64);
    if let ProjectedWatermark::At {
        projected_seq: checkpoint_seq,
        projected_chain_hash: chain_hash_k,
    } = pinned_anchor.watermark
        && checkpoint_seq.get() > after_seq_u64
        && (after_seq_u64 == 0 || lag > cfg.checkpoint_lag_threshold())
    {
        let Some(ev_k) = lsm_snapshot.get_event(checkpoint_seq)? else {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted });
        };
        if ev_k.chain_hash != chain_hash_k {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted });
        }
        let reconciled_commands = lsm_snapshot
            .collect_reconciled_commands_at_checkpoint(ever_sent_cmd_ids, checkpoint_seq)?;
        let historical_cas_manifests = match tombstoned_book_ids {
            Some(ids) => collect_historical_cas_manifests_from_tombstones(
                lsm_snapshot,
                cas_registry,
                ids,
            )?,
            None => collect_historical_cas_manifests(
                lsm_snapshot,
                cas_registry,
                checkpoint_seq,
                cfg,
            )?,
        };
        return Ok(CatchUpPlan::PathBPrefixCheckpoint {
            checkpoint_seq,
            event_id_k: ev_k.event_id,
            chain_hash_k,
            max_hlc_k: pinned_anchor.max_hlc,
            head_cursor,
            reconciled_commands,
            historical_cas_manifests,
            server_now_ms,
        });
    }

    Ok(CatchUpPlan::PathAIncremental { after_cursor, head_cursor, server_now_ms })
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
    match plan {
        CatchUpPlan::PathAIncremental { after_cursor, head_cursor, server_now_ms } => {
            pinned_tx.finish().await?;
            let start_after = after_cursor.server_seq().max(after_seq);
            stream_deltas_range(
                &lsm_snapshot,
                start_after,
                head_cursor.server_seq(),
                cfg,
                outbound_tx,
                server_now_ms,
            )
            .await?;
            send_frame(outbound_tx, ServerWsFrame::CaughtUp { head_cursor, server_now_ms }).await
        }
        CatchUpPlan::PathBPrefixCheckpoint {
            checkpoint_seq,
            event_id_k,
            chain_hash_k,
            max_hlc_k,
            head_cursor,
            reconciled_commands,
            mut historical_cas_manifests,
            server_now_ms,
        } => {
            let mut pinned_tx = pinned_tx;
            let tombstoned_book_ids: BTreeSet<BookId> =
                pinned_tx.collect_tombstoned_book_ids().await?.into_iter().collect();
            historical_cas_manifests.retain(|entry| tombstoned_book_ids.contains(&entry.book_id));
            let chunks = pinned_tx.export_snapshot_chunks(cfg).await?;
            pinned_tx.finish().await?;

            send_frame(
                outbound_tx,
                ServerWsFrame::SnapshotBegin {
                    checkpoint_seq,
                    event_id_k,
                    chain_hash_k,
                    max_hlc_k,
                    reconciled_commands,
                    historical_cas_manifests,
                    server_now_ms,
                },
            )
            .await?;

            for (idx, payload) in chunks.into_iter().enumerate() {
                let chunk_num = u32::try_from(idx).map_err(|_| ServerError::ProtocolRejection {
                    code: ErrorCode::CommonInternalServerError,
                })?;
                send_frame(
                    outbound_tx,
                    ServerWsFrame::SnapshotChunk {
                        chunk_index: ChunkIndex::new(chunk_num),
                        payload,
                    },
                )
                .await?;
            }

            send_frame(
                outbound_tx,
                ServerWsFrame::SnapshotEnd { checkpoint_seq, event_id_k, chain_hash_k },
            )
            .await?;

            let checkpoint_server_seq = checkpoint_seq.as_server_seq();
            let head_seq = head_cursor.server_seq();
            if head_seq > checkpoint_server_seq {
                stream_deltas_range(
                    &lsm_snapshot,
                    checkpoint_server_seq,
                    head_seq,
                    cfg,
                    outbound_tx,
                    server_now_ms,
                )
                .await?;
            }

            send_frame(outbound_tx, ServerWsFrame::CaughtUp { head_cursor, server_now_ms }).await
        }
    }
}

fn collect_historical_cas_manifests_from_tombstones(
    lsm_snapshot: &ServerLsmSnapshot,
    cas_registry: &CasRegistry,
    tombstoned_book_ids: &[BookId],
) -> Result<Vec<HistoricalCasManifestEntry>, ServerError> {
    if tombstoned_book_ids.is_empty() {
        return Ok(Vec::new());
    }
    let records = lsm_snapshot.get_book_catalog_snapshots_batch(tombstoned_book_ids)?;
    let mut manifests = Vec::with_capacity(records.len());
    for rec in records {
        if let Some((book_type, file_size)) = CasLookup::lookup(cas_registry, rec.file_hash) {
            manifests.push(HistoricalCasManifestEntry {
                book_id: rec.book_id,
                file_hash: rec.file_hash,
                book_type,
                file_size,
            });
        }
    }
    Ok(manifests)
}

fn collect_historical_cas_manifests(
    lsm_snapshot: &ServerLsmSnapshot,
    cas_registry: &CasRegistry,
    checkpoint_seq: NonZeroServerSeq,
    cfg: &ValidatedRuntimeConfig,
) -> Result<Vec<HistoricalCasManifestEntry>, ServerError> {
    let page_size = cfg.relational_batch_chunk_size();
    let end_seq = checkpoint_seq.as_server_seq();
    let mut cursor_seq = ServerSeq::ZERO;
    let mut deleted_book_ids = BTreeSet::new();
    while cursor_seq < end_seq {
        let events = lsm_snapshot.scan_events_range(cursor_seq, end_seq, page_size)?;
        if events.is_empty() {
            break;
        }
        let prev_cursor = cursor_seq;
        for ev in events {
            if let LibraryCommand::DeleteBook { book_id } = ev.envelope.command {
                deleted_book_ids.insert(book_id);
            }
            cursor_seq = ev.server_seq.as_server_seq();
        }
        if cursor_seq <= prev_cursor {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted });
        }
    }
    if deleted_book_ids.is_empty() {
        return Ok(Vec::new());
    }
    let candidate_ids: Vec<BookId> = deleted_book_ids.into_iter().collect();
    let records = lsm_snapshot.get_book_catalog_snapshots_batch(&candidate_ids)?;
    let mut manifests = Vec::with_capacity(records.len());
    for rec in records {
        if let Some((book_type, file_size)) = CasLookup::lookup(cas_registry, rec.file_hash) {
            manifests.push(HistoricalCasManifestEntry {
                book_id: rec.book_id,
                file_hash: rec.file_hash,
                book_type,
                file_size,
            });
        }
    }
    Ok(manifests)
}

async fn send_frame(
    outbound_tx: &mpsc::Sender<ServerWsFrame>,
    frame: ServerWsFrame,
) -> Result<(), ServerError> {
    outbound_tx
        .send(frame)
        .await
        .map_err(|_| ServerError::ActorChannelClosed { actor: "ws_outbound" })
}

async fn stream_deltas_range(
    lsm_snapshot: &ServerLsmSnapshot,
    start_after_seq: ServerSeq,
    end_seq_inclusive: ServerSeq,
    cfg: &ValidatedRuntimeConfig,
    outbound_tx: &mpsc::Sender<ServerWsFrame>,
    server_now_ms: Timestamp,
) -> Result<(), ServerError> {
    let page_size = cfg.relational_batch_chunk_size();
    let mut cursor_seq = start_after_seq;
    while cursor_seq < end_seq_inclusive {
        let events = lsm_snapshot.scan_events_range(cursor_seq, end_seq_inclusive, page_size)?;
        if events.is_empty() {
            break;
        }
        let prev_cursor = cursor_seq;
        for ev in events {
            let next_cursor = ev.server_seq.as_server_seq();
            send_frame(
                outbound_tx,
                ServerWsFrame::ServerDelta {
                    server_seq: ev.server_seq,
                    event_id: ev.event_id,
                    chain_hash: ev.chain_hash,
                    envelope: ev.envelope,
                    server_now_ms,
                },
            )
            .await?;
            cursor_seq = next_cursor;
        }
        if cursor_seq <= prev_cursor {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted });
        }
    }
    Ok(())
}
