//! Clock-Heal four-line defenses and drift-gate reset transactions
//! (`§1.2.2`, `Rule D-6(1)-(2)`, `Rule D-7(1)-(5)`, `Appendix C.1 / C.3`).
//!
//! 1. **Defense 1 (`MonotonicServerClockAnchor`)**: Monotonically extrapolates authoritative
//!    server wall time from `(anchor_server_now_ms, anchor_mono)` refreshed on
//!    `CaughtUp`, `ClockDriftPaused`, `Pong`, and `ReadingPulseAck`.
//! 2. **Defense 2 (`evaluate_pre_send_drift_gate`)**: Pure pre-send gate under
//!    `ValidatedRuntimeConfig::max_clock_drift()` and `MAX_UNACKED_EVER_SENT` that handles
//!    self-clearing, `B_sent` vs `B_new_valid` splitting, and never marks over-drift unsent
//!    entries as `ever_sent = true`.
//! 3. **Defense 3 (`apply_clock_drift_paused_fence`, `apply_caught_up_fence`)**: Strictly
//!    `pub(crate)` Write Path B fence transactions that safely transition `InFlight -> Queued`
//!    and reset `ever_sent = false` on the over-drift strict suffix.
//! 4. **Defense 4 (`run_clock_heal_restamp_tx`)**: Strictly `pub(crate)` Write Path B 3-step
//!    atomic Clock-Heal Re-stamp transaction bound to the non-configurable `Hlc::LOGICAL_MAX`,
//!    preserving `<= last_sent_idx` bit-for-bit, re-stamping only the strict suffix, triggering
//!    Path 3 `work_*` rebuild as needed, and returning an optional `PauseEpoch` for `ResumePush`.

use std::collections::{HashMap, HashSet};

use shiro_domain::{CommandId, DeviceId, Timestamp};
use shiro_protocol::{
    CommandEnvelope, DepKind, Hlc, OutboxStatus, PauseEpoch, PushBatchId, TimelineCursor,
    ValidatedRuntimeConfig,
};
use shiro_sync_kernel::{Footprint, compute_footprint};
use tokio::time::Instant;

use crate::{
    ClientEngineError,
    cas::LocalCasRegistry,
    dag::{FlatCausalDag, OutboxEdge, OutboxEntryMeta},
    db::{PersistedOutboxDep, PersistedOutboxRow, SyncRuntimeMetaState, write_db::SyncWriteTx},
    rebase::RebaseOutcome,
};

/// Rule D-7(1): Monotonic server clock anchor updated from
/// `CaughtUp`/`ClockDriftPaused`/`Pong`/`ReadingPulseAck`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonotonicServerClockAnchor {
    anchor_server_now_ms: Timestamp,
    anchor_mono: Instant,
}

impl MonotonicServerClockAnchor {
    /// Captures an initial authoritative server timestamp paired with a local monotonic instant.
    pub const fn new(server_now_ms: Timestamp, mono_now: Instant) -> Self {
        Self {
            anchor_server_now_ms: server_now_ms,
            anchor_mono: mono_now,
        }
    }

    /// Refreshes the anchor with a newly observed authoritative server timestamp.
    pub fn refresh(&mut self, server_now_ms: Timestamp, mono_now: Instant) {
        self.anchor_server_now_ms = server_now_ms;
        self.anchor_mono = mono_now;
    }

    /// Monotonically extrapolates the estimated authoritative server wall time at `mono_now`.
    pub fn estimated_server_now(&self, mono_now: Instant) -> Timestamp {
        let elapsed_ms =
            i64::try_from(mono_now.saturating_duration_since(self.anchor_mono).as_millis())
                .unwrap_or(i64::MAX);
        Timestamp::from_millis(
            self.anchor_server_now_ms
                .as_millis()
                .saturating_add(elapsed_ms),
        )
    }
}

/// Rule D-7(2): Closed ADT for the deterministic outcome of `Pre-Send Local Drift Gate`.
#[derive(Debug, Clone, PartialEq)]
pub enum PreSendDriftDecision {
    /// No ready push candidates exist and no drift state transition is needed.
    IdleNoCandidates,
    /// Local drift pause can be cleared automatically with no remaining blocked work.
    SelfClearedDriftPause,
    /// Eligible push batch (`B_sent` and/or `B_new_valid`) ready for dispatch.
    SendBatch {
        batch_id: PushBatchId,
        newly_marked_ever_sent: Vec<CommandId>,
        envelopes: Vec<CommandEnvelope>,
    },
    /// Over-drift unsent candidates remain; enter local drift-paused state without marking
    /// them `ever_sent = true`.
    EnterLocalDriftPaused,
}

/// Rule D-7(5): Closed ADT for the deterministic outcome of 3-step `Clock-Heal Re-stamp`.
#[derive(Debug, Clone, PartialEq)]
pub enum ClockHealOutcome {
    /// Drift has not converged within `MAX_CLOCK_DRIFT` or none of progress conditions
    /// `(a)/(b)/(c)` hold.
    NotEligible,
    /// Strict suffix was re-stamped atomically and optional Path 3 `work_*` rebuild completed.
    Healed {
        restamped_count: usize,
        resume_push_epoch: Option<PauseEpoch>,
        cleared_local_pause: bool,
        rebase_outcome: Option<RebaseOutcome>,
    },
}

fn is_ever_sent(entry: &OutboxEntryMeta) -> bool {
    entry.ever_sent
        || matches!(
            entry.status,
            OutboxStatus::InFlight { .. } | OutboxStatus::Queued { ever_sent: true }
        )
}

fn row_is_ever_sent(row: &PersistedOutboxRow) -> bool {
    row.ever_sent
        || matches!(
            row.status,
            OutboxStatus::InFlight { .. } | OutboxStatus::Queued { ever_sent: true }
        )
}

fn max_allowed_wall_ms(server_now: Timestamp, cfg: &ValidatedRuntimeConfig) -> u64 {
    let server_now_ms = u64::try_from(server_now.as_millis()).unwrap_or(0);
    let max_drift_ms = u64::try_from(cfg.max_clock_drift().get().as_millis()).unwrap_or(u64::MAX);
    server_now_ms.saturating_add(max_drift_ms)
}

fn filter_valid_b_new(
    dag: &FlatCausalDag,
    b_new: Vec<OutboxEntryMeta>,
    max_allowed_ms: u64,
) -> Vec<OutboxEntryMeta> {
    let is_drifted = |hlc: Hlc| hlc.wall_ms() > max_allowed_ms;
    let mut excluded = HashSet::new();
    let mut b_new_valid = Vec::with_capacity(b_new.len());
    for entry in b_new {
        let parent_excluded = dag.parents_of(entry.command_id).iter().any(|&(pid, _)| {
            excluded.contains(&pid)
                || dag
                    .get_by_cmd(pid)
                    .is_some_and(|parent| !is_ever_sent(parent) && is_drifted(parent.hlc))
        });
        if is_drifted(entry.hlc) || parent_excluded {
            excluded.insert(entry.command_id);
        } else {
            b_new_valid.push(entry);
        }
    }
    b_new_valid
}

fn has_non_empty_b_push(
    rows: &[PersistedOutboxRow],
    deps: &[PersistedOutboxDep],
    cfg: &ValidatedRuntimeConfig,
    max_allowed_ms: u64,
) -> bool {
    let dag = FlatCausalDag::from_persisted(
        rows.iter().map(|row| OutboxEntryMeta {
            command_id: row.command_id,
            local_seq: row.local_seq,
            status: row.status.clone(),
            ever_sent: row.ever_sent,
            hlc: row.hlc,
            occurred_at: row.envelope.occurred_at,
            envelope: row.envelope.clone(),
        }),
        deps.iter().map(|dep| OutboxEdge {
            parent_cmd_id: dep.parent_cmd_id,
            child_cmd_id: dep.child_cmd_id,
            dep_kind: dep.dep_kind,
        }),
    );
    let candidates = dag.select_topological_ready_candidates(cfg.max_unacked_ever_sent());
    if !candidates.b_sent.is_empty() {
        return true;
    }
    !filter_valid_b_new(&dag, candidates.b_new, max_allowed_ms).is_empty()
}

/// Pure evaluation of Rule D-7(2) `Pre-Send Local Drift Gate` (`B_sent` vs `B_new_valid` splitting).
pub fn evaluate_pre_send_drift_gate(
    dag: &FlatCausalDag,
    sync_meta: &SyncRuntimeMetaState,
    estimated_server_now: Timestamp,
    cfg: &ValidatedRuntimeConfig,
    next_batch_id: PushBatchId,
) -> PreSendDriftDecision {
    let _ = (
        apply_clock_drift_paused_fence,
        apply_caught_up_fence,
        run_clock_heal_restamp_tx,
    );

    let max_allowed_ms = max_allowed_wall_ms(estimated_server_now, cfg);
    let is_drifted = |hlc: Hlc| hlc.wall_ms() > max_allowed_ms;

    if sync_meta.pending_server_pause_epoch.is_some() {
        return PreSendDriftDecision::IdleNoCandidates;
    }

    if sync_meta.clock_drift_paused {
        let watermark_clean = !is_drifted(sync_meta.hlc_watermark);
        let unsent_clean = dag
            .iter_topo()
            .filter(|entry| !is_ever_sent(entry))
            .all(|entry| !is_drifted(entry.hlc));
        return if watermark_clean && unsent_clean {
            PreSendDriftDecision::SelfClearedDriftPause
        } else {
            PreSendDriftDecision::IdleNoCandidates
        };
    }

    let candidates = dag.select_topological_ready_candidates(cfg.max_unacked_ever_sent());
    if candidates.b_sent.iter().any(|entry| is_drifted(entry.hlc)) {
        let envelopes = candidates
            .b_sent
            .into_iter()
            .map(|entry| entry.envelope)
            .collect();
        return PreSendDriftDecision::SendBatch {
            batch_id: next_batch_id,
            newly_marked_ever_sent: Vec::new(),
            envelopes,
        };
    }

    let had_b_new = !candidates.b_new.is_empty();
    let b_new_valid = filter_valid_b_new(dag, candidates.b_new, max_allowed_ms);

    if !candidates.b_sent.is_empty() || !b_new_valid.is_empty() {
        let newly_marked_ever_sent = b_new_valid.iter().map(|entry| entry.command_id).collect();
        let mut envelopes = Vec::with_capacity(candidates.b_sent.len() + b_new_valid.len());
        envelopes.extend(candidates.b_sent.into_iter().map(|entry| entry.envelope));
        envelopes.extend(b_new_valid.into_iter().map(|entry| entry.envelope));
        PreSendDriftDecision::SendBatch {
            batch_id: next_batch_id,
            newly_marked_ever_sent,
            envelopes,
        }
    } else if had_b_new {
        PreSendDriftDecision::EnterLocalDriftPaused
    } else {
        PreSendDriftDecision::IdleNoCandidates
    }
}

async fn reset_drifted_ever_sent_suffix(
    tx: &mut SyncWriteTx<'_>,
    cfg: &ValidatedRuntimeConfig,
    server_now_ms: Timestamp,
) -> Result<usize, ClientEngineError> {
    let max_allowed_ms = max_allowed_wall_ms(server_now_ms, cfg);
    let mut rows = tx.work_write().load_all_outbox_rows().await?;
    rows.sort_by_key(|row| row.local_seq);

    let safe_prefix_end = rows
        .iter()
        .enumerate()
        .rev()
        .find(|(_, row)| row_is_ever_sent(row) && row.hlc.wall_ms() <= max_allowed_ms)
        .map(|(idx, _)| idx);

    let mut reset_count = 0usize;
    for (idx, row) in rows.iter_mut().enumerate() {
        let in_strict_suffix = match safe_prefix_end {
            Some(last_safe) => idx > last_safe,
            None => true,
        };
        let was_ever_sent = row_is_ever_sent(row);
        match row.status {
            OutboxStatus::InFlight { .. } | OutboxStatus::Queued { .. } => {
                let should_reset =
                    in_strict_suffix && was_ever_sent && row.hlc.wall_ms() > max_allowed_ms;
                let new_ever_sent = if should_reset { false } else { was_ever_sent };
                let new_status = OutboxStatus::Queued {
                    ever_sent: new_ever_sent,
                };
                if should_reset {
                    reset_count += 1;
                }
                if row.ever_sent != new_ever_sent || row.status != new_status {
                    row.ever_sent = new_ever_sent;
                    row.status = new_status;
                    tx.work_write().upsert_outbox_row(row).await?;
                }
            }
            OutboxStatus::BlockedOnAsset { .. } | OutboxStatus::BlockedOnCausal { .. } => {}
        }
    }
    Ok(reset_count)
}

/// Rule D-7(4) Fence 1 (`pub(crate)`): Atomically handles `ServerWsFrame::ClockDriftPaused`.
///
/// Transitions `InFlight -> Queued`, resets `ever_sent = false` on the over-drift strict suffix,
/// and records `clock_drift_paused = true` with `pending_server_pause_epoch = Some(pause_epoch)`.
pub(crate) async fn apply_clock_drift_paused_fence(
    tx: &mut SyncWriteTx<'_>,
    cfg: &ValidatedRuntimeConfig,
    pause_epoch: PauseEpoch,
    server_now_ms: Timestamp,
) -> Result<usize, ClientEngineError> {
    let mut sync_state = tx.work_write().load_sync_state().await?;
    sync_state.clock_drift_paused = true;
    sync_state.pending_server_pause_epoch = Some(pause_epoch);
    tx.work_write().save_sync_state(&sync_state).await?;
    reset_drifted_ever_sent_suffix(tx, cfg, server_now_ms).await
}

/// Rule D-7(4) Fence 2 (`pub(crate)`): Atomically handles `ServerWsFrame::CaughtUp`.
///
/// Clears `clock_drift_paused = false` and `pending_server_pause_epoch = None`,
/// transitions `InFlight -> Queued`, and resets `ever_sent = false` on the over-drift
/// strict suffix.
pub(crate) async fn apply_caught_up_fence(
    tx: &mut SyncWriteTx<'_>,
    cfg: &ValidatedRuntimeConfig,
    head_cursor: TimelineCursor,
    server_now_ms: Timestamp,
) -> Result<usize, ClientEngineError> {
    let _head_cursor = head_cursor;
    let mut sync_state = tx.work_write().load_sync_state().await?;
    sync_state.clock_drift_paused = false;
    sync_state.pending_server_pause_epoch = None;
    tx.work_write().save_sync_state(&sync_state).await?;
    reset_drifted_ever_sent_suffix(tx, cfg, server_now_ms).await
}

/// Rule D-7(5) (`pub(crate)`): 3-step atomic `Clock-Heal Re-stamp` transaction + optional
/// Path 3 `work_*` rebuild.
///
/// Preserves all entries at `<= last_sent_idx` bit-for-bit, re-stamps only the strict suffix
/// via `Hlc::tick` bound to non-configurable `Hlc::LOGICAL_MAX` while clamping `occurred_at'`,
/// and returns an optional `resume_push_epoch` for `ClientWsFrame::ResumePush`.
pub(crate) async fn run_clock_heal_restamp_tx(
    tx: &mut SyncWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    local_device_id: DeviceId,
    local_now_ms: Timestamp,
    estimated_server_now: Timestamp,
) -> Result<ClockHealOutcome, ClientEngineError> {
    let drift_ms = u64::try_from(cfg.max_clock_drift().get().as_millis()).unwrap_or(u64::MAX);
    if local_now_ms.as_millis().abs_diff(estimated_server_now.as_millis()) >= drift_ms {
        return Ok(ClockHealOutcome::NotEligible);
    }

    let base_meta = tx.base_read().load_sync_meta().await?;
    let mut sync_state = tx.work_write().load_sync_state().await?;
    let mut outbox_rows = tx.work_write().load_all_outbox_rows().await?;
    outbox_rows.sort_by_key(|row| row.local_seq);
    if outbox_rows
        .iter()
        .any(|row| matches!(row.status, OutboxStatus::InFlight { .. }))
    {
        return Ok(ClockHealOutcome::NotEligible);
    }
    let outbox_deps = tx.work_write().load_all_outbox_deps().await?;

    let local_now_u64 = u64::try_from(local_now_ms.as_millis()).unwrap_or(0);
    let max_allowed_ms = max_allowed_wall_ms(estimated_server_now, cfg);
    let base_wall_floor = local_now_u64.max(base_meta.base_max_hlc.wall_ms());

    let is_future_polluted = |row: &PersistedOutboxRow| {
        row.hlc.wall_ms() > max_allowed_ms
            || row.hlc.wall_ms() > base_wall_floor
            || row.envelope.occurred_at > local_now_ms
    };
    let has_future_unsent = outbox_rows
        .iter()
        .any(|row| !row_is_ever_sent(row) && is_future_polluted(row));
    let eligible_state = sync_state.clock_drift_paused
        || sync_state.pending_server_pause_epoch.is_some()
        || has_future_unsent
        || sync_state.hlc_watermark.wall_ms() > max_allowed_ms;
    if !eligible_state {
        return Ok(ClockHealOutcome::NotEligible);
    }

    let search_start = outbox_rows
        .iter()
        .enumerate()
        .rev()
        .find(|(_, row)| row_is_ever_sent(row))
        .map_or(0, |(idx, _)| idx.saturating_add(1));

    let k = outbox_rows
        .iter()
        .enumerate()
        .skip(search_start)
        .find(|(_, row)| is_future_polluted(row))
        .map_or(outbox_rows.len(), |(idx, _)| idx);

    let mut hard_parents: HashMap<CommandId, Vec<CommandId>> = HashMap::new();
    for dep in &outbox_deps {
        if dep.dep_kind == DepKind::HardPrecondition {
            hard_parents
                .entry(dep.child_cmd_id)
                .or_default()
                .push(dep.parent_cmd_id);
        }
    }

    let mut wm = base_meta
        .base_max_hlc
        .max(Hlc::new(local_now_u64, 0, local_device_id));
    let mut occ_map: HashMap<CommandId, Timestamp> = HashMap::with_capacity(outbox_rows.len());
    let mut q_post: Vec<PersistedOutboxRow> = Vec::with_capacity(outbox_rows.len());
    let mut changed_rows: Vec<PersistedOutboxRow> = Vec::new();

    for (idx, row) in outbox_rows.iter().enumerate() {
        if idx < k {
            wm = wm.max(row.hlc);
            occ_map.insert(row.command_id, row.envelope.occurred_at);
            q_post.push(row.clone());
            continue;
        }

        if wm.logical() == Hlc::LOGICAL_MAX
            && wm.wall_ms() == u64::MAX
            && local_now_u64 <= wm.wall_ms()
        {
            return Ok(ClockHealOutcome::NotEligible);
        }
        let new_hlc = match Hlc::tick(Some(wm), local_now_u64, local_device_id) {
            Ok(hlc) => hlc,
            Err(_) => return Ok(ClockHealOutcome::NotEligible),
        };
        wm = new_hlc;

        let clamped_occ = row.envelope.occurred_at.min(local_now_ms);
        let hard_parent_floor = hard_parents.get(&row.command_id).and_then(|parents| {
            parents
                .iter()
                .filter_map(|pid| occ_map.get(pid).copied())
                .max()
        });
        let new_occ = match hard_parent_floor {
            Some(floor) => clamped_occ.max(floor),
            None => clamped_occ,
        };
        occ_map.insert(row.command_id, new_occ);

        let mut updated = row.clone();
        let entry_changed = updated.hlc != new_hlc
            || updated.envelope.hlc != new_hlc
            || updated.envelope.occurred_at != new_occ;
        if entry_changed {
            updated.hlc = new_hlc;
            updated.envelope.hlc = new_hlc;
            updated.envelope.occurred_at = new_occ;
            changed_rows.push(updated.clone());
        }
        q_post.push(updated);
    }

    let can_clear_local_pause = has_non_empty_b_push(&q_post, &outbox_deps, cfg, max_allowed_ms)
        || !q_post
            .iter()
            .any(|row| !row_is_ever_sent(row) && row.hlc.wall_ms() > max_allowed_ms);

    let cond_a = sync_state.pending_server_pause_epoch.is_some();
    let cond_b = !changed_rows.is_empty() || wm != sync_state.hlc_watermark;
    let cond_c = sync_state.clock_drift_paused && can_clear_local_pause;
    if !(cond_a || cond_b || cond_c) {
        return Ok(ClockHealOutcome::NotEligible);
    }

    for row in &changed_rows {
        tx.work_write().upsert_outbox_row(row).await?;
    }

    let cleared_local_pause = sync_state.clock_drift_paused && can_clear_local_pause;
    if can_clear_local_pause {
        sync_state.clock_drift_paused = false;
    }
    let resume_push_epoch = sync_state.pending_server_pause_epoch.take();
    sync_state.hlc_watermark = wm;
    tx.work_write().save_sync_state(&sync_state).await?;

    let restamped_count = changed_rows.len();
    let rebase_outcome = if restamped_count > 0 {
        let base_topo =
            crate::rebase::scoped_paths::build_topology_from_base(&mut tx.base_read(), cfg).await?;
        let work_topo =
            crate::rebase::scoped_paths::build_topology_from_work(&mut tx.work_write(), cfg)
                .await?;
        let mut seed_footprint = Footprint::default();
        for row in &changed_rows {
            seed_footprint
                .slices
                .extend(compute_footprint(&row.envelope.command, &base_topo).slices);
            seed_footprint
                .slices
                .extend(compute_footprint(&row.envelope.command, &work_topo).slices);
        }
        Some(
            crate::rebase::scoped_paths::replay_outbox_onto_work_sync(
                tx,
                cas,
                cfg,
                seed_footprint,
            )
            .await?,
        )
    } else {
        None
    };

    Ok(ClockHealOutcome::Healed {
        restamped_count,
        resume_push_epoch,
        cleared_local_pause,
        rebase_outcome,
    })
}
