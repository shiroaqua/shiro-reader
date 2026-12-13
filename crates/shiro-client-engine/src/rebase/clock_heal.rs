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

use shiro_domain::{CommandId, DeviceId, Timestamp};
use shiro_protocol::{
    CommandEnvelope, Hlc, PauseEpoch, PushBatchId, TimelineCursor, ValidatedRuntimeConfig,
};
use tokio::time::Instant;

use crate::{
    ClientEngineError,
    cas::LocalCasRegistry,
    dag::FlatCausalDag,
    db::{SyncRuntimeMetaState, write_db::SyncWriteTx},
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
        let _ = (self.anchor_server_now_ms, self.anchor_mono, mono_now);
        todo!()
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

/// Pure evaluation of Rule D-7(2) `Pre-Send Local Drift Gate` (`B_sent` vs `B_new_valid` splitting).
pub fn evaluate_pre_send_drift_gate(
    dag: &FlatCausalDag,
    sync_meta: &SyncRuntimeMetaState,
    estimated_server_now: Timestamp,
    cfg: &ValidatedRuntimeConfig,
    next_batch_id: PushBatchId,
) -> PreSendDriftDecision {
    let _ = (
        dag,
        sync_meta,
        estimated_server_now,
        cfg,
        next_batch_id,
        Hlc::LOGICAL_MAX,
        apply_clock_drift_paused_fence,
        apply_caught_up_fence,
        run_clock_heal_restamp_tx,
    );
    todo!()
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
    let _ = (tx, cfg, pause_epoch, server_now_ms);
    todo!()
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
    let _ = (tx, cfg, head_cursor, server_now_ms);
    todo!()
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
    let _ = (
        tx,
        cas,
        cfg,
        local_device_id,
        local_now_ms,
        estimated_server_now,
    );
    todo!()
}
