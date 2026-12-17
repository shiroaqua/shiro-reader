//! Single-owner client `SyncEngineActor`, bounded `SyncEngineHandle`, and `Tier P-1` config validators (`§1.2.2`, `§1.2.4`, `Rule D-7`, `Rule D-9`).

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    num::NonZeroUsize,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use shiro_domain::{BookId, CommandId, ContentHash, DeviceId, DeviceModel, NonEmptySet, Timestamp, UserId};
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, ClientWsFrame, LibraryCommand, LocalTelemetryHeader,
    QueryId, RawRuntimeConfig, ServerWsFrame, TelemetryPayload, ValidatedRuntimeConfig,
};
use shiro_sqlite_models::MAX_COLS_PER_MODEL;
use shiro_sync_kernel::CasLookup;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};

use crate::{
    ClientEngineError,
    cas::LocalCasStore,
    dag::{LocalWriteClockInput, LocalWriteOutcome, submit_local_command, submit_single_tx_fanout},
    db::query_pending_historical_cas,
    rebase::MonotonicServerClockAnchor,
    scheduler::{CrossDeviceProgressPrompt, LibrarySchedulerHandle},
    sync::{
        ContentPlaneClient, KeepaliveMode, LiveBookAssetRequirement, SyncConnectionSnapshot,
        WsSyncPhase,
        full_duplex::{
            CasUploadJobResult, FullDuplexContext, HistoricalBackfillSelection, InboundFrameAction,
            PendingProgressQuery, apply_cas_upload_outcome, collect_unverified_add_books,
            flush_pending_telemetry_batch, handle_inbound_server_frame, push_ready_outbox_batch,
            run_cas_upload_job, select_next_historical_cas_entry, send_keepalive_tick,
        },
        ws_session::{
            ConnectNetworkParams, PreparedCatchupSession, WsIoInboundEvent, WsOutboundMsg,
            WsOutboundTx, commit_prepared_catchup, load_subscribe_cursor_and_ever_sent,
            run_connect_and_catchup_network, send_ws_frame_queued, spawn_ws_io_tasks,
        },
    },
    workspace::{
        WorkspaceHandle, flush_book_close_or_eviction_tail, open_book_instant_resume,
        record_local_telemetry_event,
    },
};

const INTERNAL_EVENT_CHANNEL_CAPACITY: usize = 64;
const IDLE_CAS_BACKFILL_INTERVAL: Duration = Duration::from_millis(50);
const IDLE_CAS_BACKFILL_ROTATE_DELAY: Duration = Duration::from_millis(250);
const IDLE_CAS_BACKFILL_BACKOFF_BASE: Duration = Duration::from_millis(500);
const IDLE_CAS_BACKFILL_BACKOFF_MAX: Duration = Duration::from_secs(30);
const RECONNECT_BACKOFF_BASE_SECS: u64 = 1;
const RECONNECT_BACKOFF_MAX_SECS: u64 = 30;

/// Tier P-1 boundary validator for `L6: apps/client/src-tauri` (which cannot depend on `L4: shiro-sqlite-models`).
/// Binds `shiro_sqlite_models::MAX_COLS_PER_MODEL` internally without exporting `MAX_COLS_PER_MODEL` across `L5 -> L6`.
pub fn validate_client_runtime_config(
    raw: RawRuntimeConfig,
) -> Result<ValidatedRuntimeConfig, ClientEngineError> {
    ValidatedRuntimeConfig::try_from_raw(raw, MAX_COLS_PER_MODEL).map_err(ClientEngineError::from)
}

/// Constructs the recommended `Tier P-1` `ValidatedRuntimeConfig` bound to `shiro_sqlite_models::MAX_COLS_PER_MODEL`.
pub fn default_client_runtime_config() -> Result<ValidatedRuntimeConfig, ClientEngineError> {
    ValidatedRuntimeConfig::recommended_defaults(MAX_COLS_PER_MODEL)
        .map_err(ClientEngineError::from)
}

/// Immutable bootstrap parameters for [`SyncEngineActor`].
#[derive(Debug, Clone)]
pub struct SyncEngineBootstrap {
    pub device_id: DeviceId,
    pub device_model: DeviceModel,
    pub platform: ClientPlatform,
    pub runtime_cfg: ValidatedRuntimeConfig,
    pub mailbox_capacity: NonZeroUsize,
}

#[derive(Debug)]
enum SyncEngineMsg {
    SubmitLocalCommand {
        command_id: CommandId,
        command: LibraryCommand,
        reply: oneshot::Sender<Result<LocalWriteOutcome, ClientEngineError>>,
    },
    SubmitFanoutCommands {
        commands: Vec<(CommandId, LibraryCommand)>,
        reply: oneshot::Sender<Result<LocalWriteOutcome, ClientEngineError>>,
    },
    OnBookOpened {
        book_id: BookId,
        reply: oneshot::Sender<Result<Option<BookLatestPosition>, ClientEngineError>>,
    },
    OnBookClosed {
        book_id: BookId,
        tail_progress: (LocalTelemetryHeader, TelemetryPayload),
        close_header: LocalTelemetryHeader,
        reply: oneshot::Sender<Result<(), ClientEngineError>>,
    },
    RecordTelemetry {
        header: LocalTelemetryHeader,
        payload: TelemetryPayload,
        reply: oneshot::Sender<Result<(), ClientEngineError>>,
    },
    QueryCrossDeviceProgress {
        book_id: BookId,
        reply: oneshot::Sender<Result<Option<CrossDeviceProgressPrompt>, ClientEngineError>>,
    },
    UpdateBearerToken { access_token: String },
    TriggerSyncCycle,
    Shutdown { reply: oneshot::Sender<Result<(), ClientEngineError>> },
}

enum InternalSyncEvent {
    CatchupReady {
        attempt_gen: u64,
        result: Result<PreparedCatchupSession, ClientEngineError>,
    },
    CasUploadDone {
        session_gen: u64,
        cmd_id: CommandId,
        file_hash: ContentHash,
        result: Result<CasUploadJobResult, ClientEngineError>,
    },
    InboundCasGateDone {
        session_gen: u64,
        result: Result<(), ClientEngineError>,
    },
    BackfillDone {
        session_gen: u64,
        book_id: BookId,
        result: Result<(), ClientEngineError>,
    },
}

/// Bounded cloneable handle for interacting with [`SyncEngineActor`].
#[derive(Debug, Clone)]
pub struct SyncEngineHandle {
    tx: mpsc::Sender<SyncEngineMsg>,
    status_rx: watch::Receiver<SyncConnectionSnapshot>,
}

/// Single-owner client sync and write coordinator actor backed by bounded channels.
pub struct SyncEngineActor {
    rx: mpsc::Receiver<SyncEngineMsg>,
    status_tx: watch::Sender<SyncConnectionSnapshot>,
    workspace: WorkspaceHandle,
    cas_store: Arc<LocalCasStore>,
    content_client: Option<ContentPlaneClient>,
    scheduler: LibrarySchedulerHandle,
    bootstrap: SyncEngineBootstrap,
    phase: Option<WsSyncPhase>,
    clock_anchor: Option<MonotonicServerClockAnchor>,
    access_token: Option<String>,
}

impl SyncEngineActor {
    pub fn new(
        workspace: WorkspaceHandle,
        cas_store: Arc<LocalCasStore>,
        content_client: Option<ContentPlaneClient>,
        scheduler: LibrarySchedulerHandle,
        bootstrap: SyncEngineBootstrap,
    ) -> (Self, SyncEngineHandle) {
        let (tx, rx) = mpsc::channel(bootstrap.mailbox_capacity.get());
        let (status_tx, status_rx) = watch::channel(SyncConnectionSnapshot::OfflineLocalOnly);
        let actor = Self {
            rx,
            status_tx,
            workspace,
            cas_store,
            content_client,
            scheduler,
            bootstrap,
            phase: None,
            clock_anchor: None,
            access_token: None,
        };
        (actor, SyncEngineHandle { tx, status_rx })
    }

    pub async fn run(mut self) -> Result<(), ClientEngineError> {
        let (internal_tx, mut internal_rx) =
            mpsc::channel::<InternalSyncEvent>(INTERNAL_EVENT_CHANNEL_CAPACITY);
        let (ws_in_tx, mut ws_in_rx) =
            mpsc::channel::<WsIoInboundEvent>(INTERNAL_EVENT_CHANNEL_CAPACITY);
        let mut rt = ActorRuntime::new(internal_tx, ws_in_tx);

        loop {
            let next_keepalive = match (&rt.session, &self.phase) {
                (Some(_), Some(WsSyncPhase::FullDuplexSync { keepalive })) => Some(match keepalive {
                    KeepaliveMode::IdleUi { next_ping_deadline } => *next_ping_deadline,
                    KeepaliveMode::ActiveReading { next_pulse_deadline, .. } => *next_pulse_deadline,
                }),
                _ => None,
            };
            let next_query_dl = rt.query_deadlines.values().copied().min();
            let next_backfill = if rt.session.is_some()
                && rt.backfill_task.is_none()
                && matches!(
                    self.phase,
                    Some(WsSyncPhase::FullDuplexSync { keepalive: KeepaliveMode::IdleUi { .. } })
                )
            {
                rt.idle_backfill_deadline
            } else {
                None
            };
            let next_reconnect = if rt.session.is_none()
                && rt.connect_task.is_none()
                && self.can_auto_connect()
            {
                rt.reconnect_deadline
            } else {
                None
            };

            tokio::select! {
                maybe_ws = ws_in_rx.recv() => {
                    if let Some(ws_ev) = maybe_ws {
                        self.handle_ws_io_event(&mut rt, ws_ev).await;
                    }
                }
                maybe_ev = internal_rx.recv() => {
                    if let Some(ev) = maybe_ev {
                        self.handle_internal_event(&mut rt, ev).await;
                    }
                }
                () = sleep_until_opt(next_keepalive) => self.handle_keepalive_tick(&mut rt).await,
                () = sleep_until_opt(next_query_dl) => rt.expire_queries(Instant::now()),
                () = sleep_until_opt(next_backfill) => self.start_idle_backfill(&mut rt).await,
                () = sleep_until_opt(next_reconnect) => {
                    rt.reconnect_deadline = None;
                    self.start_connect_task(&mut rt).await;
                }
                maybe_msg = self.rx.recv() => {
                    let Some(msg) = maybe_msg else {
                        self.graceful_shutdown(&mut rt, &mut ws_in_rx).await;
                        break;
                    };
                    match msg {
                        SyncEngineMsg::SubmitLocalCommand { command_id, command, reply } => {
                            self.handle_local_write(&mut rt, LocalWriteBatch::Single(command_id, command), reply).await;
                        }
                        SyncEngineMsg::SubmitFanoutCommands { commands, reply } => {
                            self.handle_local_write(&mut rt, LocalWriteBatch::Fanout(commands), reply).await;
                        }
                        SyncEngineMsg::OnBookOpened { book_id, reply } => {
                            let res = open_book_instant_resume(self.workspace.lsm_store(), book_id);
                            if res.is_ok() {
                                rt.open_books.insert(book_id);
                                sync_keepalive(&mut self.phase, &self.status_tx, &rt.open_books, &self.bootstrap.runtime_cfg);
                            }
                            send_reply(reply, res);
                        }
                        SyncEngineMsg::OnBookClosed { book_id, tail_progress, close_header, reply } => {
                            self.handle_book_closed(&mut rt, book_id, tail_progress, close_header, reply).await;
                        }
                        SyncEngineMsg::RecordTelemetry { header, payload, reply } => {
                            self.handle_record_telemetry(&mut rt, header, payload, reply);
                        }
                        SyncEngineMsg::QueryCrossDeviceProgress { book_id, reply } => {
                            self.handle_query_progress(&mut rt, book_id, reply).await;
                        }
                        SyncEngineMsg::UpdateBearerToken { access_token } => {
                            self.access_token = Some(access_token);
                            rt.reset_reconnect();
                            if rt.session.is_none() && rt.connect_task.is_none() {
                                self.start_connect_task(&mut rt).await;
                            }
                        }
                        SyncEngineMsg::TriggerSyncCycle => {
                            rt.reset_reconnect();
                            if rt.session.is_none() {
                                if rt.connect_task.is_none() {
                                    self.start_connect_task(&mut rt).await;
                                }
                            } else {
                                self.pump_if_online(&mut rt, true).await;
                            }
                        }
                        SyncEngineMsg::Shutdown { reply } => {
                            self.graceful_shutdown(&mut rt, &mut ws_in_rx).await;
                            send_reply(reply, Ok(()));
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    async fn handle_ws_io_event(&mut self, rt: &mut ActorRuntime, event: WsIoInboundEvent) {
        match event {
            WsIoInboundEvent::Frame { session_gen, frame } => {
                if rt.session.as_ref().is_none_or(|s| s.session_gen != session_gen) {
                    return;
                }
                rt.deferred_inbound_frames.push_back(frame);
                if rt.inbound_cas_gate_task.is_none() {
                    self.drain_deferred_inbound_frames(rt).await;
                }
            }
            WsIoInboundEvent::Closed { session_gen, error } => {
                if rt.session.as_ref().is_none_or(|s| s.session_gen != session_gen) {
                    return;
                }
                if let Some(err) = error {
                    tracing::warn!(%err, "ws full-duplex disconnected");
                }
                self.reset_disconnected(rt);
            }
        }
    }

    async fn handle_internal_event(&mut self, rt: &mut ActorRuntime, event: InternalSyncEvent) {
        match event {
            InternalSyncEvent::CatchupReady { attempt_gen, result } => {
                if attempt_gen != rt.connect_gen {
                    return;
                }
                rt.connect_task = None;
                match result {
                    Ok(prepared) => self.finish_connect_and_enter_full_duplex(rt, prepared).await,
                    Err(err) => {
                        tracing::warn!(%err, "ws connect_and_catchup failed");
                        let retry = !matches!(err, ClientEngineError::ServerIdMismatch { .. });
                        self.mark_offline_and_schedule_reconnect(rt, retry);
                    }
                }
            }
            InternalSyncEvent::CasUploadDone { session_gen, cmd_id, file_hash, result } => {
                rt.in_flight_uploads.remove(&cmd_id);
                if rt.session.as_ref().is_none_or(|s| s.session_gen != session_gen) {
                    return;
                }
                match result {
                    Ok(outcome) => {
                        let apply_res = {
                            let mut fctx = FullDuplexContext {
                                workspace: &mut self.workspace,
                                cas_store: &self.cas_store,
                                scheduler: &self.scheduler,
                                bootstrap: &self.bootstrap,
                                status_tx: &self.status_tx,
                                phase: &mut self.phase,
                                clock_anchor: &mut self.clock_anchor,
                                verified_cas_hashes: &mut rt.verified_cas,
                                pending_queries: &mut rt.pending_queries,
                                open_books: &mut rt.open_books,
                            };
                            apply_cas_upload_outcome(&mut fctx, cmd_id, file_hash, outcome).await
                        };
                        sync_keepalive(
                            &mut self.phase,
                            &self.status_tx,
                            &rt.open_books,
                            &self.bootstrap.runtime_cfg,
                        );
                        if let Err(err) = apply_res {
                            tracing::warn!(%err, ?cmd_id, "applying CAS upload completion failed");
                            self.reset_disconnected(rt);
                            return;
                        }
                        self.pump_if_online(rt, false).await;
                    }
                    Err(err) => {
                        tracing::warn!(%err, ?cmd_id, "background CAS upload failed");
                        self.reset_disconnected(rt);
                    }
                }
            }
            InternalSyncEvent::InboundCasGateDone { session_gen, result } => {
                rt.inbound_cas_gate_task = None;
                if rt.session.as_ref().is_none_or(|s| s.session_gen != session_gen) {
                    return;
                }
                match result {
                    Ok(()) => self.drain_deferred_inbound_frames(rt).await,
                    Err(err) => {
                        tracing::warn!(%err, "background inbound CAS strong-gate failed");
                        self.reset_disconnected(rt);
                    }
                }
            }
            InternalSyncEvent::BackfillDone { session_gen, book_id, result } => {
                rt.backfill_task = None;
                if rt.session.as_ref().is_none_or(|s| s.session_gen != session_gen) {
                    return;
                }
                match result {
                    Ok(()) => {
                        rt.backfill_consecutive_failures = 0;
                        rt.backfill_failed_this_round.remove(&book_id);
                        let remove_res: Result<(), ClientEngineError> = async {
                            let mut tx = self.workspace.write_db_mut().begin_local_write_tx().await?;
                            tx.work_write().remove_pending_historical_cas(book_id).await?;
                            tx.commit().await?;
                            Ok(())
                        }
                        .await;
                        if let Err(err) = remove_res {
                            tracing::warn!(%err, ?book_id, "failed to clear backfilled historical CAS row");
                        }
                        rt.idle_backfill_deadline = has_pending_historical_cas(&self.workspace)
                            .await
                            .then(|| Instant::now() + IDLE_CAS_BACKFILL_INTERVAL);
                    }
                    Err(err) => {
                        tracing::warn!(%err, ?book_id, "idle historical CAS backfill failed");
                        rt.backfill_failed_this_round.insert(book_id);
                        rt.backfill_consecutive_failures =
                            rt.backfill_consecutive_failures.saturating_add(1);
                        let delay = match select_next_historical_cas_entry(
                            &self.workspace,
                            &rt.backfill_failed_this_round,
                        )
                        .await
                        {
                            Ok(HistoricalBackfillSelection::Empty) => {
                                rt.idle_backfill_deadline = None;
                                return;
                            }
                            Ok(HistoricalBackfillSelection::Next(_)) => {
                                // Rotate cleanly to the next untried entry with modest pacing.
                                IDLE_CAS_BACKFILL_ROTATE_DELAY
                            }
                            Ok(HistoricalBackfillSelection::AllFailedThisRound(_)) | Err(_) => {
                                // Every remaining pending entry failed this round: reset rotation
                                // set and back off exponentially (500ms -> 30s).
                                rt.backfill_failed_this_round.clear();
                                backfill_exponential_backoff(rt.backfill_consecutive_failures)
                            }
                        };
                        rt.idle_backfill_deadline = Some(Instant::now() + delay);
                    }
                }
            }
        }
    }

    async fn drain_deferred_inbound_frames(&mut self, rt: &mut ActorRuntime) {
        while let Some(frame) = rt.deferred_inbound_frames.pop_front() {
            // If ServerDelta carries an AddBook whose blob is not yet registered in LocalCasRegistry,
            // offload the strong-gate download/verify onto a background task while preserving strict FIFO order.
            if let ServerWsFrame::ServerDelta { ref envelope, .. } = frame
                && let LibraryCommand::AddBook { file_hash, book_type, file_size, .. } =
                    envelope.command
                && self.cas_store.registry().lookup(file_hash) != Some((book_type, file_size))
            {
                rt.deferred_inbound_frames.push_front(frame);
                let (Some(s), Some(cc), Some(tok)) = (
                    rt.session.as_ref(),
                    self.content_client.clone(),
                    self.access_token.clone(),
                ) else {
                    self.reset_disconnected(rt);
                    return;
                };
                let session_gen = s.session_gen;
                let internal_tx = rt.internal_tx.clone();
                let req = LiveBookAssetRequirement { file_hash, book_type, file_size };
                rt.inbound_cas_gate_task = Some(tokio::spawn(async move {
                    let result = cc.ensure_live_books_present_in_place(&tok, &[req]).await;
                    if internal_tx
                        .send(InternalSyncEvent::InboundCasGateDone { session_gen, result })
                        .await
                        .is_err()
                    {
                        tracing::debug!("sync actor closed before inbound CAS gate completion");
                    }
                }));
                return;
            }

            let Some(ws_tx) = rt.session.as_ref().map(|s| s.ws_tx.clone()) else {
                rt.deferred_inbound_frames.clear();
                return;
            };
            let pump_after = matches!(
                &frame,
                ServerWsFrame::PushAck { .. } | ServerWsFrame::ClockDriftPaused { .. }
            );
            let outcome = {
                let mut fctx = FullDuplexContext {
                    workspace: &mut self.workspace,
                    cas_store: &self.cas_store,
                    scheduler: &self.scheduler,
                    bootstrap: &self.bootstrap,
                    status_tx: &self.status_tx,
                    phase: &mut self.phase,
                    clock_anchor: &mut self.clock_anchor,
                    verified_cas_hashes: &mut rt.verified_cas,
                    pending_queries: &mut rt.pending_queries,
                    open_books: &mut rt.open_books,
                };
                let res = handle_inbound_server_frame(&mut fctx, &ws_tx, frame).await;
                rt.query_deadlines.retain(|qid, _| fctx.pending_queries.contains_key(qid));
                res
            };
            sync_keepalive(
                &mut self.phase,
                &self.status_tx,
                &rt.open_books,
                &self.bootstrap.runtime_cfg,
            );
            match outcome {
                Ok(InboundFrameAction::Continue) => {
                    if pump_after {
                        self.pump_if_online(rt, false).await;
                        if rt.session.is_none() {
                            return;
                        }
                    }
                }
                Ok(InboundFrameAction::Disconnect(err)) | Err(err) => {
                    tracing::warn!(%err, "ws full-duplex disconnected");
                    self.reset_disconnected(rt);
                    return;
                }
            }
        }
    }

    async fn handle_keepalive_tick(&mut self, rt: &mut ActorRuntime) {
        let failed = if let (Some(s), Some(WsSyncPhase::FullDuplexSync { keepalive })) =
            (rt.session.as_ref(), self.phase.as_mut())
        {
            match send_keepalive_tick(
                &s.ws_tx,
                self.workspace.lsm_store(),
                keepalive,
                s.bound_user_id,
                &self.bootstrap.runtime_cfg,
            )
            .await
            {
                Ok(()) => false,
                Err(err) => {
                    tracing::warn!(%err, "keepalive tick failed");
                    true
                }
            }
        } else {
            false
        };
        if failed {
            self.reset_disconnected(rt);
        }
    }

    async fn start_idle_backfill(&mut self, rt: &mut ActorRuntime) {
        let (Some(s), Some(cc), Some(tok)) = (
            rt.session.as_ref(),
            self.content_client.clone(),
            self.access_token.clone(),
        ) else {
            rt.idle_backfill_deadline = None;
            return;
        };
        if rt.backfill_task.is_some() {
            return;
        }
        let manifest = match select_next_historical_cas_entry(
            &self.workspace,
            &rt.backfill_failed_this_round,
        )
        .await
        {
            Ok(HistoricalBackfillSelection::Empty) => {
                rt.idle_backfill_deadline = None;
                return;
            }
            Ok(HistoricalBackfillSelection::Next(m)) => m,
            Ok(HistoricalBackfillSelection::AllFailedThisRound(m)) => {
                rt.backfill_failed_this_round.clear();
                m
            }
            Err(err) => {
                tracing::warn!(%err, "failed to select pending historical CAS entry");
                rt.backfill_consecutive_failures =
                    rt.backfill_consecutive_failures.saturating_add(1);
                rt.idle_backfill_deadline =
                    Some(Instant::now() + backfill_exponential_backoff(rt.backfill_consecutive_failures));
                return;
            }
        };

        rt.idle_backfill_deadline = None;
        let session_gen = s.session_gen;
        let book_id = manifest.book_id;
        let internal_tx = rt.internal_tx.clone();
        rt.backfill_task = Some(tokio::spawn(async move {
            let result = cc.backfill_historical_cas_entry_in_place(&tok, &manifest).await;
            if internal_tx
                .send(InternalSyncEvent::BackfillDone { session_gen, book_id, result })
                .await
                .is_err()
            {
                tracing::debug!("sync actor closed before historical backfill completion");
            }
        }));
    }

    async fn handle_local_write(
        &mut self,
        rt: &mut ActorRuntime,
        batch: LocalWriteBatch,
        reply: oneshot::Sender<Result<LocalWriteOutcome, ClientEngineError>>,
    ) {
        let clock = LocalWriteClockInput {
            local_device_id: self.bootstrap.device_id,
            local_now_ms: current_wall_ts(),
        };
        let res: Result<LocalWriteOutcome, ClientEngineError> = async {
            let out = {
                let mut tx = self.workspace.write_db_mut().begin_local_write_tx().await?;
                let out = match batch {
                    LocalWriteBatch::Single(id, cmd) => {
                        submit_local_command(
                            &mut tx,
                            self.cas_store.registry(),
                            &self.bootstrap.runtime_cfg,
                            clock,
                            id,
                            cmd,
                        )
                        .await?
                    }
                    LocalWriteBatch::Fanout(cmds) => {
                        submit_single_tx_fanout(
                            &mut tx,
                            self.cas_store.registry(),
                            &self.bootstrap.runtime_cfg,
                            clock,
                            cmds,
                        )
                        .await?
                    }
                };
                tx.commit().await?;
                out
            };
            if !out.affected_footprint.slices.is_empty() {
                self.scheduler.invalidate_footprint(out.affected_footprint.clone()).await?;
            }
            if let Some(notice) = out.eviction_notice.clone() {
                let mut evicted_open = false;
                for &bid in notice.book_ids.iter() {
                    evicted_open |= rt.open_books.remove(&bid);
                }
                if evicted_open {
                    if let Err(err) = self.workspace.lsm_store().flush_sync() {
                        tracing::warn!(%err, "lsm flush before eviction failed");
                    }
                    sync_keepalive(
                        &mut self.phase,
                        &self.status_tx,
                        &rt.open_books,
                        &self.bootstrap.runtime_cfg,
                    );
                }
                self.scheduler.trigger_eviction(notice).await?;
            }
            Ok(out)
        }
        .await;
        let ok = res.is_ok();
        send_reply(reply, res);
        if ok {
            self.pump_if_online(rt, false).await;
        }
    }

    async fn handle_book_closed(
        &mut self,
        rt: &mut ActorRuntime,
        book_id: BookId,
        (tail_hdr, tail_payload): (LocalTelemetryHeader, TelemetryPayload),
        close_header: LocalTelemetryHeader,
        reply: oneshot::Sender<Result<(), ClientEngineError>>,
    ) {
        let tail_ms = tail_hdr.wall_time_ms;
        let (ws_state, _, _, lsm) = self.workspace.split_handles_mut();
        let res =
            flush_book_close_or_eviction_tail(lsm, ws_state, tail_hdr, tail_payload, close_header)
                .map(|_| ());
        if res.is_ok() {
            rt.last_progress_at.insert(book_id, tail_ms);
            rt.open_books.remove(&book_id);
            sync_keepalive(
                &mut self.phase,
                &self.status_tx,
                &rt.open_books,
                &self.bootstrap.runtime_cfg,
            );
            if matches!(self.phase, Some(WsSyncPhase::FullDuplexSync { .. }))
                && let Some(s) = rt.session.as_ref()
                && let Err(err) =
                    flush_pending_telemetry_batch(&s.ws_tx, self.workspace.lsm_store(), s.bound_user_id)
                        .await
            {
                tracing::warn!(%err, "failed to flush closing tail telemetry batch");
                self.reset_disconnected(rt);
            }
        }
        send_reply(reply, res);
    }

    fn handle_record_telemetry(
        &mut self,
        rt: &mut ActorRuntime,
        header: LocalTelemetryHeader,
        payload: TelemetryPayload,
        reply: oneshot::Sender<Result<(), ClientEngineError>>,
    ) {
        let debounce_ms =
            duration_ms_i64(self.bootstrap.runtime_cfg.progress_sample_debounce().min().get());
        let is_progress = matches!(&payload, TelemetryPayload::ProgressSample { .. });
        let debounced =
            matches!(&payload, TelemetryPayload::ProgressSample { is_closing_flush: false, .. })
                && rt.last_progress_at.get(&header.book_id).is_some_and(|prev| {
                    let delta = header.wall_time_ms.as_millis().saturating_sub(prev.as_millis());
                    delta >= 0 && delta < debounce_ms
                });
        if debounced {
            send_reply(reply, Ok(()));
            return;
        }
        let (bid, wall_ms) = (header.book_id, header.wall_time_ms);
        let (ws_state, _, _, lsm) = self.workspace.split_handles_mut();
        let res = record_local_telemetry_event(lsm, ws_state, header, payload).map(|_| ());
        if res.is_ok() && is_progress {
            rt.last_progress_at.insert(bid, wall_ms);
        }
        send_reply(reply, res);
    }

    async fn handle_query_progress(
        &mut self,
        rt: &mut ActorRuntime,
        book_id: BookId,
        reply: oneshot::Sender<Result<Option<CrossDeviceProgressPrompt>, ClientEngineError>>,
    ) {
        if !matches!(self.phase, Some(WsSyncPhase::FullDuplexSync { .. })) {
            send_reply(reply, Ok(None));
            return;
        }
        let Some(ws_tx) = rt.session.as_ref().map(|s| s.ws_tx.clone()) else {
            send_reply(reply, Ok(None));
            return;
        };
        match open_book_instant_resume(self.workspace.lsm_store(), book_id) {
            Ok(local_position) => {
                let query_id = QueryId::from_uuid(uuid::Uuid::new_v4());
                let deadline = Instant::now()
                    + self.bootstrap.runtime_cfg.cross_device_progress_query_timeout().get();
                if let Err(err) = send_ws_frame_queued(
                    &ws_tx,
                    ClientWsFrame::QueryBookProgressList { query_id, book_id },
                )
                .await
                {
                    tracing::warn!(%err, "failed to send cross-device progress query");
                    send_reply(reply, Ok(None));
                    self.reset_disconnected(rt);
                } else {
                    rt.pending_queries
                        .insert(query_id, PendingProgressQuery { local_position, reply });
                    rt.query_deadlines.insert(query_id, deadline);
                }
            }
            Err(err) => send_reply(reply, Err(err)),
        }
    }

    fn can_auto_connect(&self) -> bool {
        self.workspace.state().bound_identity().is_some()
            && self.content_client.is_some()
            && self.access_token.is_some()
    }

    fn mark_offline_and_schedule_reconnect(&mut self, rt: &mut ActorRuntime, retry: bool) {
        self.phase = None;
        self.status_tx.send_replace(SyncConnectionSnapshot::OfflineLocalOnly);
        if retry {
            rt.schedule_reconnect(self.can_auto_connect());
        } else {
            rt.reset_reconnect();
        }
    }

    async fn start_connect_task(&mut self, rt: &mut ActorRuntime) {
        let Some((bound_server_id, bound_user_id)) = self.workspace.state().bound_identity() else {
            return;
        };
        let (Some(cc), Some(tok)) = (self.content_client.clone(), self.access_token.clone()) else {
            return;
        };
        let max_ever_sent = self.bootstrap.runtime_cfg.max_unacked_ever_sent().get();
        let (after_cursor, ever_sent_cmd_ids) =
            match load_subscribe_cursor_and_ever_sent(&mut self.workspace, bound_server_id, max_ever_sent).await {
                Ok(pair) => pair,
                Err(err) => {
                    tracing::warn!(%err, "failed to load subscribe cursor for connect");
                    self.mark_offline_and_schedule_reconnect(rt, true);
                    return;
                }
            };
        rt.connect_gen = rt.connect_gen.wrapping_add(1);
        let attempt_gen = rt.connect_gen;
        self.phase = Some(WsSyncPhase::Authenticating);
        let params = ConnectNetworkParams {
            content_client: cc,
            access_token: tok,
            bootstrap: self.bootstrap.clone(),
            bound_server_id,
            bound_user_id,
            after_cursor,
            ever_sent_cmd_ids,
            status_tx: self.status_tx.clone(),
        };
        let internal_tx = rt.internal_tx.clone();
        rt.connect_task = Some(tokio::spawn(async move {
            let result = run_connect_and_catchup_network(params).await;
            if internal_tx
                .send(InternalSyncEvent::CatchupReady { attempt_gen, result })
                .await
                .is_err()
            {
                tracing::debug!("sync actor closed before connect catchup completion");
            }
        }));
    }

    async fn finish_connect_and_enter_full_duplex(
        &mut self,
        rt: &mut ActorRuntime,
        prepared: PreparedCatchupSession,
    ) {
        match commit_prepared_catchup(
            &mut self.workspace,
            &self.cas_store,
            &self.scheduler,
            &self.bootstrap,
            &mut self.clock_anchor,
            &prepared,
        )
        .await
        {
            Ok(evicted_ids) => {
                for bid in evicted_ids {
                    rt.open_books.remove(&bid);
                }
            }
            Err(err) => {
                tracing::warn!(%err, "ws catchup local commit failed");
                self.mark_offline_and_schedule_reconnect(rt, true);
                return;
            }
        }
        rt.reset_reconnect();
        tracing::debug!(
            bound_server_id = ?prepared.bound_server_id,
            bound_user_id = ?prepared.bound_user_id,
            head_seq = prepared.head_cursor.server_seq().as_u64(),
            "ws catchup complete"
        );
        rt.session_gen = rt.session_gen.wrapping_add(1);
        let session_gen = rt.session_gen;
        let (ws_tx, reader_task, writer_task) =
            spawn_ws_io_tasks(prepared.ws, session_gen, rt.ws_in_tx.clone());
        let idle_iv = self.bootstrap.runtime_cfg.idle_keepalive_interval().min().get();
        self.phase = Some(WsSyncPhase::FullDuplexSync {
            keepalive: KeepaliveMode::IdleUi { next_ping_deadline: Instant::now() + idle_iv },
        });
        sync_keepalive(
            &mut self.phase,
            &self.status_tx,
            &rt.open_books,
            &self.bootstrap.runtime_cfg,
        );
        rt.session = Some(ActiveWsSession {
            session_gen,
            ws_tx,
            reader_task,
            writer_task,
            bound_user_id: prepared.bound_user_id,
        });
        rt.verified_cas.clear();
        rt.abort_background_session_tasks();
        rt.backfill_failed_this_round.clear();
        rt.backfill_consecutive_failures = 0;
        rt.idle_backfill_deadline = has_pending_historical_cas(&self.workspace)
            .await
            .then(|| Instant::now() + IDLE_CAS_BACKFILL_INTERVAL);
        self.pump_if_online(rt, true).await;
    }

    async fn pump_if_online(&mut self, rt: &mut ActorRuntime, flush_telemetry: bool) {
        if !matches!(self.phase, Some(WsSyncPhase::FullDuplexSync { .. })) {
            return;
        }
        let (Some((session_gen, ws_tx, bound_user_id)), Some(cc), Some(tok)) = (
            rt.session.as_ref().map(|s| (s.session_gen, s.ws_tx.clone(), s.bound_user_id)),
            self.content_client.clone(),
            self.access_token.clone(),
        ) else {
            return;
        };

        match collect_unverified_add_books(&mut self.workspace, &rt.verified_cas, &rt.in_flight_uploads).await {
            Ok(jobs) => {
                for job in jobs {
                    let (cc_clone, tok_clone, tx_clone) =
                        (cc.clone(), tok.clone(), rt.internal_tx.clone());
                    let handle = tokio::spawn(async move {
                        let result = run_cas_upload_job(cc_clone, tok_clone, job).await;
                        if tx_clone
                            .send(InternalSyncEvent::CasUploadDone {
                                session_gen,
                                cmd_id: job.cmd_id,
                                file_hash: job.file_hash,
                                result,
                            })
                            .await
                            .is_err()
                        {
                            tracing::debug!("sync actor closed before CAS upload completion");
                        }
                    });
                    rt.in_flight_uploads.insert(job.cmd_id);
                    rt.upload_tasks.push(handle);
                }
                rt.upload_tasks.retain(|h| !h.is_finished());
            }
            Err(err) => {
                tracing::warn!(%err, "failed to collect unverified AddBook outbox rows");
                self.reset_disconnected(rt);
                return;
            }
        }

        let step: Result<(), ClientEngineError> = async {
            let mut fctx = FullDuplexContext {
                workspace: &mut self.workspace,
                cas_store: &self.cas_store,
                scheduler: &self.scheduler,
                bootstrap: &self.bootstrap,
                status_tx: &self.status_tx,
                phase: &mut self.phase,
                clock_anchor: &mut self.clock_anchor,
                verified_cas_hashes: &mut rt.verified_cas,
                pending_queries: &mut rt.pending_queries,
                open_books: &mut rt.open_books,
            };
            push_ready_outbox_batch(&mut fctx, &ws_tx).await?;
            if flush_telemetry {
                let _n =
                    flush_pending_telemetry_batch(&ws_tx, fctx.workspace.lsm_store(), bound_user_id)
                        .await?;
            }
            Ok(())
        }
        .await;
        if let Err(err) = step {
            tracing::warn!(%err, "full-duplex outbound pump failed");
            self.reset_disconnected(rt);
        }
    }

    fn reset_disconnected(&mut self, rt: &mut ActorRuntime) {
        if let Some(session) = rt.session.take() {
            session.reader_task.abort();
            session.writer_task.abort();
        }
        rt.abort_all_background_tasks();
        rt.verified_cas.clear();
        rt.idle_backfill_deadline = None;
        rt.backfill_failed_this_round.clear();
        rt.backfill_consecutive_failures = 0;
        rt.clear_queries();
        self.mark_offline_and_schedule_reconnect(rt, true);
    }

    async fn graceful_shutdown(
        &mut self,
        rt: &mut ActorRuntime,
        ws_in_rx: &mut mpsc::Receiver<WsIoInboundEvent>,
    ) {
        rt.abort_all_background_tasks();
        if let Some(session) = rt.session.take() {
            if let Err(err) = tokio::time::timeout(
                Duration::from_millis(50),
                session.ws_tx.send(WsOutboundMsg::Close),
            )
            .await
            {
                tracing::debug!(%err, "ws close send timed out during shutdown");
            }
            let dl = Instant::now() + Duration::from_millis(50);
            while let Ok(Some(ev)) = tokio::time::timeout_at(dl, ws_in_rx.recv()).await {
                match ev {
                    WsIoInboundEvent::Frame {
                        session_gen,
                        frame: ServerWsFrame::ReadingPulseAck { acked_cursors, .. },
                    } if session_gen == session.session_gen => {
                        if let Err(err) =
                            self.workspace.lsm_store_mut().advance_upload_cursors(&acked_cursors)
                        {
                            tracing::warn!(%err, "shutdown drain cursor advance failed");
                        }
                    }
                    WsIoInboundEvent::Closed { session_gen, .. }
                        if session_gen == session.session_gen =>
                    {
                        break;
                    }
                    WsIoInboundEvent::Frame { .. } | WsIoInboundEvent::Closed { .. } => {}
                }
            }
            session.reader_task.abort();
            session.writer_task.abort();
        }
        rt.reset_reconnect();
        self.phase = None;
        rt.clear_queries();
        if let Err(err) = self.workspace.lsm_store().flush_sync() {
            tracing::warn!(%err, "lsm flush_sync failed on shutdown");
        }
        self.status_tx.send_replace(SyncConnectionSnapshot::OfflineLocalOnly);
    }
}

struct ActiveWsSession {
    session_gen: u64,
    ws_tx: WsOutboundTx,
    reader_task: JoinHandle<()>,
    writer_task: JoinHandle<()>,
    bound_user_id: UserId,
}

enum LocalWriteBatch {
    Single(CommandId, LibraryCommand),
    Fanout(Vec<(CommandId, LibraryCommand)>),
}

struct ActorRuntime {
    internal_tx: mpsc::Sender<InternalSyncEvent>,
    ws_in_tx: mpsc::Sender<WsIoInboundEvent>,
    session_gen: u64,
    connect_gen: u64,
    session: Option<ActiveWsSession>,
    connect_task: Option<JoinHandle<()>>,
    inbound_cas_gate_task: Option<JoinHandle<()>>,
    backfill_task: Option<JoinHandle<()>>,
    upload_tasks: Vec<JoinHandle<()>>,
    in_flight_uploads: HashSet<CommandId>,
    deferred_inbound_frames: VecDeque<ServerWsFrame>,
    verified_cas: HashSet<ContentHash>,
    open_books: BTreeSet<BookId>,
    last_progress_at: HashMap<BookId, Timestamp>,
    pending_queries: HashMap<QueryId, PendingProgressQuery>,
    query_deadlines: HashMap<QueryId, Instant>,
    idle_backfill_deadline: Option<Instant>,
    backfill_failed_this_round: HashSet<BookId>,
    backfill_consecutive_failures: u32,
    reconnect_deadline: Option<Instant>,
    reconnect_consecutive_failures: u32,
}

impl ActorRuntime {
    fn new(
        internal_tx: mpsc::Sender<InternalSyncEvent>,
        ws_in_tx: mpsc::Sender<WsIoInboundEvent>,
    ) -> Self {
        Self {
            internal_tx,
            ws_in_tx,
            session_gen: 0,
            connect_gen: 0,
            session: None,
            connect_task: None,
            inbound_cas_gate_task: None,
            backfill_task: None,
            upload_tasks: Vec::new(),
            in_flight_uploads: HashSet::new(),
            deferred_inbound_frames: VecDeque::new(),
            verified_cas: HashSet::new(),
            open_books: BTreeSet::new(),
            last_progress_at: HashMap::new(),
            pending_queries: HashMap::new(),
            query_deadlines: HashMap::new(),
            idle_backfill_deadline: None,
            backfill_failed_this_round: HashSet::new(),
            backfill_consecutive_failures: 0,
            reconnect_deadline: None,
            reconnect_consecutive_failures: 0,
        }
    }

    fn schedule_reconnect(&mut self, can_connect: bool) {
        if !can_connect {
            self.reset_reconnect();
            return;
        }
        let delay = reconnect_exponential_backoff(self.reconnect_consecutive_failures);
        self.reconnect_consecutive_failures =
            self.reconnect_consecutive_failures.saturating_add(1);
        self.reconnect_deadline = Some(Instant::now() + delay);
    }

    fn reset_reconnect(&mut self) {
        self.reconnect_deadline = None;
        self.reconnect_consecutive_failures = 0;
    }

    fn abort_background_session_tasks(&mut self) {
        if let Some(h) = self.inbound_cas_gate_task.take() {
            h.abort();
        }
        if let Some(h) = self.backfill_task.take() {
            h.abort();
        }
        for h in self.upload_tasks.drain(..) {
            h.abort();
        }
        self.in_flight_uploads.clear();
        self.deferred_inbound_frames.clear();
    }

    fn abort_all_background_tasks(&mut self) {
        if let Some(h) = self.connect_task.take() {
            h.abort();
        }
        self.abort_background_session_tasks();
    }

    fn clear_queries(&mut self) {
        self.query_deadlines.clear();
        for (_, q) in self.pending_queries.drain() {
            send_reply(q.reply, Ok(None));
        }
    }

    fn expire_queries(&mut self, now: Instant) {
        let expired: Vec<QueryId> = self
            .query_deadlines
            .iter()
            .filter_map(|(&id, &dl)| (dl <= now).then_some(id))
            .collect();
        for id in expired {
            self.query_deadlines.remove(&id);
            if let Some(q) = self.pending_queries.remove(&id) {
                send_reply(q.reply, Ok(None));
            }
        }
    }
}

fn backfill_exponential_backoff(consecutive_failures: u32) -> Duration {
    let shift = consecutive_failures.saturating_sub(1).min(6);
    let factor = 1_u32.checked_shl(shift).unwrap_or(u32::MAX);
    IDLE_CAS_BACKFILL_BACKOFF_BASE
        .saturating_mul(factor)
        .min(IDLE_CAS_BACKFILL_BACKOFF_MAX)
}

fn reconnect_exponential_backoff(consecutive_failures: u32) -> Duration {
    let shift = consecutive_failures.min(5);
    let secs = RECONNECT_BACKOFF_BASE_SECS
        .saturating_mul(1u64.checked_shl(shift).unwrap_or(32))
        .min(RECONNECT_BACKOFF_MAX_SECS);
    Duration::from_secs(secs)
}

fn duration_ms_i64(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}
fn current_wall_ts() -> Timestamp {
    Timestamp::from_millis(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, duration_ms_i64))
}
fn send_reply<T>(reply: oneshot::Sender<T>, value: T) {
    if reply.send(value).is_err() {
        tracing::debug!("sync_engine reply dropped");
    }
}
async fn sleep_until_opt(dl: Option<Instant>) {
    match dl {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}
async fn has_pending_historical_cas(ws: &WorkspaceHandle) -> bool {
    match query_pending_historical_cas(ws.read_pool(), NonZeroUsize::MIN).await {
        Ok(rows) => !rows.is_empty(),
        Err(err) => {
            tracing::warn!(%err, "failed to probe pending_historical_cas");
            false
        }
    }
}

fn sync_keepalive(
    phase: &mut Option<WsSyncPhase>,
    status_tx: &watch::Sender<SyncConnectionSnapshot>,
    open_books: &BTreeSet<BookId>,
    cfg: &ValidatedRuntimeConfig,
) {
    let Some(WsSyncPhase::FullDuplexSync { keepalive }) = phase.as_mut() else {
        return;
    };
    let clock_drift_paused = matches!(
        *status_tx.borrow(),
        SyncConnectionSnapshot::OnlineFullDuplex { clock_drift_paused: true, .. }
    );
    let mut iter = open_books.iter().copied();
    let active_reading = match iter.next().map(|first| {
        let mut set = NonEmptySet::singleton(first);
        for id in iter {
            set.insert(id);
        }
        set
    }) {
        Some(books) => {
            let next_pulse_deadline = match keepalive {
                KeepaliveMode::ActiveReading { next_pulse_deadline, .. } => *next_pulse_deadline,
                KeepaliveMode::IdleUi { .. } => {
                    Instant::now() + cfg.active_reading_pulse_interval().min().get()
                }
            };
            *keepalive = KeepaliveMode::ActiveReading { open_books: books, next_pulse_deadline };
            true
        }
        None => {
            if matches!(keepalive, KeepaliveMode::ActiveReading { .. }) {
                *keepalive = KeepaliveMode::IdleUi {
                    next_ping_deadline: Instant::now() + cfg.idle_keepalive_interval().min().get(),
                };
            }
            false
        }
    };
    status_tx.send_replace(SyncConnectionSnapshot::OnlineFullDuplex {
        active_reading,
        clock_drift_paused,
    });
}

impl SyncEngineHandle {
    fn closed() -> ClientEngineError {
        ClientEngineError::ActorChannelClosed { actor: "sync_engine" }
    }

    async fn request<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T, ClientEngineError>>) -> SyncEngineMsg,
    ) -> Result<T, ClientEngineError> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(build(reply)).await.map_err(|_| Self::closed())?;
        rx.await.map_err(|_| Self::closed())?
    }

    pub fn status_receiver(&self) -> watch::Receiver<SyncConnectionSnapshot> {
        self.status_rx.clone()
    }

    pub async fn submit_local_command(
        &self,
        command_id: CommandId,
        command: LibraryCommand,
    ) -> Result<LocalWriteOutcome, ClientEngineError> {
        self.request(|reply| SyncEngineMsg::SubmitLocalCommand { command_id, command, reply })
            .await
    }

    pub async fn submit_fanout_commands(
        &self,
        commands: Vec<(CommandId, LibraryCommand)>,
    ) -> Result<LocalWriteOutcome, ClientEngineError> {
        self.request(|reply| SyncEngineMsg::SubmitFanoutCommands { commands, reply }).await
    }

    pub async fn on_book_opened(
        &self,
        book_id: BookId,
    ) -> Result<Option<BookLatestPosition>, ClientEngineError> {
        self.request(|reply| SyncEngineMsg::OnBookOpened { book_id, reply }).await
    }

    pub async fn on_book_closed(
        &self,
        book_id: BookId,
        tail_progress: (LocalTelemetryHeader, TelemetryPayload),
        close_header: LocalTelemetryHeader,
    ) -> Result<(), ClientEngineError> {
        self.request(|reply| SyncEngineMsg::OnBookClosed {
            book_id,
            tail_progress,
            close_header,
            reply,
        })
        .await
    }

    pub async fn record_telemetry(
        &self,
        header: LocalTelemetryHeader,
        payload: TelemetryPayload,
    ) -> Result<(), ClientEngineError> {
        self.request(|reply| SyncEngineMsg::RecordTelemetry { header, payload, reply }).await
    }

    /// Rule D-9(4): Async cross-device progress query bounded by `CROSS_DEVICE_PROGRESS_QUERY_TIMEOUT`; silent fallback on offline/timeout.
    pub async fn query_cross_device_progress(
        &self,
        book_id: BookId,
    ) -> Result<Option<CrossDeviceProgressPrompt>, ClientEngineError> {
        self.request(|reply| SyncEngineMsg::QueryCrossDeviceProgress { book_id, reply }).await
    }

    pub async fn update_bearer_token(&self, access_token: String) -> Result<(), ClientEngineError> {
        self.tx
            .send(SyncEngineMsg::UpdateBearerToken { access_token })
            .await
            .map_err(|_| Self::closed())
    }

    pub async fn trigger_sync_cycle(&self) -> Result<(), ClientEngineError> {
        self.tx
            .send(SyncEngineMsg::TriggerSyncCycle)
            .await
            .map_err(|_| Self::closed())
    }

    pub async fn shutdown(&self) -> Result<(), ClientEngineError> {
        self.request(|reply| SyncEngineMsg::Shutdown { reply }).await
    }
}
