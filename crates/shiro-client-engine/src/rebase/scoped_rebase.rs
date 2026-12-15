//! Zero-I/O three-path Scoped Rebase and atomic `Prefix Checkpoint` `SnapshotEnd` landing
//! (`§1.4.3`, `Rule D-4`, `Rule D-5(1)-(4)`, `VETO-2.3`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use shiro_domain::{BookId, BookTitle, ChainHash, CommandId, GroupId, NonEmptyVec, TagId};
use shiro_protocol::{
    AppliedCommandReceipt, CommandEnvelope, Hlc, HistoricalCasManifestEntry, NonZeroServerSeq,
    SnapshotChunkPayload, TimelineCursor, ValidatedRuntimeConfig,
};
use shiro_sync_kernel::{
    CasLookup, Footprint, FootprintTopologyLookup, StateSliceId, compute_footprint,
};

use crate::{
    ClientEngineError,
    cas::LocalCasRegistry,
    dag::{FlatCausalDag, OutboxEdge, OutboxEntryMeta},
    db::{
        BaseSyncMetaState, LocalWriteTx, PersistedConflictInboxEntry, PersistedOutboxDep,
        PersistedOutboxRow, write_db::SyncWriteTx,
    },
    eviction::{BookEvictionNotice, BookEvictionReason},
};

/// Zero-I/O 3-column live book directory topology provider (`&impl FootprintTopologyLookup`).
#[derive(Debug, Clone, Default)]
pub struct InMemoryTopologyView {
    pub book_directory: BTreeMap<BookId, (Option<GroupId>, BookTitle)>,
    pub books_by_tag: HashMap<TagId, Vec<BookId>>,
}

impl FootprintTopologyLookup for InMemoryTopologyView {
    fn live_books_in_group(&self, group_id: Option<GroupId>) -> Vec<(BookId, BookTitle)> {
        self.book_directory
            .iter()
            .filter(|(_, (gid, _))| *gid == group_id)
            .map(|(&book_id, (_, title))| (book_id, title.clone()))
            .collect()
    }

    fn book_group_and_title(&self, book_id: BookId) -> Option<(Option<GroupId>, BookTitle)> {
        self.book_directory.get(&book_id).cloned()
    }

    fn live_book_ids_with_tag(&self, tag_id: TagId) -> Vec<BookId> {
        let mut ids = match self.books_by_tag.get(&tag_id) {
            Some(books) => books.clone(),
            None => Vec::new(),
        };
        ids.sort_unstable();
        ids.dedup();
        ids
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
    let _ = (execute_remote_delta_rebase, land_prefix_checkpoint_atomic);
    crate::rebase::scoped_paths::replay_outbox_onto_work_local(tx, cas, cfg, seed_footprint).await
}

/// Write Path B (`pub(crate)`): 3-path Scoped Rebase for inbound `ServerDelta` / `PushAck`.
pub(crate) async fn execute_remote_delta_rebase(
    tx: &mut SyncWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    delta: &InboundServerDelta,
) -> Result<RebaseOutcome, ClientEngineError> {
    crate::rebase::scoped_paths::execute_remote_delta_rebase_impl(tx, cas, cfg, delta).await
}

/// Write Path B (`pub(crate)`): Rule D-5(4) atomic `SnapshotEnd` landing after live CAS strong-gate.
pub(crate) async fn land_prefix_checkpoint_atomic(
    tx: &mut SyncWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    bundle: &StagedCheckpointBundle,
) -> Result<RebaseOutcome, ClientEngineError> {
    let before_book_status = tx.work_write().load_work_book_archive_status().await?;
    let before_groups: BTreeMap<GroupId, _> = tx
        .work_write()
        .load_work_group_tree()
        .await?
        .into_iter()
        .map(|g| (g.id, g))
        .collect();
    let before_book_ids: BTreeSet<BookId> = before_book_status.keys().copied().collect();
    let before_active_book_ids: BTreeSet<BookId> = before_book_status
        .iter()
        .filter(|(_, (gid, archived))| {
            !*archived
                && !gid.is_some_and(|g| crate::rebase::scoped_paths::is_group_eff_archived(g, &before_groups))
        })
        .map(|(&id, _)| id)
        .collect();
    let prev_meta = tx.base_read().load_sync_meta().await?;
    let (remaining_rows, mut evicted_to_inbox) =
        reconcile_checkpoint_outbox(tx, &bundle.reconciled_commands, cfg).await?;

    tx.base_write().replace_base_from_checkpoint_chunked(&bundle.chunks, cfg).await?;
    let new_base_max_hlc = prev_meta.base_max_hlc.max(bundle.max_hlc_k);
    let new_cursor = TimelineCursor::At {
        server_seq: bundle.checkpoint_seq,
        event_id: bundle.event_id_k,
        chain_hash: bundle.chain_hash_k,
    };
    tx.base_write().update_sync_meta(&BaseSyncMetaState { server_id: prev_meta.server_id, cursor: new_cursor, base_max_hlc: new_base_max_hlc }).await?;

    let missing_cas: Vec<HistoricalCasManifestEntry> = bundle.historical_cas_manifests.iter().filter(|e| cas.lookup(e.file_hash).is_none()).cloned().collect();
    if !missing_cas.is_empty() {
        tx.work_write().upsert_pending_historical_cas(&missing_cas, cfg).await?;
    }

    let mut sync_state = tx.work_write().load_sync_state().await?;
    if new_base_max_hlc > sync_state.hlc_watermark {
        sync_state.hlc_watermark = new_base_max_hlc;
        tx.work_write().save_sync_state(&sync_state).await?;
    }

    tx.work_write().clear_and_reset_work_from_snapshot_chunked(&bundle.chunks, cfg).await?;

    let mut replay_slices = BTreeSet::new();
    if !remaining_rows.is_empty() {
        let base_topo = crate::rebase::scoped_paths::build_topology_from_base(&mut tx.base_read(), cfg).await?;
        let mut seed_fp = Footprint::default();
        for row in &remaining_rows {
            seed_fp.slices.extend(compute_footprint(&row.envelope.command, &base_topo).slices);
        }
        let replay_out = crate::rebase::scoped_paths::replay_outbox_onto_work_sync(tx, cas, cfg, seed_fp).await?;
        evicted_to_inbox.extend(replay_out.evicted_to_inbox);
        replay_slices.extend(replay_out.affected_footprint.slices);
    }

    let after_book_status = tx.work_write().load_work_book_archive_status().await?;
    let after_groups: BTreeMap<GroupId, _> = tx
        .work_write()
        .load_work_group_tree()
        .await?
        .into_iter()
        .map(|g| (g.id, g))
        .collect();
    let after_book_ids: BTreeSet<BookId> = after_book_status.keys().copied().collect();
    let mut removed: Vec<BookId> = before_book_ids.iter().filter(|id| !after_book_ids.contains(*id)).copied().collect();
    let newly_archived: Vec<BookId> = before_active_book_ids
        .iter()
        .filter(|id| {
            after_book_status.get(*id).is_some_and(|(gid, archived)| {
                *archived
                    || gid.is_some_and(|g| crate::rebase::scoped_paths::is_group_eff_archived(g, &after_groups))
            })
        })
        .copied()
        .collect();
    let eviction_notice = if !removed.is_empty() {
        removed.extend(newly_archived);
        NonEmptyVec::try_from_vec(removed)
            .ok()
            .map(|book_ids| BookEvictionNotice { book_ids, reason: BookEvictionReason::CheckpointRemoved })
    } else {
        NonEmptyVec::try_from_vec(newly_archived)
            .ok()
            .map(|book_ids| BookEvictionNotice { book_ids, reason: BookEvictionReason::EffectivelyArchived })
    };

    let mut affected_footprint = Footprint { slices: BTreeSet::from([StateSliceId::GroupTree, StateSliceId::TagTree]) };
    affected_footprint.slices.extend(before_book_ids.iter().chain(after_book_ids.iter()).copied().map(StateSliceId::BookSlice));
    affected_footprint.slices.extend(replay_slices);

    Ok(RebaseOutcome { path_taken: RebasePath::PrefixCheckpointLanded, evicted_to_inbox, affected_footprint, eviction_notice })
}

async fn reconcile_checkpoint_outbox(
    tx: &mut SyncWriteTx<'_>,
    receipts: &[AppliedCommandReceipt],
    cfg: &ValidatedRuntimeConfig,
) -> Result<(Vec<PersistedOutboxRow>, Vec<CommandId>), ClientEngineError> {
    let mut rows = tx.work_write().load_all_outbox_rows().await?;
    rows.sort_by_key(|r| r.local_seq);
    let deps = tx.work_write().load_all_outbox_deps().await?;
    let dag = build_outbox_dag(&rows, &deps);

    let mut acked_ids = BTreeSet::new();
    let mut removed_ids = BTreeSet::new();
    for receipt in receipts {
        if let AppliedCommandReceipt::Accepted { command_id, .. } = receipt && dag.get_by_cmd(*command_id).is_some() {
            acked_ids.insert(*command_id);
            removed_ids.insert(*command_id);
        }
    }

    let mut evicted_set = BTreeSet::new();
    let mut evicted_to_inbox = Vec::new();
    let mut inbox_entries = Vec::new();
    for receipt in receipts {
        if let AppliedCommandReceipt::Rejected { command_id, code } = receipt
            && dag.get_by_cmd(*command_id).is_some()
            && !acked_ids.contains(command_id)
        {
            for eid in dag.plan_hard_precondition_eviction(&[*command_id]).evicted_cmd_ids {
                if !acked_ids.contains(&eid) {
                    removed_ids.insert(eid);
                    if evicted_set.insert(eid) {
                        evicted_to_inbox.push(eid);
                        if let Some(ev) = dag.get_by_cmd(eid) {
                            inbox_entries.push(PersistedConflictInboxEntry {
                                command_id: eid,
                                error_code: *code,
                                envelope: ev.envelope.clone(),
                                detected_at: ev.envelope.occurred_at,
                            });
                        }
                    }
                }
            }
        }
    }

    if removed_ids.is_empty() {
        return Ok((rows, evicted_to_inbox));
    }

    let mut kept_rows = Vec::new();
    let mut kept_deps = Vec::new();
    for row in &rows {
        if removed_ids.contains(&row.command_id) {
            if deps.iter().any(|d| d.child_cmd_id == row.command_id) {
                tx.work_write().replace_outbox_deps(row.command_id, &[]).await?;
            }
            continue;
        }
        let mut touched = false;
        let mut child_deps = Vec::new();
        for &dep in deps.iter().filter(|d| d.child_cmd_id == row.command_id) {
            if removed_ids.contains(&dep.parent_cmd_id) { touched = true; } else { child_deps.push(dep); }
        }
        if touched {
            tx.work_write().replace_outbox_deps(row.command_id, &child_deps).await?;
        }
        kept_deps.extend(child_deps);
        kept_rows.push(row.clone());
    }

    let rem_vec: Vec<CommandId> = removed_ids.iter().copied().collect();
    tx.work_write().delete_outbox_rows_chunked(&rem_vec, cfg).await?;

    let mut kept_dag = build_outbox_dag(&kept_rows, &kept_deps);
    let _unlocked = kept_dag.recompute_readiness_fixpoint();
    for row in &mut kept_rows {
        if let Some(meta) = kept_dag.get_by_cmd(row.command_id) && meta.status != row.status {
            row.status = meta.status.clone();
            tx.work_write().upsert_outbox_row(row).await?;
        }
    }
    if !inbox_entries.is_empty() {
        tx.work_write().upsert_conflict_inbox_entries(&inbox_entries).await?;
    }
    Ok((kept_rows, evicted_to_inbox))
}

fn build_outbox_dag(rows: &[PersistedOutboxRow], deps: &[PersistedOutboxDep]) -> FlatCausalDag {
    FlatCausalDag::from_persisted(
        rows.iter().map(|r| OutboxEntryMeta {
            command_id: r.command_id, local_seq: r.local_seq, status: r.status.clone(), ever_sent: r.ever_sent,
            hlc: r.hlc, occurred_at: r.envelope.occurred_at, envelope: r.envelope.clone(),
        }),
        deps.iter().map(|d| OutboxEdge { parent_cmd_id: d.parent_cmd_id, child_cmd_id: d.child_cmd_id, dep_kind: d.dep_kind }),
    )
}
