//! Crate-private three-gate subscribe catch-up, Rule D-7(3) drift latch, and Rule D-9(1) two-step
//! push commit helpers for [`crate::actor::UserLibraryActor`].

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    time::Duration,
};

use shiro_crypto::{compute_chain_step_bytes, compute_genesis_chain_hash};
use shiro_domain::{BookId, ChainHash, CommandId, DeviceId, ServerId, SessionId, Timestamp, UserId};
use shiro_error_catalog::ErrorCode;
use shiro_protocol as proto;
use shiro_sqlite_models::ConnectionDrainBarrier;
use shiro_sync_kernel as sk;
use shiro_telemetry as tel;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::{
    ServerError, ServerRuntimeConfig,
    actor::{
        catchup::{self, CatchUpPlan, Gate2Anchor},
        types::{
            ActiveDeviceSession, ActorLifecycleState, ManagedSession, PushBatchOutcome,
            SessionDeliveryState, SessionDriftLatch, SubscribeSessionInput, UserLibraryMsg,
        },
        user_actor_wake_ops,
    },
    cas::CasRegistry,
    db::{
        identity_db::{IdentityReadPool, IdentityWriteDb},
        projection_db::{
            PinnedProjectionTx, PinnedWatermarkAnchor, ProjectionReadHandle, ProjectionReadPool,
            ProjectionWriteDb,
        },
        projection_writeback::ServerFourPhasePlan,
    },
};

type PinInitPayload = (PinnedWatermarkAnchor, Vec<BookId>);

pub(crate) struct SubscribeCtx<'a> {
    pub(crate) lsm: &'a tel::ServerLsmStore,
    pub(crate) proj_read: &'a ProjectionReadPool,
    pub(crate) cas_registry: &'a CasRegistry,
    pub(crate) config: &'a ServerRuntimeConfig,
    pub(crate) lifecycle: ActorLifecycleState,
    pub(crate) server_clock_floor_ms: &'a mut Timestamp,
    pub(crate) sessions: &'a mut HashMap<DeviceId, ManagedSession>,
    pub(crate) actor_tx: mpsc::WeakSender<UserLibraryMsg>,
}

pub(crate) struct PushCtx<'a> {
    pub(crate) user_id: UserId,
    pub(crate) lsm: &'a mut tel::ServerLsmStore,
    pub(crate) proj_write: &'a mut ProjectionWriteDb,
    pub(crate) proj_read: &'a ProjectionReadPool,
    pub(crate) cas_registry: &'a CasRegistry,
    pub(crate) config: &'a ServerRuntimeConfig,
    pub(crate) lifecycle: &'a mut ActorLifecycleState,
    pub(crate) server_clock_floor_ms: &'a mut Timestamp,
    pub(crate) cached_server_id: &'a mut Option<ServerId>,
    pub(crate) sessions: &'a mut HashMap<DeviceId, ManagedSession>,
}

struct PinStreamArgs {
    rh: ProjectionReadHandle,
    pin_tx: oneshot::Sender<Result<PinInitPayload, ServerError>>,
    plan_rx: oneshot::Receiver<(CatchUpPlan, tel::ServerLsmSnapshot)>,
    cfg: proto::ValidatedRuntimeConfig,
    out_tx: mpsc::Sender<proto::ServerWsFrame>,
    after_seq: proto::ServerSeq,
    device_id: DeviceId,
    session_id: SessionId,
    actor_tx: mpsc::WeakSender<UserLibraryMsg>,
}

pub(crate) async fn handle_subscribe_catchup_impl(
    ctx: SubscribeCtx<'_>,
    input: SubscribeSessionInput,
) -> Result<(), ServerError> {
    if ctx.lifecycle != ActorLifecycleState::Active {
        return Err(ServerError::ActorChannelClosed { actor: "user_library_actor" });
    }
    let cfg = &ctx.config.runtime;
    if input.ever_sent_cmd_ids.len() > cfg.max_unacked_ever_sent().get() {
        return Err(ServerError::ProtocolRejection { code: ErrorCode::SubscribeBudgetExceeded });
    }
    let after_cursor = proto::TimelineCursor::try_from_wire(
        input.after_seq,
        input.after_event_id,
        input.after_chain_hash,
    )
    .map_err(|code| ServerError::ProtocolRejection { code })?;

    // Gate ①: Device Connection Fencing — never silently drop DeviceFenced when channel is full.
    if let Some(old) = ctx.sessions.remove(&input.device_id) {
        let fenced = proto::ServerWsFrame::ProtocolError {
            code: ErrorCode::DeviceFenced,
            fatal: true,
        };
        if let Err(mpsc::error::TrySendError::Full(frame)) = old.info.outbound_tx.try_send(fenced) {
            let old_tx = old.info.outbound_tx;
            tokio::spawn(async move {
                if tokio::time::timeout(Duration::from_millis(250), old_tx.send(frame))
                    .await
                    .is_err()
                {
                    tracing::debug!(
                        "fenced device outbound channel closed or timed out before DeviceFenced"
                    );
                }
            });
        }
    }

    let (rh, (pin_tx, pin_rx), (plan_tx, plan_rx)) =
        (ctx.proj_read.checkout(), oneshot::channel(), oneshot::channel());
    tokio::spawn(run_pin_and_stream(PinStreamArgs {
        rh,
        pin_tx,
        plan_rx,
        cfg: cfg.clone(),
        out_tx: input.outbound_tx.clone(),
        after_seq: input.after_seq,
        device_id: input.device_id,
        session_id: input.session_id,
        actor_tx: ctx.actor_tx,
    }));

    let (pinned_anchor, tombstoned_book_ids) = pin_rx
        .await
        .map_err(|_| ServerError::ActorChannelClosed { actor: "subscribe_pin_task" })??;
    let lsm_snap = ctx.lsm.snapshot();
    let effective_now = user_actor_wake_ops::advance_effective_server_now(ctx.server_clock_floor_ms);
    let plan = catchup::plan_catchup_after_gate2_with_tombstones(
        after_cursor,
        &input.ever_sent_cmd_ids,
        Gate2Anchor { anchor: pinned_anchor, tombstoned_book_ids: Some(&tombstoned_book_ids) },
        &lsm_snap,
        ctx.cas_registry,
        cfg,
        effective_now,
    )?;
    let head_seq = plan.head_cursor().server_seq();
    let device_id = input.device_id;
    ctx.sessions.insert(
        device_id,
        ManagedSession {
            info: ActiveDeviceSession {
                session_id: input.session_id,
                device_id,
                outbound_tx: input.outbound_tx,
                drift_latch: SessionDriftLatch::initial(),
            },
            delivery: SessionDeliveryState::CatchingUp {
                head_seq,
                buffered_live: VecDeque::new(),
            },
        },
    );
    if plan_tx.send((plan, lsm_snap)).is_err() {
        ctx.sessions.remove(&device_id);
        return Err(ServerError::ActorChannelClosed { actor: "subscribe_stream_task" });
    }
    Ok(())
}

async fn run_pin_and_stream(mut args: PinStreamArgs) -> Result<(), ServerError> {
    let pin_res = match args.rh.begin_read_tx().await {
        Ok(rtx) => rtx.pin_watermark_first().await,
        Err(err) => Err(err),
    };
    let (anchor, mut pinned_tx) = match pin_res {
        Ok(pair) => pair,
        Err(err) => {
            if args.pin_tx.send(Err(err.into())).is_err() {
                tracing::debug!("subscribe pin receiver dropped before pin error delivery");
            }
            return Ok(());
        }
    };
    let tombstoned_book_ids = if matches!(anchor.watermark, tel::ProjectedWatermark::At { .. }) {
        match pinned_tx.collect_tombstoned_book_ids().await {
            Ok(ids) => ids,
            Err(err) => {
                if let Err(fin_err) = pinned_tx.finish().await {
                    tracing::debug!(%fin_err, "failed to finish pinned tx after tombstone error");
                }
                if args.pin_tx.send(Err(err.into())).is_err() {
                    tracing::debug!("subscribe pin receiver dropped before tombstone error");
                }
                return Ok(());
            }
        }
    } else {
        Vec::new()
    };
    if args.pin_tx.send(Ok((anchor, tombstoned_book_ids))).is_err() {
        return pinned_tx.finish().await.map_err(ServerError::from);
    }
    let Ok((plan, snap)) = args.plan_rx.await else {
        return pinned_tx.finish().await.map_err(ServerError::from);
    };

    let stream_res = catchup::stream_catchup_frames(
        plan,
        pinned_tx,
        snap,
        &args.cfg,
        &args.out_tx,
        args.after_seq,
    )
    .await;
    if let Err(err) = stream_res {
        notify_abort_catchup(&args.actor_tx, args.device_id, args.session_id).await;
        return Err(err);
    }

    // Drain any live ServerDelta frames buffered during catch-up strictly AFTER CaughtUp,
    // transitioning the session to Live once the actor observes an empty buffer.
    loop {
        let Some(actor_tx) = args.actor_tx.upgrade() else {
            return Ok(());
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        if actor_tx
            .send(UserLibraryMsg::DrainCatchUpBuffer {
                device_id: args.device_id,
                session_id: args.session_id,
                reply: reply_tx,
            })
            .await
            .is_err()
        {
            return Ok(());
        }
        let Ok(Some(buffered)) = reply_rx.await else {
            return Ok(());
        };
        for frame in buffered {
            if args.out_tx.send(frame).await.is_err() {
                notify_abort_catchup(&args.actor_tx, args.device_id, args.session_id).await;
                return Err(ServerError::ActorChannelClosed { actor: "ws_outbound" });
            }
        }
    }
}

async fn notify_abort_catchup(
    actor_tx: &mpsc::WeakSender<UserLibraryMsg>,
    device_id: DeviceId,
    session_id: SessionId,
) {
    if let Some(tx) = actor_tx.upgrade()
        && let Err(err) = tx.send(UserLibraryMsg::AbortCatchUp { device_id, session_id }).await
    {
        tracing::debug!(%err, "actor closed before AbortCatchUp notification");
    }
}

pub(crate) fn handle_resume_push_impl(
    sessions: &mut HashMap<DeviceId, ManagedSession>,
    session_id: SessionId,
    device_id: DeviceId,
    pause_epoch: proto::PauseEpoch,
) -> Result<bool, ServerError> {
    let Some(active) = sessions.get_mut(&device_id).filter(|s| s.info.session_id == session_id)
    else {
        return Err(ServerError::ProtocolRejection { code: ErrorCode::DeviceFenced });
    };
    if active.info.drift_latch.drift_paused && active.info.drift_latch.pause_epoch == pause_epoch {
        active.info.drift_latch.drift_paused = false;
        return Ok(true);
    }
    Ok(false)
}

pub(crate) async fn handle_push_batch_impl(
    ctx: PushCtx<'_>,
    session_id: SessionId,
    device_id: DeviceId,
    envelopes: Vec<proto::CommandEnvelope>,
) -> Result<PushBatchOutcome, ServerError> {
    let PushCtx {
        user_id,
        lsm,
        proj_write,
        proj_read,
        cas_registry,
        config,
        lifecycle,
        server_clock_floor_ms,
        cached_server_id,
        sessions,
    } = ctx;
    if *lifecycle != ActorLifecycleState::Active {
        return Err(ServerError::ActorChannelClosed { actor: "user_library_actor" });
    }
    let cfg = &config.runtime;
    let effective_now = user_actor_wake_ops::advance_effective_server_now(server_clock_floor_ms);
    let snap = lsm.snapshot();
    let Some(active) = sessions.get_mut(&device_id).filter(|s| s.info.session_id == session_id)
    else {
        return Err(ServerError::ProtocolRejection { code: ErrorCode::DeviceFenced });
    };
    if active.info.drift_latch.drift_paused || envelopes.is_empty() {
        return Ok(PushBatchOutcome::Acks(Vec::new()));
    }
    let drift_u64 = u64::try_from(cfg.max_clock_drift().get().as_millis()).unwrap_or(u64::MAX);
    let max_allowed = effective_now.as_millis().max(0).cast_unsigned().saturating_add(drift_u64);
    let mut has_new = false;
    for env in &envelopes {
        if snap.get_applied_command(env.command_id)?.is_none() {
            has_new = true;
            if env.hlc.wall_ms() > max_allowed {
                active.info.drift_latch.drift_paused = true;
                active.info.drift_latch.pause_epoch = active
                    .info
                    .drift_latch
                    .pause_epoch
                    .next()
                    .unwrap_or(proto::PauseEpoch::new(u64::MAX));
                return Ok(PushBatchOutcome::DriftPaused {
                    pause_epoch: active.info.drift_latch.pause_epoch,
                    server_now_ms: effective_now,
                });
            }
        }
    }
    if !has_new {
        let acks = envelopes
            .iter()
            .map(|e| {
                resolve_idempotent_ack(&snap, e.command_id)?
                    .ok_or(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted })
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(PushBatchOutcome::Acks(acks));
    }

    let head_cursor = snap.read_head_state()?.head_cursor;
    let (cur_seq, prev_hash) = match head_cursor {
        proto::TimelineCursor::At { server_seq, chain_hash, .. } => (server_seq.get(), chain_hash),
        proto::TimelineCursor::Genesis => (
            0u64,
            compute_genesis_chain_hash(
                resolve_persisted_server_id(config, cached_server_id, effective_now).await?,
                user_id,
            ),
        ),
    };

    // Phase 1 (Rule D-9(1)): Lock-free read-only adjudication BEFORE Step ① LSM commit.
    // Never opens ProjectionWriteDb or holds a SQLite IMMEDIATE lock across Step ① fsync.
    let mut acc = BatchAcc::new(cur_seq, prev_hash, effective_now);
    let acks = adjudicate_batch_read_only(
        &snap,
        head_cursor,
        proj_read,
        cas_registry,
        cfg,
        envelopes,
        &mut acc,
    )
    .await?;
    drop(snap);

    // Step ① (Rule D-9(1)): Authoritative Server LSM PersistMode::SyncAll batch commit FIRST.
    let appended = acc.commit_lsm(lsm)?;

    // Step ② (Rule D-9(1)): ProjectionWriteDb IMMEDIATE four-phase writeback AFTER Step ①.
    // ANY Step ② error immediately reverts actor lifecycle to Loading and halts online writes.
    if !appended.is_empty()
        && let Err(step2_err) = apply_step2_projection_writeback(
            proj_write,
            cas_registry,
            cfg,
            &appended,
            head_cursor,
        )
        .await
    {
        *lifecycle = ActorLifecycleState::Loading;
        return Err(step2_err);
    }

    // Live broadcast to peers without interleaving ahead of CaughtUp or silently dropping deltas.
    broadcast_deltas_to_peers(
        sessions,
        device_id,
        &appended,
        effective_now,
        config.actor_mailbox_capacity.get().max(64),
    );

    Ok(PushBatchOutcome::Acks(acks))
}

async fn adjudicate_batch_read_only(
    snap: &tel::ServerLsmSnapshot,
    head_cursor: proto::TimelineCursor,
    proj_read: &ProjectionReadPool,
    cas_registry: &CasRegistry,
    cfg: &proto::ValidatedRuntimeConfig,
    envelopes: Vec<proto::CommandEnvelope>,
    acc: &mut BatchAcc,
) -> Result<Vec<proto::PushCommandAck>, ServerError> {
    let mut novel_ids = HashSet::new();
    for env in &envelopes {
        if snap.get_applied_command(env.command_id)?.is_none() {
            novel_ids.insert(env.command_id);
        }
    }

    let mut rh = proj_read.checkout();
    let pin_res = match rh.begin_read_tx().await {
        Ok(rtx) => rtx.pin_watermark_first().await,
        Err(err) => Err(err),
    };

    if novel_ids.len() == 1
        && let Ok((anchor, mut ptx)) = pin_res
    {
        if watermark_matches_head(anchor.watermark, head_cursor) {
            let res = adjudicate_single_novel_with_pinned_slice(
                snap,
                &mut ptx,
                cas_registry,
                cfg,
                envelopes,
                acc,
            )
            .await;
            let finish_res = ptx.finish().await;
            let acks = res?;
            finish_res?;
            return Ok(acks);
        }
        let mut full =
            load_full_state_for_head(snap, anchor.watermark, Some(ptx), cas_registry, cfg).await?;
        return adjudicate_against_full_state(snap, &mut full, cas_registry, cfg, envelopes, acc);
    }

    let mut full = match pin_res {
        Ok((anchor, ptx)) => {
            load_full_state_for_head(snap, anchor.watermark, Some(ptx), cas_registry, cfg).await?
        }
        Err(_) => {
            load_full_state_for_head(
                snap,
                tel::ProjectedWatermark::Genesis,
                None,
                cas_registry,
                cfg,
            )
            .await?
        }
    };
    adjudicate_against_full_state(snap, &mut full, cas_registry, cfg, envelopes, acc)
}

async fn adjudicate_single_novel_with_pinned_slice(
    snap: &tel::ServerLsmSnapshot,
    ptx: &mut PinnedProjectionTx<'_>,
    cas_registry: &CasRegistry,
    cfg: &proto::ValidatedRuntimeConfig,
    envelopes: Vec<proto::CommandEnvelope>,
    acc: &mut BatchAcc,
) -> Result<Vec<proto::PushCommandAck>, ServerError> {
    let mut acks = Vec::with_capacity(envelopes.len());
    let mut in_batch = HashMap::<CommandId, proto::PushCommandAck>::new();
    for env in envelopes {
        let cmd_id = env.command_id;
        if let Some(prev) = in_batch.get(&cmd_id) {
            acks.push(prev.clone());
            continue;
        }
        if let Some(ack) = resolve_idempotent_ack(snap, cmd_id)? {
            in_batch.insert(cmd_id, ack.clone());
            acks.push(ack);
            continue;
        }
        if let Some(code) = check_preconditions(snap, &in_batch, &env.precondition_cmd_ids)? {
            let ack = acc.reject(cmd_id, code);
            in_batch.insert(cmd_id, ack.clone());
            acks.push(ack);
            continue;
        }
        let topo = ptx.load_projection_topology().await?;
        let footprint = sk::compute_footprint(&env.command, &topo);
        let (mut before, hlcs, tombs) = ptx.load_adjudication_slice(&footprint, cfg).await?;
        let ack = match split_outcome(sk::apply_command(&before, &hlcs, &tombs, cas_registry, &env))
        {
            Err(code) => acc.reject(cmd_id, code),
            Ok(eff_opt) => {
                let (_seq, _chain_hash, ack) = acc.accept(env)?;
                if let Some(eff) = eff_opt
                    && let Some(m) = &eff.slice_delta
                {
                    let plan = ServerFourPhasePlan::plan(&before, m, cfg);
                    before.apply_mutation(m);
                    record_catalogs_from_slice_and_ptx(
                        &before,
                        ptx,
                        cfg,
                        &plan.affected_live_catalog_book_ids,
                        &mut acc.catalogs,
                    )
                    .await?;
                }
                ack
            }
        };
        in_batch.insert(cmd_id, ack.clone());
        acks.push(ack);
    }
    Ok(acks)
}

async fn record_catalogs_from_slice_and_ptx(
    after: &sk::DomainSliceSnapshot,
    ptx: &mut PinnedProjectionTx<'_>,
    cfg: &proto::ValidatedRuntimeConfig,
    affected_book_ids: &[BookId],
    catalogs: &mut BTreeMap<BookId, tel::BookCatalogSnapshotRecord>,
) -> Result<(), ServerError> {
    let mut missing_bystanders = Vec::new();
    for &bid in affected_book_ids {
        if let Some(b) = after.books.get(&bid) {
            let (authors_snapshot, language) = match after.book_metadata.get(&bid) {
                Some(md) => (md.authors.clone(), md.language.clone()),
                None => (Vec::new(), None),
            };
            catalogs.insert(
                bid,
                tel::BookCatalogSnapshotRecord {
                    book_id: bid,
                    file_hash: b.file_hash,
                    title_snapshot: b.title.clone(),
                    authors_snapshot,
                    book_type: b.book_type,
                    language,
                },
            );
        } else {
            missing_bystanders.push(bid);
        }
    }
    if !missing_bystanders.is_empty() {
        for mut rec in ptx.extract_live_catalog_snapshots(&missing_bystanders, cfg).await? {
            if let Some((_, updated_title)) = after.book_directory.get(&rec.book_id) {
                rec.title_snapshot = updated_title.clone();
            }
            catalogs.insert(rec.book_id, rec);
        }
    }
    Ok(())
}

async fn load_full_state_for_head(
    snap: &tel::ServerLsmSnapshot,
    watermark: tel::ProjectedWatermark,
    ptx_opt: Option<PinnedProjectionTx<'_>>,
    cas_registry: &CasRegistry,
    cfg: &proto::ValidatedRuntimeConfig,
) -> Result<FullAdjudicationState, ServerError> {
    let plan = snap.plan_projection_wake_reconcile(watermark)?;
    match (plan, ptx_opt) {
        (tel::ProjectionWakeReconcilePlan::UpToDate { .. }, Some(mut ptx)) => {
            let chunks = ptx.export_snapshot_chunks(cfg).await?;
            ptx.finish().await?;
            Ok(materialize_chunks(chunks))
        }
        (
            tel::ProjectionWakeReconcilePlan::CatchUpReplay { from_after_seq, target_head_seq },
            Some(mut ptx),
        ) => {
            let chunks = ptx.export_snapshot_chunks(cfg).await?;
            ptx.finish().await?;
            let mut full = materialize_chunks(chunks);
            replay_events_in_memory(
                snap,
                cas_registry,
                cfg,
                &mut full,
                from_after_seq,
                proto::ServerSeq::new(target_head_seq.get()),
            )?;
            Ok(full)
        }
        (tel::ProjectionWakeReconcilePlan::FullRebuildRequired { target_head_seq }, ptx_opt) => {
            if let Some(ptx) = ptx_opt {
                ptx.finish().await?;
            }
            let mut full = FullAdjudicationState {
                state: sk::DomainSliceSnapshot::default(),
                hlcs: sk::AttrHlcMap::default(),
                tombs: sk::TombstoneSet::default(),
            };
            if target_head_seq > proto::ServerSeq::ZERO {
                replay_events_in_memory(
                    snap,
                    cas_registry,
                    cfg,
                    &mut full,
                    proto::ServerSeq::ZERO,
                    target_head_seq,
                )?;
            }
            Ok(full)
        }
        (_, None) => {
            let target_head_seq = snap.read_head_state()?.head_cursor.server_seq();
            let mut full = FullAdjudicationState {
                state: sk::DomainSliceSnapshot::default(),
                hlcs: sk::AttrHlcMap::default(),
                tombs: sk::TombstoneSet::default(),
            };
            if target_head_seq > proto::ServerSeq::ZERO {
                replay_events_in_memory(
                    snap,
                    cas_registry,
                    cfg,
                    &mut full,
                    proto::ServerSeq::ZERO,
                    target_head_seq,
                )?;
            }
            Ok(full)
        }
    }
}

struct FullAdjudicationState {
    state: sk::DomainSliceSnapshot,
    hlcs: sk::AttrHlcMap,
    tombs: sk::TombstoneSet,
}

fn materialize_chunks(chunks: Vec<proto::SnapshotChunkPayload>) -> FullAdjudicationState {
    let (mut s, mut h, mut t, mut mi) = (
        sk::DomainSliceSnapshot::default(),
        sk::AttrHlcMap::default(),
        sk::TombstoneSet::default(),
        sk::SliceMutation::default(),
    );
    for ch in chunks {
        match ch {
            proto::SnapshotChunkPayload::Groups(xs) => mi.upsert_groups.extend(xs),
            proto::SnapshotChunkPayload::Tags(xs) => mi.upsert_tags.extend(xs),
            proto::SnapshotChunkPayload::Books(xs) => mi.upsert_books.extend(xs),
            proto::SnapshotChunkPayload::BookMetadata(xs) => mi.upsert_book_metadata.extend(xs),
            proto::SnapshotChunkPayload::BookTags(xs) => mi.upsert_book_tags.extend(xs),
            proto::SnapshotChunkPayload::Bookmarks(xs) => mi.upsert_bookmarks.extend(xs),
            proto::SnapshotChunkPayload::BookSpans(xs) => mi.upsert_spans.extend(xs),
            proto::SnapshotChunkPayload::AttrHlcs(upserted) => {
                h.apply_delta(&sk::HlcDelta { upserted, cleared_scopes: Vec::new() });
            }
            proto::SnapshotChunkPayload::Tombstones(upserted) => {
                t.apply_delta(&sk::TombstoneDelta { upserted, removed_rich_groups: Vec::new() });
            }
        }
    }
    s.apply_mutation(&mi);
    FullAdjudicationState { state: s, hlcs: h, tombs: t }
}

fn replay_events_in_memory(
    snap: &tel::ServerLsmSnapshot,
    cas_registry: &CasRegistry,
    cfg: &proto::ValidatedRuntimeConfig,
    full: &mut FullAdjudicationState,
    from_after_seq: proto::ServerSeq,
    target_head_seq: proto::ServerSeq,
) -> Result<(), ServerError> {
    let page_size = cfg.relational_batch_chunk_size();
    let mut cursor = from_after_seq;
    while cursor < target_head_seq {
        let page = snap.scan_events_range(cursor, target_head_seq, page_size)?;
        if page.is_empty() {
            return Err(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted });
        }
        for ev in &page {
            let ev_seq = proto::ServerSeq::new(ev.server_seq.get());
            if ev_seq <= cursor {
                return Err(ServerError::ProtocolRejection {
                    code: ErrorCode::PersistedDataCorrupted,
                });
            }
            match split_outcome(sk::apply_command(
                &full.state,
                &full.hlcs,
                &full.tombs,
                cas_registry,
                &ev.envelope,
            )) {
                Ok(Some(eff)) => {
                    if let Some(m) = &eff.slice_delta {
                        full.state.apply_mutation(m);
                    }
                    full.hlcs.apply_delta(&eff.hlc_delta);
                    full.tombs.apply_delta(&eff.tombstone_delta);
                }
                Ok(None) => {}
                Err(_) => {
                    return Err(ServerError::ProtocolRejection {
                        code: ErrorCode::PersistedDataCorrupted,
                    });
                }
            }
            cursor = ev_seq;
        }
    }
    Ok(())
}

fn adjudicate_against_full_state(
    snap: &tel::ServerLsmSnapshot,
    full: &mut FullAdjudicationState,
    cas_registry: &CasRegistry,
    cfg: &proto::ValidatedRuntimeConfig,
    envelopes: Vec<proto::CommandEnvelope>,
    acc: &mut BatchAcc,
) -> Result<Vec<proto::PushCommandAck>, ServerError> {
    let mut acks = Vec::with_capacity(envelopes.len());
    let mut in_batch = HashMap::<CommandId, proto::PushCommandAck>::new();
    for env in envelopes {
        let cmd_id = env.command_id;
        if let Some(prev) = in_batch.get(&cmd_id) {
            acks.push(prev.clone());
            continue;
        }
        if let Some(ack) = resolve_idempotent_ack(snap, cmd_id)? {
            in_batch.insert(cmd_id, ack.clone());
            acks.push(ack);
            continue;
        }
        if let Some(code) = check_preconditions(snap, &in_batch, &env.precondition_cmd_ids)? {
            let ack = acc.reject(cmd_id, code);
            in_batch.insert(cmd_id, ack.clone());
            acks.push(ack);
            continue;
        }
        let ack = match split_outcome(sk::apply_command(
            &full.state,
            &full.hlcs,
            &full.tombs,
            cas_registry,
            &env,
        )) {
            Err(code) => acc.reject(cmd_id, code),
            Ok(eff_opt) => {
                let (_seq, _chain_hash, ack) = acc.accept(env)?;
                if let Some(eff) = eff_opt {
                    if let Some(m) = &eff.slice_delta {
                        let plan = ServerFourPhasePlan::plan(&full.state, m, cfg);
                        full.state.apply_mutation(m);
                        for bid in plan.affected_live_catalog_book_ids {
                            if let Some(b) = full.state.books.get(&bid) {
                                let (authors_snapshot, language) =
                                    match full.state.book_metadata.get(&bid) {
                                        Some(md) => (md.authors.clone(), md.language.clone()),
                                        None => (Vec::new(), None),
                                    };
                                acc.catalogs.insert(
                                    bid,
                                    tel::BookCatalogSnapshotRecord {
                                        book_id: bid,
                                        file_hash: b.file_hash,
                                        title_snapshot: b.title.clone(),
                                        authors_snapshot,
                                        book_type: b.book_type,
                                        language,
                                    },
                                );
                            }
                        }
                    }
                    full.hlcs.apply_delta(&eff.hlc_delta);
                    full.tombs.apply_delta(&eff.tombstone_delta);
                }
                ack
            }
        };
        in_batch.insert(cmd_id, ack.clone());
        acks.push(ack);
    }
    Ok(acks)
}

async fn apply_step2_projection_writeback(
    proj_write: &mut ProjectionWriteDb,
    cas_registry: &CasRegistry,
    cfg: &proto::ValidatedRuntimeConfig,
    appended: &[tel::ServerEventRecord],
    expected_prev_head: proto::TimelineCursor,
) -> Result<(), ServerError> {
    let mut tx = proj_write.begin_projection_tx().await?;
    let meta = tx.load_projection_meta().await?;
    if !watermark_matches_head(meta.watermark, expected_prev_head) {
        return Err(ServerError::ProtocolRejection { code: ErrorCode::PersistedDataCorrupted });
    }
    let mut max_hlc = meta.max_hlc;
    for ev in appended {
        let topo = tx.load_projection_topology().await?;
        let footprint = sk::compute_footprint(&ev.envelope.command, &topo);
        let (before, hlcs, tombs) = tx.load_adjudication_slice(&footprint, cfg).await?;
        match split_outcome(sk::apply_command(&before, &hlcs, &tombs, cas_registry, &ev.envelope)) {
            Ok(Some(eff)) => tx.apply_transition_four_phase(&before, &eff, cfg).await?,
            Ok(None) => {}
            Err(_) => {
                return Err(ServerError::ProtocolRejection {
                    code: ErrorCode::PersistedDataCorrupted,
                });
            }
        }
        max_hlc = max_hlc.max(ev.envelope.hlc);
        tx.update_projection_meta(ev.server_seq, ev.chain_hash, max_hlc).await?;
    }
    tx.commit().await?;
    Ok(())
}

fn broadcast_deltas_to_peers(
    sessions: &mut HashMap<DeviceId, ManagedSession>,
    sender_device_id: DeviceId,
    appended: &[tel::ServerEventRecord],
    effective_now: Timestamp,
    max_buffered: usize,
) {
    if appended.is_empty() {
        return;
    }
    let mut evicted_peers = Vec::new();
    for ev in appended {
        let ev_seq = ev.server_seq.as_server_seq();
        for (&peer_id, sess) in sessions.iter_mut() {
            if peer_id == sender_device_id || evicted_peers.contains(&peer_id) {
                continue;
            }
            let frame = proto::ServerWsFrame::ServerDelta {
                server_seq: ev.server_seq,
                event_id: ev.event_id,
                chain_hash: ev.chain_hash,
                envelope: ev.envelope.clone(),
                server_now_ms: effective_now,
            };
            match &mut sess.delivery {
                SessionDeliveryState::CatchingUp { head_seq, buffered_live } => {
                    if ev_seq > *head_seq {
                        if buffered_live.len() >= max_buffered {
                            evicted_peers.push(peer_id);
                        } else {
                            buffered_live.push_back(frame);
                        }
                    }
                }
                SessionDeliveryState::Live => {
                    if sess.info.outbound_tx.try_send(frame).is_err() {
                        evicted_peers.push(peer_id);
                    }
                }
            }
        }
    }
    for peer_id in evicted_peers {
        sessions.remove(&peer_id);
    }
}

fn check_preconditions(
    snap: &tel::ServerLsmSnapshot,
    in_batch: &HashMap<CommandId, proto::PushCommandAck>,
    precondition_cmd_ids: &[CommandId],
) -> Result<Option<ErrorCode>, ServerError> {
    for &parent_id in precondition_cmd_ids {
        if let Some(prev) = in_batch.get(&parent_id) {
            match prev {
                proto::PushCommandAck::Accepted { .. } => {}
                proto::PushCommandAck::Rejected { code, .. } => return Ok(Some(*code)),
            }
        } else {
            match snap.get_applied_command(parent_id)? {
                Some(proto::AppliedCommandReceipt::Accepted { .. }) => {}
                Some(proto::AppliedCommandReceipt::Rejected { code, .. }) => return Ok(Some(code)),
                None => return Ok(Some(ErrorCode::EntityNotFound)),
            }
        }
    }
    Ok(None)
}

fn watermark_matches_head(
    watermark: tel::ProjectedWatermark,
    head_cursor: proto::TimelineCursor,
) -> bool {
    match (watermark, head_cursor) {
        (tel::ProjectedWatermark::Genesis, proto::TimelineCursor::Genesis) => true,
        (
            tel::ProjectedWatermark::At { projected_seq, projected_chain_hash },
            proto::TimelineCursor::At { server_seq, chain_hash, .. },
        ) => projected_seq == server_seq && projected_chain_hash == chain_hash,
        _ => false,
    }
}

fn split_outcome(
    o: sk::AdjudicationOutcome,
) -> Result<Option<sk::StateTransitionEffect>, ErrorCode> {
    match o {
        sk::AdjudicationOutcome::OrthogonalMerge(e) => Ok(Some(e)),
        sk::AdjudicationOutcome::SemanticReconciliation { effect, .. } => Ok(effect),
        sk::AdjudicationOutcome::HardRejection(r) => Err(r.catalog_code()),
    }
}

struct BatchAcc {
    cur_seq: u64,
    prev_hash: ChainHash,
    effective_now: Timestamp,
    events: Vec<tel::ServerEventRecord>,
    receipts: Vec<proto::AppliedCommandReceipt>,
    catalogs: BTreeMap<BookId, tel::BookCatalogSnapshotRecord>,
}

impl BatchAcc {
    fn new(cur_seq: u64, prev_hash: ChainHash, effective_now: Timestamp) -> Self {
        Self {
            cur_seq,
            prev_hash,
            effective_now,
            events: Vec::new(),
            receipts: Vec::new(),
            catalogs: BTreeMap::new(),
        }
    }

    fn accept(
        &mut self,
        env: proto::CommandEnvelope,
    ) -> Result<(proto::NonZeroServerSeq, ChainHash, proto::PushCommandAck), ServerError> {
        let next = self.cur_seq.checked_add(1).ok_or(ServerError::ProtocolRejection {
            code: ErrorCode::CommonInternalServerError,
        })?;
        let seq = proto::NonZeroServerSeq::try_new(next).ok_or(ServerError::ProtocolRejection {
            code: ErrorCode::CommonInternalServerError,
        })?;
        let hash = compute_chain_step_bytes(
            self.prev_hash,
            seq.to_be_bytes(),
            env.command_id,
            &env.canonical_bytes()?,
        );
        self.cur_seq = seq.get();
        self.prev_hash = hash;
        let command_id = env.command_id;
        self.events.push(tel::ServerEventRecord {
            server_seq: seq,
            event_id: command_id,
            chain_hash: hash,
            envelope: env.clone(),
        });
        self.receipts.push(proto::AppliedCommandReceipt::Accepted { command_id, server_seq: seq });
        Ok((
            seq,
            hash,
            proto::PushCommandAck::Accepted {
                command_id,
                server_seq: seq,
                chain_hash: hash,
                envelope: env,
            },
        ))
    }

    fn reject(&mut self, command_id: CommandId, code: ErrorCode) -> proto::PushCommandAck {
        self.receipts.push(proto::AppliedCommandReceipt::Rejected { command_id, code });
        proto::PushCommandAck::Rejected { command_id, code }
    }

    fn commit_lsm(
        self,
        lsm: &mut tel::ServerLsmStore,
    ) -> Result<Vec<tel::ServerEventRecord>, ServerError> {
        let batch = tel::AuthoritativeEventBatch {
            appended_events: self.events,
            applied_receipts: self.receipts,
            catalog_snapshot_upserts: self.catalogs.into_values().collect(),
            server_clock_floor_ms: self.effective_now,
        };
        if !batch.appended_events.is_empty() || !batch.applied_receipts.is_empty() {
            lsm.commit_authoritative_batch(&batch)?;
        }
        Ok(batch.appended_events)
    }
}

async fn resolve_persisted_server_id(
    config: &ServerRuntimeConfig,
    cached_server_id: &mut Option<ServerId>,
    now: Timestamp,
) -> Result<ServerId, ServerError> {
    if let Some(sid) = *cached_server_id {
        return Ok(sid);
    }
    let id_path = config.identity_db_path();
    if id_path.exists() {
        let drain = ConnectionDrainBarrier::new();
        let pool = IdentityReadPool::open(&id_path, &config.sqlite_driver, drain.clone()).await?;
        let found = {
            let mut rh = pool.checkout();
            let mut tx = rh.begin_read_tx().await?;
            let view = tx.find_system_identity().await?;
            tx.finish().await?;
            view
        };
        drop(pool);
        drain.wait_zero().await;
        if let Some(view) = found {
            *cached_server_id = Some(view.server_id);
            return Ok(view.server_id);
        }
    }

    // Standalone unit-test fallback ONLY when identity.db has not been initialized by
    // IdentityAuthActor yet.
    if let Some(p) = id_path.parent() {
        std::fs::create_dir_all(p)
            .map_err(|source| ServerError::Io { stage: "create_identity_db_dir", source })?;
    }
    let mut id_db = IdentityWriteDb::open(&id_path, &config.sqlite_driver).await?;
    let sid = {
        let mut tx = id_db.begin_identity_tx().await?;
        let v = tx.ensure_server_id(ServerId::from_uuid(Uuid::now_v7()), now).await?;
        tx.commit().await?;
        v.server_id
    };
    let (_p, barrier) = id_db.into_drain_barrier();
    barrier.wait_zero().await;
    *cached_server_id = Some(sid);
    Ok(sid)
}

fn resolve_idempotent_ack(
    snap: &tel::ServerLsmSnapshot,
    cmd_id: CommandId,
) -> Result<Option<proto::PushCommandAck>, ServerError> {
    match snap.get_applied_command(cmd_id)? {
        None => Ok(None),
        Some(proto::AppliedCommandReceipt::Accepted { command_id, server_seq }) => {
            let ev = snap.get_event(server_seq)?.ok_or(ServerError::ProtocolRejection {
                code: ErrorCode::PersistedDataCorrupted,
            })?;
            Ok(Some(proto::PushCommandAck::Accepted {
                command_id,
                server_seq,
                chain_hash: ev.chain_hash,
                envelope: ev.envelope,
            }))
        }
        Some(proto::AppliedCommandReceipt::Rejected { command_id, code }) => {
            Ok(Some(proto::PushCommandAck::Rejected { command_id, code }))
        }
    }
}
