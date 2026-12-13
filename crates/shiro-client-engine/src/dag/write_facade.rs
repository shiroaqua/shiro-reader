//! Local Write Path A facade (`§1.3.3`, `§1.4.3`, `Rule G-7(1)`, `Rule G-8(1)`, `Rule D-2(1)`).
//!
//! Enforces compile-time write-path isolation (`VETO-2.3`): every entrypoint accepts strictly
//! `&mut LocalWriteTx<'_>` (sequentially re-borrowing `.base_read()` and `.work_write()`), so
//! local writes can never mutate the authoritative `base_*` table family.
//!
//! Before enqueuing or compacting into `pending_outbox` / `outbox_deps`, each command passes the
//! four declarative `Rule D-2(1)` pre-write checks against current `work_*` state:
//! 1. Newly created entity IDs do not collide with live `work_*` rows or `work_tombstones`;
//! 2. Referenced entities are alive and `DeleteGroup` targets an empty group (or uses fan-out);
//! 3. `MoveGroup` / `MoveTag` does not introduce a self-loop or subtree cycle;
//! 4. Names do not start with `RESERVED_TEMP_NAME_PREFIX` or collide under the same parent scope,
//!    and `TagValueRule` constraints hold.
//!
//! Any violation returns `Err(ClientEngineError::PreWriteRejected { .. })` without mutating queues.

use shiro_domain::{CommandId, DeviceId, Timestamp};
use shiro_protocol::{CommandEnvelope, LibraryCommand, ValidatedRuntimeConfig};
use shiro_sync_kernel::Footprint;

use crate::{
    ClientEngineError,
    cas::LocalCasRegistry,
    db::LocalWriteTx,
    eviction::BookEvictionNotice,
};

/// Host-supplied clock and device identity for local Write Path A command submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalWriteClockInput {
    pub local_device_id: DeviceId,
    pub local_now_ms: Timestamp,
}

/// Deterministic outcome committed within a single `LocalWriteTx` transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalWriteOutcome {
    pub committed_envelopes: Vec<CommandEnvelope>,
    pub compacted_cmd_ids: Vec<CommandId>,
    pub affected_footprint: Footprint,
    pub eviction_notice: Option<BookEvictionNotice>,
}

/// Write Path A single-command entrypoint (strictly `&mut LocalWriteTx<'_>` with compile-time
/// zero `base_*` write capability).
pub async fn submit_local_command(
    tx: &mut LocalWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    clock: LocalWriteClockInput,
    command_id: CommandId,
    command: LibraryCommand,
) -> Result<LocalWriteOutcome, ClientEngineError> {
    let _ = (tx, cas, cfg, clock, command_id, command);
    todo!()
}

/// Write Path A Single-Tx Fan-out entrypoint (`§1.3.3` / `Rule G-8(1)`), atomically fanning out
/// composite actions such as `DeleteGroup` member evacuation plus group deletion with linked
/// `HardPrecondition` edges inside one `LocalWriteTx`.
pub async fn submit_single_tx_fanout(
    tx: &mut LocalWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    clock: LocalWriteClockInput,
    commands: Vec<(CommandId, LibraryCommand)>,
) -> Result<LocalWriteOutcome, ClientEngineError> {
    let _ = (tx, cas, cfg, clock, commands);
    todo!()
}
