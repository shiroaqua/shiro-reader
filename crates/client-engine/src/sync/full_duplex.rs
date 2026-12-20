//! Full-duplex outbound CAS/Push/Clock-Heal pump, exhaustive 13-variant `ServerWsFrame` dispatch,
//! dual-mode keepalive/telemetry flush, and non-blocking historical CAS backfill helpers (`§1.2.2`, `§1.2.3`, `§1.2.4`).

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
    time::{SystemTime, UNIX_EPOCH},
};

use domain::{BookId, BookType, ContentHash, FileSize, Timestamp};
use protocol::{CommandId, DeviceId, NonEmptyVec, UserId};
use error_catalog::ErrorCode;
use protocol::{
    BookLatestPosition, ClientWsFrame, DeviceBookProgressDto, HistoricalCasManifestEntry,
    LibraryCommand, OutboxStatus, PauseEpoch, PushBatchId, PushCommandAck, QueryId, ServerSeq,
    ServerWsFrame, TelemetryRecord,
};
use sync_kernel::{Footprint, compute_footprint};
use telemetry::ClientLsmStore;
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};

use crate::{
    ClientEngineError, ClientRuntimeConfig,
    cas::LocalCasStore,
    dag::{CausalEvictionPlan, FlatCausalDag, OutboxEdge, OutboxEntryMeta},
    db::{
        PersistedConflictInboxEntry, PersistedOutboxDep, PersistedOutboxRow, WorkWriteView,
        query_conflict_inbox, query_pending_historical_cas,
    },
    eviction::{BookEvictionNotice, BookEvictionReason},
    rebase::{
        ClockHealOutcome, InMemoryTopologyView, InboundServerDelta, MonotonicServerClockAnchor,
        PreSendDriftDecision, RebaseOutcome,
        clock_heal::{apply_clock_drift_paused_fence, run_clock_heal_restamp_tx},
        evaluate_pre_send_drift_gate, execute_local_work_replay,
        scoped_paths::{build_topology_from_base, build_topology_from_work, replay_outbox_onto_work_sync},
        scoped_rebase::execute_remote_delta_rebase,
    },
    scheduler::{ClientNotificationEvent, CrossDeviceProgressPrompt, EngineEffectSink},
    sync::{
        CasHeadProbeOutcome, CasUploadOutcome, ContentPlaneClient, KeepaliveMode,
        SyncConnectionSnapshot, SyncEngineBootstrap, WsSyncPhase,
        ws_session::{WsOutboundTx, send_ws_frame_queued},
    },
    workspace::WorkspaceHandle,
};

const TELEMETRY_UPLOAD_BATCH_LIMIT: NonZeroUsize = match NonZeroUsize::new(128) {
    Some(n) => n,
    None => NonZeroUsize::MIN,
};
const HISTORICAL_CAS_SCAN_LIMIT: NonZeroUsize = match NonZeroUsize::new(64) {
    Some(n) => n,
    None => NonZeroUsize::MIN,
};

pub(crate) struct PendingProgressQuery {
    pub(crate) local_position: Option<BookLatestPosition>,
    pub(crate) reply: oneshot::Sender<Result<Option<CrossDeviceProgressPrompt>, ClientEngineError>>,
}

pub(crate) enum InboundFrameAction {
    Continue,
    Disconnect(ClientEngineError),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingCasUploadJob {
    pub(crate) cmd_id: CommandId,
    pub(crate) file_hash: ContentHash,
    pub(crate) book_type: BookType,
    pub(crate) file_size: FileSize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum CasUploadJobResult {
    Verified,
    PolicyRejected403,
    CorruptBook422,
    MetadataMismatch,
}

pub(crate) enum HistoricalBackfillSelection {
    Empty,
    Next(HistoricalCasManifestEntry),
    AllFailedThisRound(HistoricalCasManifestEntry),
}

pub(crate) struct FullDuplexContext<'a> {
    pub(crate) workspace: &'a mut WorkspaceHandle,
    pub(crate) cas_store: &'a LocalCasStore,
    pub(crate) effects: &'a EngineEffectSink,
    pub(crate) bootstrap: &'a SyncEngineBootstrap,
    pub(crate) status_tx: &'a watch::Sender<SyncConnectionSnapshot>,
    pub(crate) phase: &'a mut Option<WsSyncPhase>,
    pub(crate) clock_anchor: &'a mut Option<MonotonicServerClockAnchor>,
    pub(crate) verified_cas_hashes: &'a mut HashSet<ContentHash>,
    pub(crate) pending_queries: &'a mut HashMap<QueryId, PendingProgressQuery>,
    pub(crate) open_books: &'a mut std::collections::BTreeSet<BookId>,
}

fn now_wall_ms() -> Timestamp {
    Timestamp::from_millis(match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    })
}

fn refresh_clock_anchor(anchor: &mut Option<MonotonicServerClockAnchor>, ts: Timestamp) {
    let now = Instant::now();
    match anchor {
        Some(a) => a.refresh(ts, now),
        None => *anchor = Some(MonotonicServerClockAnchor::new(ts, now)),
    }
}

fn publish_online_snapshot(ctx: &FullDuplexContext<'_>, clock_drift_paused: bool) {
    ctx.status_tx.send_replace(SyncConnectionSnapshot::OnlineFullDuplex {
        active_reading: matches!(
            ctx.phase,
            Some(WsSyncPhase::FullDuplexSync { keepalive: KeepaliveMode::ActiveReading { .. } })
        ),
        clock_drift_paused,
    });
}

fn build_outbox_dag(rows: &[PersistedOutboxRow], deps: &[PersistedOutboxDep]) -> FlatCausalDag {
    FlatCausalDag::from_persisted(
        rows.iter().map(|r| OutboxEntryMeta {
            command_id: r.command_id,
            local_seq: r.local_seq,
            status: r.status.clone(),
            ever_sent: r.ever_sent,
            hlc: r.hlc,
            occurred_at: r.envelope.occurred_at,
            envelope: r.envelope.clone(),
        }),
        deps.iter().map(|d| OutboxEdge {
            parent_cmd_id: d.parent_cmd_id,
            child_cmd_id: d.child_cmd_id,
            dep_kind: d.dep_kind,
        }),
    )
}

async fn load_sorted_outbox(
    work: &mut WorkWriteView<'_, '_>,
) -> Result<(Vec<PersistedOutboxRow>, Vec<PersistedOutboxDep>), ClientEngineError> {
    let mut rows = work.load_all_outbox_rows().await?;
    rows.sort_by_key(|r| r.local_seq);
    Ok((rows, work.load_all_outbox_deps().await?))
}

fn merge_outcome(
    out: RebaseOutcome,
    fp: &mut Footprint,
    ev: &mut Vec<BookEvictionNotice>,
    inbox: &mut bool,
) {
    fp.slices.extend(out.affected_footprint.slices);
    *inbox |= !out.evicted_to_inbox.is_empty();
    if let Some(n) = out.eviction_notice {
        ev.push(n);
    }
}

fn collect_evicted_seed(
    base: &InMemoryTopologyView,
    work: &InMemoryTopologyView,
    dag: &FlatCausalDag,
    ids: &[CommandId],
) -> (Footprint, Vec<BookId>) {
    let (mut fp, mut books) = (Footprint::default(), Vec::new());
    for m in ids.iter().filter_map(|&id| dag.get_by_cmd(id)) {
        fp.slices.extend(compute_footprint(&m.envelope.command, base).slices);
        fp.slices.extend(compute_footprint(&m.envelope.command, work).slices);
        if let LibraryCommand::AddBook { book_id, .. } = m.envelope.command {
            books.push(book_id);
        }
    }
    (fp, books)
}

async fn dispatch_effects(
    ctx: &mut FullDuplexContext<'_>,
    fp: Footprint,
    evs: Vec<BookEvictionNotice>,
    inbox: bool,
) {
    if !fp.slices.is_empty()
        && let Err(err) = ctx.effects.invalidate_footprint(&fp).await
    {
        tracing::debug!(%err, "dirty regions sink closed after committed sync tx");
    }
    for n in evs {
        for &bid in n.book_ids.iter() {
            ctx.open_books.remove(&bid);
        }
        if let Err(err) = ctx.effects.trigger_eviction(n).await {
            tracing::debug!(%err, "book eviction sink closed after committed sync tx");
        }
    }
    if inbox {
        match query_conflict_inbox(ctx.workspace.read_pool()).await {
            Ok(items) => {
                if let Err(err) = ctx
                    .effects
                    .publish_notification(ClientNotificationEvent::ConflictInboxUpdated(items))
                    .await
                {
                    tracing::debug!(%err, "notification sink closed after committed sync tx");
                }
            }
            Err(err) => {
                tracing::warn!(%err, "conflict inbox query failed after committed sync tx");
            }
        }
    }
}

async fn run_heal_and_resume(
    ctx: &mut FullDuplexContext<'_>,
    ws_tx: &WsOutboundTx,
    est_now: Timestamp,
    pause_fence: Option<PauseEpoch>,
    mark_local: bool,
) -> Result<bool, ClientEngineError> {
    let cfg = &ctx.bootstrap.runtime_cfg;
    let (heal, paused) = {
        let mut tx = ctx.workspace.write_db_mut().begin_sync_write_tx().await?;
        if let Some(ep) = pause_fence {
            let _r = apply_clock_drift_paused_fence(&mut tx, cfg, ep, est_now).await?;
        } else if mark_local {
            let mut st = tx.work_write().load_sync_state().await?;
            st.clock_drift_paused = true;
            tx.work_write().save_sync_state(&st).await?;
        }
        let h = run_clock_heal_restamp_tx(
            &mut tx,
            ctx.cas_store.registry(),
            cfg,
            ctx.bootstrap.device_id,
            now_wall_ms(),
            est_now,
        )
        .await?;
        let p = tx.work_write().load_sync_state().await?.clock_drift_paused;
        tx.commit().await?;
        (h, p)
    };
    publish_online_snapshot(ctx, paused);
    match heal {
        ClockHealOutcome::NotEligible => Ok(false),
        ClockHealOutcome::Healed { resume_push_epoch, rebase_outcome, .. } => {
            if let Some(o) = rebase_outcome {
                dispatch_effects(
                    ctx,
                    o.affected_footprint,
                    o.eviction_notice.into_iter().collect(),
                    !o.evicted_to_inbox.is_empty(),
                )
                .await;
            }
            if let Some(pause_epoch) = resume_push_epoch {
                send_ws_frame_queued(ws_tx, ClientWsFrame::ResumePush { pause_epoch }).await?;
            }
            Ok(true)
        }
    }
}

async fn delete_and_refresh_dag(
    work: &mut WorkWriteView<'_, '_>,
    mut rows: Vec<PersistedOutboxRow>,
    deps: &[PersistedOutboxDep],
    to_delete: &[CommandId],
    evict: Option<(&FlatCausalDag, &CausalEvictionPlan, ErrorCode)>,
) -> Result<(), ClientEngineError> {
    if let Some((dag, plan, error_code)) = evict {
        let inbox: Vec<PersistedConflictInboxEntry> = plan
            .evicted_cmd_ids
            .iter()
            .filter_map(|&id| {
                dag.get_by_cmd(id).map(|m| PersistedConflictInboxEntry {
                    command_id: id,
                    error_code,
                    envelope: m.envelope.clone(),
                    detected_at: m.envelope.occurred_at,
                })
            })
            .collect();
        if !inbox.is_empty() {
            work.upsert_conflict_inbox_entries(&inbox).await?;
        }
    }
    let del: HashSet<CommandId> = to_delete.iter().copied().collect();
    for &id in to_delete {
        if deps.iter().any(|d| d.child_cmd_id == id) {
            work.replace_outbox_deps(id, &[]).await?;
        }
    }
    rows.retain(|r| !del.contains(&r.command_id));
    let live: HashSet<CommandId> = rows.iter().map(|r| r.command_id).collect();
    let barriers: HashSet<CommandId> = evict
        .into_iter()
        .flat_map(|(_, p, _)| p.removed_ordering_barriers.iter().map(|&(_, c)| c))
        .collect();
    let refreshed: HashSet<CommandId> = evict
        .into_iter()
        .flat_map(|(_, p, _)| p.refreshed_ready_ids.iter().copied())
        .collect();
    let mut kept_deps = Vec::with_capacity(deps.len());
    for row in &rows {
        let (mut touched, mut cdeps) = (barriers.contains(&row.command_id), Vec::new());
        for &d in deps.iter().filter(|d| d.child_cmd_id == row.command_id) {
            if live.contains(&d.parent_cmd_id) {
                cdeps.push(d);
            } else {
                touched = true;
            }
        }
        if touched {
            work.replace_outbox_deps(row.command_id, &cdeps).await?;
        }
        kept_deps.extend(cdeps);
    }
    if !to_delete.is_empty() {
        work.delete_outbox_rows_chunked(to_delete).await?;
    }
    let mut dag = build_outbox_dag(&rows, &kept_deps);
    let _u = dag.recompute_readiness_fixpoint();
    for mut r in rows {
        let next = if refreshed.contains(&r.command_id) {
            Some(OutboxStatus::Queued { ever_sent: r.ever_sent })
        } else {
            dag.get_by_cmd(r.command_id).map(|m| m.status.clone())
        };
        if let Some(st) = next && st != r.status {
            r.status = st;
            work.upsert_outbox_row(&r).await?;
        }
    }
    Ok(())
}

async fn evict_cas_rejected(
    ctx: &mut FullDuplexContext<'_>,
    cmd_id: CommandId,
    error_code: ErrorCode,
) -> Result<Vec<CommandId>, ClientEngineError> {
    let (evicted_ids, cas_books, replay) = {
        let mut tx = ctx.workspace.write_db_mut().begin_local_write_tx().await?;
        let (rows, deps) = load_sorted_outbox(&mut tx.work_write()).await?;
        let dag = build_outbox_dag(&rows, &deps);
        let plan = dag.plan_hard_precondition_eviction(&[cmd_id]);
        if plan.evicted_cmd_ids.is_empty() {
            tx.commit().await?;
            return Ok(Vec::new());
        }
        let (bt, wt) = (
            build_topology_from_base(&mut tx.base_read()).await?,
            build_topology_from_work(&mut tx.work_write()).await?,
        );
        let (seed_fp, cas_books) = collect_evicted_seed(&bt, &wt, &dag, &plan.evicted_cmd_ids);
        delete_and_refresh_dag(
            &mut tx.work_write(),
            rows,
            &deps,
            &plan.evicted_cmd_ids,
            Some((&dag, &plan, error_code)),
        )
        .await?;
        let replay = execute_local_work_replay(&mut tx, ctx.cas_store.registry(), seed_fp).await?;
        tx.commit().await?;
        (plan.evicted_cmd_ids, cas_books, replay)
    };
    let (mut evs, cas_set) = (Vec::new(), cas_books.iter().copied().collect::<HashSet<BookId>>());
    if let Ok(book_ids) = NonEmptyVec::try_from_vec(cas_books) {
        evs.push(BookEvictionNotice { book_ids, reason: BookEvictionReason::CasRejected });
    }
    if let Some(n) = replay.eviction_notice
        && let Ok(book_ids) = NonEmptyVec::try_from_vec(
            n.book_ids.iter().copied().filter(|id| !cas_set.contains(id)).collect(),
        )
    {
        evs.push(BookEvictionNotice { book_ids, reason: n.reason });
    }
    dispatch_effects(ctx, replay.affected_footprint, evs, true).await;
    Ok(evicted_ids)
}

fn filter_cross_device_progress(
    self_dev: DeviceId,
    local_pos: Option<&BookLatestPosition>,
    positions: Vec<DeviceBookProgressDto>,
) -> Vec<DeviceBookProgressDto> {
    let mut filtered: Vec<DeviceBookProgressDto> = positions
        .into_iter()
        .filter(|e| {
            e.device_id != self_dev
                && !local_pos.is_some_and(|p| e.updated_at <= p.updated_at || e.locator == p.locator)
        })
        .collect();
    filtered.sort_by_key(|a| Reverse(a.updated_at));
    filtered
}

/// Executes a single `AddBook` `HEAD` + optional `PUT` upload inside a background task (zero actor blocking).
pub(crate) async fn run_cas_upload_job(
    content_client: ContentPlaneClient,
    access_token: String,
    job: PendingCasUploadJob,
) -> Result<CasUploadJobResult, ClientEngineError> {
    match content_client
        .probe_cas_head(&access_token, job.file_hash, job.book_type, job.file_size)
        .await?
    {
        CasHeadProbeOutcome::InstantHit(_) => Ok(CasUploadJobResult::Verified),
        CasHeadProbeOutcome::NotFound => {
            match content_client.upload_cas_blob(&access_token, job.file_hash).await? {
                CasUploadOutcome::Accepted(_) => Ok(CasUploadJobResult::Verified),
                CasUploadOutcome::PolicyRejected403 => Ok(CasUploadJobResult::PolicyRejected403),
                CasUploadOutcome::CorruptBook422 => Ok(CasUploadJobResult::CorruptBook422),
            }
        }
        CasHeadProbeOutcome::MetadataMismatch(meta) => {
            tracing::warn!(
                cmd_id = ?job.cmd_id,
                file_hash = ?job.file_hash,
                ?meta,
                "CAS HEAD metadata mismatch; blocking AddBook push"
            );
            Ok(CasUploadJobResult::MetadataMismatch)
        }
    }
}

/// Fast local-DB inspection: unlocks any `BlockedOnAsset` rows whose hash is already verified in
/// `verified_cas` and returns unverified `AddBook` jobs not yet in flight.
pub(crate) async fn collect_unverified_add_books(
    workspace: &mut WorkspaceHandle,
    verified_cas: &HashSet<ContentHash>,
    in_flight_uploads: &HashSet<CommandId>,
) -> Result<Vec<PendingCasUploadJob>, ClientEngineError> {
    let mut tx = workspace.write_db_mut().begin_local_write_tx().await?;
    let (mut rows, deps) = load_sorted_outbox(&mut tx.work_write()).await?;
    let mut jobs = Vec::new();
    let mut unlocked_any = false;
    let orig: HashMap<CommandId, OutboxStatus> =
        rows.iter().map(|r| (r.command_id, r.status.clone())).collect();
    for r in &mut rows {
        if matches!(r.status, OutboxStatus::InFlight { .. }) {
            continue;
        }
        if let LibraryCommand::AddBook { file_hash, book_type, file_size, .. } = r.envelope.command {
            if verified_cas.contains(&file_hash) {
                if matches!(r.status, OutboxStatus::BlockedOnAsset { .. }) {
                    r.status = OutboxStatus::Queued { ever_sent: r.ever_sent };
                    unlocked_any = true;
                }
            } else if !in_flight_uploads.contains(&r.command_id) {
                jobs.push(PendingCasUploadJob {
                    cmd_id: r.command_id,
                    file_hash,
                    book_type,
                    file_size,
                });
            }
        }
    }
    if unlocked_any {
        let mut dag = build_outbox_dag(&rows, &deps);
        let _u = dag.recompute_readiness_fixpoint();
        for mut r in rows {
            if let Some(m) = dag.get_by_cmd(r.command_id)
                && orig.get(&r.command_id).is_some_and(|p| *p != m.status)
            {
                r.status = m.status.clone();
                tx.work_write().upsert_outbox_row(&r).await?;
            }
        }
    }
    tx.commit().await?;
    Ok(jobs)
}

/// Fast local-DB application of a background `run_cas_upload_job` completion.
pub(crate) async fn apply_cas_upload_outcome(
    ctx: &mut FullDuplexContext<'_>,
    cmd_id: CommandId,
    file_hash: ContentHash,
    outcome: CasUploadJobResult,
) -> Result<(), ClientEngineError> {
    match outcome {
        CasUploadJobResult::Verified => {
            ctx.verified_cas_hashes.insert(file_hash);
            let mut tx = ctx.workspace.write_db_mut().begin_local_write_tx().await?;
            let (mut rows, deps) = load_sorted_outbox(&mut tx.work_write()).await?;
            let orig: HashMap<CommandId, OutboxStatus> =
                rows.iter().map(|r| (r.command_id, r.status.clone())).collect();
            let mut changed = false;
            for r in &mut rows {
                if matches!(r.status, OutboxStatus::BlockedOnAsset { .. })
                    && matches!(r.envelope.command, LibraryCommand::AddBook { file_hash: h, .. } if h == file_hash)
                {
                    r.status = OutboxStatus::Queued { ever_sent: r.ever_sent };
                    changed = true;
                }
            }
            if changed {
                let mut dag = build_outbox_dag(&rows, &deps);
                let _u = dag.recompute_readiness_fixpoint();
                for mut r in rows {
                    if let Some(m) = dag.get_by_cmd(r.command_id)
                        && orig.get(&r.command_id).is_some_and(|p| *p != m.status)
                    {
                        r.status = m.status.clone();
                        tx.work_write().upsert_outbox_row(&r).await?;
                    }
                }
            }
            tx.commit().await?;
        }
        CasUploadJobResult::PolicyRejected403 => {
            let _evicted = evict_cas_rejected(ctx, cmd_id, ErrorCode::CasPolicyRejected).await?;
        }
        CasUploadJobResult::CorruptBook422 => {
            let _evicted = evict_cas_rejected(ctx, cmd_id, ErrorCode::CasCorruptBook).await?;
        }
        CasUploadJobResult::MetadataMismatch => {
            let mut tx = ctx.workspace.write_db_mut().begin_local_write_tx().await?;
            let (mut rows, deps) = load_sorted_outbox(&mut tx.work_write()).await?;
            let orig: HashMap<CommandId, OutboxStatus> =
                rows.iter().map(|r| (r.command_id, r.status.clone())).collect();
            if let Some(r) = rows.iter_mut().find(|r| r.command_id == cmd_id)
                && !matches!(r.status, OutboxStatus::BlockedOnAsset { .. })
            {
                r.status = OutboxStatus::BlockedOnAsset {
                    pending_blobs: NonEmptyVec::singleton(file_hash),
                };
                let mut dag = build_outbox_dag(&rows, &deps);
                let _u = dag.recompute_readiness_fixpoint();
                for mut r in rows {
                    if let Some(m) = dag.get_by_cmd(r.command_id)
                        && orig.get(&r.command_id).is_some_and(|p| *p != m.status)
                    {
                        r.status = m.status.clone();
                        tx.work_write().upsert_outbox_row(&r).await?;
                    }
                }
            }
            tx.commit().await?;
        }
    }
    Ok(())
}

/// Fast local-DB pre-send drift gate + WS `Push` enqueue (zero HTTP I/O).
pub(crate) async fn push_ready_outbox_batch(
    ctx: &mut FullDuplexContext<'_>,
    ws_tx: &WsOutboundTx,
) -> Result<(), ClientEngineError> {
    for _ in 0..2 {
        let Some(anchor) = ctx.clock_anchor.as_ref() else {
            return Ok(());
        };
        let est_now = anchor.estimated_server_now(Instant::now());
        let (rows, deps, sync_state) = {
            let mut tx = ctx.workspace.write_db_mut().begin_local_write_tx().await?;
            let ((r, d), s) = (
                load_sorted_outbox(&mut tx.work_write()).await?,
                tx.work_write().load_sync_state().await?,
            );
            tx.commit().await?;
            (r, d, s)
        };
        let (dag, cfg) = (build_outbox_dag(&rows, &deps), &ctx.bootstrap.runtime_cfg);
        match evaluate_pre_send_drift_gate(
            &dag,
            &sync_state,
            est_now,
            cfg,
            PushBatchId::from_uuid(uuid::Uuid::new_v4()),
        ) {
            PreSendDriftDecision::IdleNoCandidates => {
                if !(sync_state.clock_drift_paused || sync_state.pending_server_pause_epoch.is_some())
                    || !run_heal_and_resume(ctx, ws_tx, est_now, None, false).await?
                {
                    break;
                }
            }
            PreSendDriftDecision::SelfClearedDriftPause => {
                let mut tx = ctx.workspace.write_db_mut().begin_sync_write_tx().await?;
                let mut st = tx.work_write().load_sync_state().await?;
                st.clock_drift_paused = false;
                tx.work_write().save_sync_state(&st).await?;
                tx.commit().await?;
                publish_online_snapshot(ctx, false);
            }
            PreSendDriftDecision::EnterLocalDriftPaused => {
                if !run_heal_and_resume(ctx, ws_tx, est_now, None, true).await? {
                    break;
                }
            }
            PreSendDriftDecision::SendBatch { batch_id, newly_marked_ever_sent, envelopes } => {
                let sent_ids: HashSet<CommandId> =
                    envelopes.iter().map(|e| e.command_id).chain(newly_marked_ever_sent).collect();
                let mut tx = ctx.workspace.write_db_mut().begin_sync_write_tx().await?;
                for mut r in tx.work_write().load_all_outbox_rows().await? {
                    if sent_ids.contains(&r.command_id) {
                        r.ever_sent = true;
                        r.status = OutboxStatus::InFlight { push_batch_id: batch_id };
                        tx.work_write().upsert_outbox_row(&r).await?;
                    }
                }
                tx.commit().await?;
                send_ws_frame_queued(ws_tx, ClientWsFrame::Push { batch_id, envelopes }).await?;
                break;
            }
        }
    }
    Ok(())
}

/// Fast local-DB dispatch of an inbound `ServerWsFrame` (caller ensures live `AddBook` CAS assets
/// are present in `LocalCasRegistry` before invoking this function).
pub(crate) async fn handle_inbound_server_frame(
    ctx: &mut FullDuplexContext<'_>,
    ws_tx: &WsOutboundTx,
    frame: ServerWsFrame,
) -> Result<InboundFrameAction, ClientEngineError> {
    match frame {
        ServerWsFrame::PushAck { batch_id: _, results, server_now_ms } => {
            refresh_clock_anchor(ctx.clock_anchor, server_now_ms);
            let (mut fp, mut evs, mut inbox, mut accepted) =
                (Footprint::default(), Vec::new(), false, Vec::new());
            let mut tx = ctx.workspace.write_db_mut().begin_sync_write_tx().await?;
            for ack in results {
                match ack {
                    PushCommandAck::Accepted { command_id, server_seq, chain_hash, envelope } => {
                        if ServerSeq::from(server_seq)
                            > tx.base_read().load_sync_meta().await?.cursor.server_seq()
                        {
                            merge_outcome(
                                execute_remote_delta_rebase(
                                    &mut tx,
                                    ctx.cas_store.registry(),
                                    &InboundServerDelta {
                                        server_seq,
                                        event_id: command_id,
                                        chain_hash,
                                        envelope,
                                    },
                                )
                                .await?,
                                &mut fp,
                                &mut evs,
                                &mut inbox,
                            );
                        }
                        accepted.push(command_id);
                    }
                    PushCommandAck::Rejected { command_id, code } => {
                        let (rows, deps) = load_sorted_outbox(&mut tx.work_write()).await?;
                        let dag = build_outbox_dag(&rows, &deps);
                        let plan = dag.plan_hard_precondition_eviction(&[command_id]);
                        if !plan.evicted_cmd_ids.is_empty() {
                            let (bt, wt) = (
                                build_topology_from_base(&mut tx.base_read()).await?,
                                build_topology_from_work(&mut tx.work_write()).await?,
                            );
                            let (seed, _) = collect_evicted_seed(&bt, &wt, &dag, &plan.evicted_cmd_ids);
                            delete_and_refresh_dag(
                                &mut tx.work_write(),
                                rows,
                                &deps,
                                &plan.evicted_cmd_ids,
                                Some((&dag, &plan, code)),
                            )
                            .await?;
                            merge_outcome(
                                replay_outbox_onto_work_sync(&mut tx, ctx.cas_store.registry(), seed)
                                    .await?,
                                &mut fp,
                                &mut evs,
                                &mut inbox,
                            );
                            inbox = true;
                        }
                    }
                }
            }
            if !accepted.is_empty() {
                let (rows, deps) = load_sorted_outbox(&mut tx.work_write()).await?;
                let extra: Vec<CommandId> =
                    accepted.into_iter().filter(|id| rows.iter().any(|r| r.command_id == *id)).collect();
                delete_and_refresh_dag(&mut tx.work_write(), rows, &deps, &extra, None).await?;
            }
            tx.commit().await?;
            dispatch_effects(ctx, fp, evs, inbox).await;
            Ok(InboundFrameAction::Continue)
        }
        ServerWsFrame::ServerDelta { server_seq, event_id, chain_hash, envelope, server_now_ms } => {
            refresh_clock_anchor(ctx.clock_anchor, server_now_ms);
            let mut tx = ctx.workspace.write_db_mut().begin_sync_write_tx().await?;
            let out = execute_remote_delta_rebase(
                &mut tx,
                ctx.cas_store.registry(),
                &InboundServerDelta { server_seq, event_id, chain_hash, envelope },
            )
            .await?;
            let (rows, deps) = load_sorted_outbox(&mut tx.work_write()).await?;
            delete_and_refresh_dag(&mut tx.work_write(), rows, &deps, &[], None).await?;
            tx.commit().await?;
            dispatch_effects(
                ctx,
                out.affected_footprint,
                out.eviction_notice.into_iter().collect(),
                !out.evicted_to_inbox.is_empty(),
            )
            .await;
            Ok(InboundFrameAction::Continue)
        }
        ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms } => {
            refresh_clock_anchor(ctx.clock_anchor, server_now_ms);
            let _h = run_heal_and_resume(ctx, ws_tx, server_now_ms, Some(pause_epoch), false).await?;
            Ok(InboundFrameAction::Continue)
        }
        ServerWsFrame::Pong { server_now_ms } => {
            refresh_clock_anchor(ctx.clock_anchor, server_now_ms);
            Ok(InboundFrameAction::Continue)
        }
        ServerWsFrame::ReadingPulseAck { acked_cursors, server_now_ms } => {
            refresh_clock_anchor(ctx.clock_anchor, server_now_ms);
            ctx.workspace.lsm_store_mut().advance_upload_cursors(&acked_cursors)?;
            Ok(InboundFrameAction::Continue)
        }
        ServerWsFrame::BookProgressListReply { query_id, book_id, device_positions } => {
            if let Some(p) = ctx.pending_queries.remove(&query_id) {
                match NonEmptyVec::try_from_vec(filter_cross_device_progress(
                    ctx.bootstrap.device_id,
                    p.local_position.as_ref(),
                    device_positions,
                )) {
                    Ok(newer_remote_devices) => {
                        let prompt = CrossDeviceProgressPrompt { book_id, newer_remote_devices };
                        if p.reply.send(Ok(Some(prompt.clone()))).is_err() {
                            tracing::debug!(?query_id, "query dropped");
                        }
                        if let Err(err) = ctx
                            .effects
                            .publish_notification(ClientNotificationEvent::CrossDeviceProgress(prompt))
                            .await
                        {
                            tracing::debug!(%err, "notification sink closed before cross-device progress notification");
                        }
                    }
                    Err(_) => {
                        if p.reply.send(Ok(None)).is_err() {
                            tracing::debug!(?query_id, "query dropped");
                        }
                    }
                }
            }
            Ok(InboundFrameAction::Continue)
        }
        ServerWsFrame::ProtocolError { code, fatal } => {
            if fatal {
                Ok(InboundFrameAction::Disconnect(ClientEngineError::RemoteProtocol { code }))
            } else {
                tracing::warn!(?code, "non-fatal remote protocol error");
                Ok(InboundFrameAction::Continue)
            }
        }
        ServerWsFrame::AuthOk { .. }
        | ServerWsFrame::AuthError { .. }
        | ServerWsFrame::SnapshotBegin { .. }
        | ServerWsFrame::SnapshotChunk { .. }
        | ServerWsFrame::SnapshotEnd { .. }
        | ServerWsFrame::CaughtUp { .. } => {
            tracing::warn!("unexpected handshake frame during full-duplex sync");
            Ok(InboundFrameAction::Disconnect(ClientEngineError::Transport {
                detail: "unexpected handshake frame during full-duplex sync".to_owned(),
            }))
        }
    }
}

fn collect_wire_telemetry(
    lsm: &ClientLsmStore,
    bound_user_id: UserId,
) -> Result<Vec<TelemetryRecord>, ClientEngineError> {
    lsm.read_pending_upload_batch(TELEMETRY_UPLOAD_BATCH_LIMIT)?
        .into_iter()
        .map(|r| r.into_wire_record(bound_user_id).map_err(ClientEngineError::from))
        .collect()
}

pub(crate) async fn flush_pending_telemetry_batch(
    ws_tx: &WsOutboundTx,
    lsm: &ClientLsmStore,
    bound_user_id: UserId,
) -> Result<usize, ClientEngineError> {
    let records = collect_wire_telemetry(lsm, bound_user_id)?;
    let count = records.len();
    if count > 0 {
        send_ws_frame_queued(
            ws_tx,
            ClientWsFrame::TelemetryBatch { client_wall_ms: now_wall_ms(), records },
        )
        .await?;
    }
    Ok(count)
}

pub(crate) async fn send_keepalive_tick(
    ws_tx: &WsOutboundTx,
    lsm: &ClientLsmStore,
    keepalive: &mut KeepaliveMode,
    bound_user_id: UserId,
    cfg: &ClientRuntimeConfig,
) -> Result<(), ClientEngineError> {
    match keepalive {
        KeepaliveMode::IdleUi { next_ping_deadline } => {
            send_ws_frame_queued(ws_tx, ClientWsFrame::Ping { client_wall_ms: now_wall_ms() }).await?;
            let _s = flush_pending_telemetry_batch(ws_tx, lsm, bound_user_id).await?;
            *next_ping_deadline = Instant::now() + cfg.idle_keepalive_interval.min().get();
        }
        KeepaliveMode::ActiveReading { open_books, next_pulse_deadline } => {
            let mut latest_positions = Vec::new();
            for &bid in open_books.iter() {
                if let Some(pos) = lsm.get_local_book_latest(bid)? {
                    latest_positions.push(pos);
                }
            }
            send_ws_frame_queued(
                ws_tx,
                ClientWsFrame::ReadingPulse {
                    client_wall_ms: now_wall_ms(),
                    latest_positions,
                    telemetry_batch: collect_wire_telemetry(lsm, bound_user_id)?,
                },
            )
            .await?;
            *next_pulse_deadline = Instant::now() + cfg.active_reading_pulse_interval.min().get();
        }
    }
    Ok(())
}

/// Selects the next pending historical CAS entry while rotating past entries that already failed
/// in the current backoff round so a broken head row cannot starve subsequent entries.
pub(crate) async fn select_next_historical_cas_entry(
    workspace: &WorkspaceHandle,
    failed_this_round: &HashSet<BookId>,
) -> Result<HistoricalBackfillSelection, ClientEngineError> {
    let rows = query_pending_historical_cas(workspace.read_pool(), HISTORICAL_CAS_SCAN_LIMIT).await?;
    if rows.is_empty() {
        return Ok(HistoricalBackfillSelection::Empty);
    }
    if let Some(v) = rows.iter().find(|r| !failed_this_round.contains(&r.book_id)) {
        return Ok(HistoricalBackfillSelection::Next(HistoricalCasManifestEntry {
            book_id: v.book_id,
            file_hash: v.file_hash,
            book_type: v.book_type,
            file_size: v.file_size,
        }));
    }
    let Some(first) = rows.into_iter().next() else {
        return Ok(HistoricalBackfillSelection::Empty);
    };
    Ok(HistoricalBackfillSelection::AllFailedThisRound(HistoricalCasManifestEntry {
        book_id: first.book_id,
        file_hash: first.file_hash,
        book_type: first.book_type,
        file_size: first.file_size,
    }))
}
