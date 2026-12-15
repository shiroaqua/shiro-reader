//! Crate-private wake skew self-healing (`Rule D-9(2)`), zero-connection WAL drain hibernation
//! (`Rule G-10(3)`), and device/telemetry/progress helpers for [`crate::actor::UserLibraryActor`].

use std::time::{SystemTime, UNIX_EPOCH};

use shiro_domain::{BookId, DeviceId, DeviceModel, Timestamp};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, DeviceBookProgressDto, Hlc, ServerSeq, ServerWsFrame,
    TelemetryRecord, ValidatedRuntimeConfig,
};
use shiro_sqlite_models::{DrainedSqlitePath, WalCheckpointReport, run_wal_checkpoint};
use shiro_sync_kernel::AdjudicationOutcome;
use shiro_telemetry::{
    DeviceRegistration, ProjectionWakeReconcilePlan, ServerEventRecord, ServerLsmSnapshot,
    ServerLsmStore, ServerTelemetryIngestBatch,
};

use crate::{
    ServerError,
    cas::CasRegistry,
    db::projection_db::{ProjectionReadPool, ProjectionWriteDb, ProjectionWriteTx},
};

/// Reconciles `Server Projection DB` watermark skew against the authoritative LSM event log
/// (`Rule D-9(2)`) and returns the persisted monotonic server clock floor.
pub(crate) async fn run_wake_reconcile_impl(
    lsm: &ServerLsmStore,
    proj_write: &mut ProjectionWriteDb,
    cas_registry: &CasRegistry,
    cfg: &ValidatedRuntimeConfig,
) -> Result<Timestamp, ServerError> {
    let snap = lsm.snapshot();
    let floor = match snap.server_clock_floor()? {
        Some(ts) => ts,
        None => Timestamp::from_millis(0),
    };
    let mut tx = proj_write.begin_projection_tx().await?;
    let meta = tx.load_projection_meta().await?;
    match snap.plan_projection_wake_reconcile(meta.watermark)? {
        ProjectionWakeReconcilePlan::UpToDate { .. } => tx.commit().await?,
        ProjectionWakeReconcilePlan::CatchUpReplay { from_after_seq, target_head_seq } => {
            replay_event_range(
                &snap, &mut tx, cas_registry, cfg, from_after_seq,
                ServerSeq::new(target_head_seq.get()), meta.max_hlc,
            )
            .await?;
            tx.commit().await?;
        }
        ProjectionWakeReconcilePlan::FullRebuildRequired { target_head_seq } => {
            tx.clear_all_proj_tables_leaf_to_root(cfg).await?;
            if target_head_seq > ServerSeq::ZERO {
                replay_event_range(
                    &snap, &mut tx, cas_registry, cfg, ServerSeq::ZERO, target_head_seq, Hlc::ZERO,
                )
                .await?;
            }
            tx.commit().await?;
        }
    }
    Ok(floor)
}

async fn replay_event_range(
    snap: &ServerLsmSnapshot,
    tx: &mut ProjectionWriteTx<'_>,
    cas_registry: &CasRegistry,
    cfg: &ValidatedRuntimeConfig,
    from_after_seq: ServerSeq,
    target_head_seq: ServerSeq,
    initial_max_hlc: Hlc,
) -> Result<(), ServerError> {
    let page_size = cfg.relational_batch_chunk_size();
    let mut cursor = from_after_seq;
    let mut max_hlc = initial_max_hlc;
    while cursor < target_head_seq {
        let page = snap.scan_events_range(cursor, target_head_seq, page_size)?;
        if page.is_empty() {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted });
        }
        for ev in &page {
            let ev_seq = ServerSeq::new(ev.server_seq.get());
            if ev_seq <= cursor {
                return Err(ServerError::ProtocolRejection {
                    code: ErrorCode::PersistedDataCorrupted,
                });
            }
            replay_single_event(tx, cas_registry, cfg, ev, &mut max_hlc).await?;
            cursor = ev_seq;
        }
    }
    Ok(())
}

async fn replay_single_event(
    tx: &mut ProjectionWriteTx<'_>,
    cas_registry: &CasRegistry,
    cfg: &ValidatedRuntimeConfig,
    ev: &ServerEventRecord,
    max_hlc: &mut Hlc,
) -> Result<(), ServerError> {
    let topo = tx.load_projection_topology().await?;
    let footprint = shiro_sync_kernel::compute_footprint(&ev.envelope.command, &topo);
    let (before, hlcs, tombs) = tx.load_adjudication_slice(&footprint, cfg).await?;
    match shiro_sync_kernel::apply_command(&before, &hlcs, &tombs, cas_registry, &ev.envelope) {
        AdjudicationOutcome::OrthogonalMerge(eff)
        | AdjudicationOutcome::SemanticReconciliation { effect: Some(eff), .. } => {
            tx.apply_transition_four_phase(&before, &eff, cfg).await?;
        }
        AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => {}
        AdjudicationOutcome::HardRejection(_reason) => {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted });
        }
    }
    *max_hlc = (*max_hlc).max(ev.envelope.hlc);
    tx.update_projection_meta(ev.server_seq, ev.chain_hash, *max_hlc).await?;
    Ok(())
}

/// Drains LSM and SQLite handles to zero active connections and runs `PRAGMA wal_checkpoint(TRUNCATE)`
/// (`Rule G-10(3)`, `VETO-2.6`).
pub(crate) async fn run_hibernate_and_drain_impl(
    lsm: ServerLsmStore,
    proj_write: ProjectionWriteDb,
    proj_read: ProjectionReadPool,
) -> Result<WalCheckpointReport, ServerError> {
    lsm.close_and_drain()?;
    drop(proj_read);
    let (db_path, drain) = proj_write.into_drain_barrier();
    let drained = DrainedSqlitePath::wait_drained(db_path, drain).await;
    Ok(run_wal_checkpoint(drained).await?)
}

/// Registers or refreshes a device profile in `ks_devices` while preserving `device_alias`.
pub(crate) fn handle_register_device_impl(
    lsm: &mut ServerLsmStore,
    device_id: DeviceId,
    device_model: DeviceModel,
    platform: ClientPlatform,
    active_at: Timestamp,
) -> Result<(), ServerError> {
    let reg = DeviceRegistration { device_id, device_model, platform, active_at };
    let _profile = lsm.upsert_device_profile(&reg)?;
    Ok(())
}

/// Ingests a telemetry batch and returns the frozen [`ServerWsFrame::ReadingPulseAck`] frame.
pub(crate) fn handle_ingest_telemetry_impl(
    lsm: &mut ServerLsmStore,
    device_id: DeviceId,
    received_at: Timestamp,
    latest_positions: Vec<BookLatestPosition>,
    records: Vec<TelemetryRecord>,
    server_now_ms: Timestamp,
) -> Result<ServerWsFrame, ServerError> {
    let batch = ServerTelemetryIngestBatch { device_id, received_at, latest_positions, records };
    let ack = lsm.ingest_telemetry_batch(&batch)?;
    Ok(ServerWsFrame::ReadingPulseAck { acked_cursors: ack.acked_cursors, server_now_ms })
}

/// Queries latest cross-device reading progress for `book_id` joined with `ks_devices`.
pub(crate) fn handle_query_book_progress_impl(
    lsm: &ServerLsmStore,
    book_id: BookId,
) -> Result<Vec<DeviceBookProgressDto>, ServerError> {
    Ok(lsm.query_book_device_progress(book_id)?)
}

/// Computes monotonic effective server wall-clock time `max(SystemTime::now(), floor)`.
pub(crate) fn advance_effective_server_now(floor: &mut Timestamp) -> Timestamp {
    let wall_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    let wall = Timestamp::from_millis(wall_ms);
    if wall.as_millis() > floor.as_millis() {
        *floor = wall;
    }
    *floor
}
