//! Single-owner per-user library write & projection coordinator actor (`§1.5.2`, `Rule D-7(3)`,
//! `Rule D-9(1)-(4)`).

use std::{collections::HashMap, sync::Arc};

use shiro_domain::{BookId, DeviceId, DeviceModel, ServerId, SessionId, Timestamp, UserId};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, CommandEnvelope, DeviceBookProgressDto, PauseEpoch,
    PushBatchId, PushCommandAck, QueryId, ServerWsFrame, TelemetryRecord,
};
use shiro_sqlite_models::WalCheckpointReport;
use shiro_telemetry::ServerLsmStore;
use tokio::sync::{mpsc, oneshot};

use crate::{
    ServerError, ServerRuntimeConfig,
    actor::{
        types::{
            ActorLifecycleState, ManagedSession, PushBatchOutcome, SessionDeliveryState,
            SubscribeSessionInput, UserLibraryMsg,
        },
        user_actor_push_ops, user_actor_wake_ops,
    },
    cas::CasRegistry,
    db::projection_db::{ProjectionReadPool, ProjectionWriteDb},
};

/// Single-owner per-user write and projection coordinator actor.
///
/// Intentionally omits any duplication trait and owns the exclusive LSM store and projection write
/// handle directly without shared locks; callers interact solely via [`UserLibraryHandle`].
pub struct UserLibraryActor {
    user_id: UserId,
    rx: mpsc::Receiver<UserLibraryMsg>,
    self_tx: mpsc::WeakSender<UserLibraryMsg>,
    lsm: ServerLsmStore,
    proj_write: ProjectionWriteDb,
    proj_read: ProjectionReadPool,
    cas_registry: Arc<CasRegistry>,
    config: Arc<ServerRuntimeConfig>,
    lifecycle: ActorLifecycleState,
    server_clock_floor_ms: Timestamp,
    cached_server_id: Option<ServerId>,
    sessions: HashMap<DeviceId, ManagedSession>,
}

/// Cloneable bounded-channel handle to a running [`UserLibraryActor`].
#[derive(Debug, Clone)]
pub struct UserLibraryHandle {
    user_id: UserId,
    tx: mpsc::Sender<UserLibraryMsg>,
}

impl UserLibraryActor {
    /// Opens the per-user LSM store, exclusive projection write handle, and read pool, then wakes
    /// and reconciles projection skew before returning `(actor, handle)`.
    pub async fn open_and_wake(
        user_id: UserId,
        config: Arc<ServerRuntimeConfig>,
        cas_registry: Arc<CasRegistry>,
    ) -> Result<(Self, UserLibraryHandle), ServerError> {
        let lsm_dir = config.user_lsm_dir(user_id);
        let proj_path = config.user_projection_db_path(user_id);
        if let Some(parent) = proj_path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ServerError::Io {
                stage: "create_user_projection_dir",
                source,
            })?;
        }
        let lsm = ServerLsmStore::open(&lsm_dir, user_id)?;
        let proj_write = ProjectionWriteDb::open(&proj_path, &config.sqlite_driver).await?;
        let proj_read = ProjectionReadPool::open(
            &proj_path, &config.sqlite_driver, proj_write.drain_barrier(),
        )
        .await?;
        let (tx, rx) = mpsc::channel::<UserLibraryMsg>(config.actor_mailbox_capacity.get());
        let self_tx = tx.downgrade();
        let mut actor = Self {
            user_id, rx, self_tx, lsm, proj_write, proj_read, cas_registry, config,
            lifecycle: ActorLifecycleState::Loading,
            server_clock_floor_ms: Timestamp::from_millis(0),
            cached_server_id: None,
            sessions: HashMap::new(),
        };
        actor.wake_and_reconcile().await?;
        Ok((actor, UserLibraryHandle { user_id, tx }))
    }

    /// Reconciles `Server Projection DB` watermark skew against the authoritative LSM event log
    /// (`Rule D-9(2)`) before transitioning to [`ActorLifecycleState::Active`].
    pub async fn wake_and_reconcile(&mut self) -> Result<(), ServerError> {
        match self.lifecycle {
            ActorLifecycleState::Active => Ok(()),
            ActorLifecycleState::Hibernating => {
                Err(ServerError::ActorChannelClosed { actor: "user_library_actor" })
            }
            ActorLifecycleState::Loading => {
                let floor = user_actor_wake_ops::run_wake_reconcile_impl(
                    &self.lsm, &mut self.proj_write, &self.cas_registry, &self.config.runtime,
                )
                .await?;
                if floor.as_millis() > self.server_clock_floor_ms.as_millis() {
                    self.server_clock_floor_ms = floor;
                }
                self.lifecycle = ActorLifecycleState::Active;
                Ok(())
            }
        }
    }

    /// Runs the serial mailbox loop until hibernation or channel closure drains the actor.
    pub async fn run(mut self) -> Result<WalCheckpointReport, ServerError> {
        if self.lifecycle == ActorLifecycleState::Loading {
            self.wake_and_reconcile().await?;
        }
        while let Some(msg) = self.rx.recv().await {
            match msg {
                UserLibraryMsg::RegisterDevice {
                    device_id, device_model, platform, active_at, reply,
                } => {
                    let res = user_actor_wake_ops::handle_register_device_impl(
                        &mut self.lsm, device_id, device_model, platform, active_at,
                    );
                    send_reply(reply, res);
                }
                UserLibraryMsg::SubscribeCatchUp { input, reply } => {
                    let res = user_actor_push_ops::handle_subscribe_catchup_impl(
                        user_actor_push_ops::SubscribeCtx {
                            lsm: &self.lsm, proj_read: &self.proj_read,
                            cas_registry: &self.cas_registry, config: &self.config,
                            lifecycle: self.lifecycle,
                            server_clock_floor_ms: &mut self.server_clock_floor_ms,
                            sessions: &mut self.sessions,
                            actor_tx: self.self_tx.clone(),
                        },
                        input,
                    )
                    .await;
                    send_reply(reply, res);
                }
                UserLibraryMsg::DrainCatchUpBuffer { device_id, session_id, reply } => {
                    let next_batch = self
                        .sessions
                        .get_mut(&device_id)
                        .filter(|s| s.info.session_id == session_id)
                        .and_then(|sess| match &mut sess.delivery {
                            SessionDeliveryState::CatchingUp { buffered_live, .. } => {
                                if buffered_live.is_empty() {
                                    sess.delivery = SessionDeliveryState::Live;
                                    None
                                } else {
                                    Some(std::mem::take(buffered_live))
                                }
                            }
                            SessionDeliveryState::Live => None,
                        });
                    send_reply(reply, next_batch);
                }
                UserLibraryMsg::AbortCatchUp { device_id, session_id } => {
                    if self.sessions.get(&device_id).is_some_and(|s| s.info.session_id == session_id) {
                        self.sessions.remove(&device_id);
                    }
                }
                UserLibraryMsg::PushBatch { session_id, device_id, batch_id, envelopes, reply } => {
                    let _batch_id = batch_id;
                    let res = user_actor_push_ops::handle_push_batch_impl(
                        user_actor_push_ops::PushCtx {
                            user_id: self.user_id, lsm: &mut self.lsm,
                            proj_write: &mut self.proj_write, proj_read: &self.proj_read,
                            cas_registry: &self.cas_registry, config: &self.config,
                            lifecycle: &mut self.lifecycle,
                            server_clock_floor_ms: &mut self.server_clock_floor_ms,
                            cached_server_id: &mut self.cached_server_id,
                            sessions: &mut self.sessions,
                        },
                        session_id, device_id, envelopes,
                    )
                    .await;
                    let mapped = match res {
                        Ok(PushBatchOutcome::Acks(acks)) => Ok(acks),
                        Ok(PushBatchOutcome::DriftPaused { pause_epoch, server_now_ms }) => {
                            let frame = ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms };
                            let delivered = self
                                .sessions
                                .get(&device_id)
                                .filter(|s| s.info.session_id == session_id)
                                .is_some_and(|s| s.info.outbound_tx.try_send(frame).is_ok());
                            if delivered {
                                Ok(Vec::new())
                            } else {
                                if self.sessions.get(&device_id).is_some_and(|s| s.info.session_id == session_id) {
                                    self.sessions.remove(&device_id);
                                }
                                Err(ServerError::ActorChannelClosed { actor: "ws_outbound" })
                            }
                        }
                        Err(err) => Err(err),
                    };
                    send_reply(reply, mapped);
                }
                UserLibraryMsg::PushBatchWs { session_id, device_id, batch_id, envelopes, reply } => {
                    let _batch_id = batch_id;
                    let res = user_actor_push_ops::handle_push_batch_impl(
                        user_actor_push_ops::PushCtx {
                            user_id: self.user_id, lsm: &mut self.lsm,
                            proj_write: &mut self.proj_write, proj_read: &self.proj_read,
                            cas_registry: &self.cas_registry, config: &self.config,
                            lifecycle: &mut self.lifecycle,
                            server_clock_floor_ms: &mut self.server_clock_floor_ms,
                            cached_server_id: &mut self.cached_server_id,
                            sessions: &mut self.sessions,
                        },
                        session_id, device_id, envelopes,
                    )
                    .await;
                    send_reply(reply, res);
                }
                UserLibraryMsg::ResumePush { session_id, device_id, pause_epoch, reply } => {
                    let res = user_actor_push_ops::handle_resume_push_impl(
                        &mut self.sessions, session_id, device_id, pause_epoch,
                    );
                    send_reply(reply, res);
                }
                UserLibraryMsg::IngestTelemetry {
                    session_check, device_id, received_at, latest_positions, records, reply,
                } => {
                    let res = if let Some((sid, did)) = session_check
                        && !self.sessions.get(&did).is_some_and(|s| s.info.session_id == sid)
                    {
                        Err(ServerError::ProtocolRejection { code: ErrorCode::DeviceFenced })
                    } else {
                        let server_now_ms = user_actor_wake_ops::advance_effective_server_now(
                            &mut self.server_clock_floor_ms,
                        );
                        user_actor_wake_ops::handle_ingest_telemetry_impl(
                            &mut self.lsm, device_id, received_at, latest_positions, records,
                            server_now_ms,
                        )
                    };
                    send_reply(reply, res);
                }
                UserLibraryMsg::QueryBookProgress { session_check, query_id, book_id, reply } => {
                    let _query_id = query_id;
                    let res = if let Some((sid, did)) = session_check
                        && !self.sessions.get(&did).is_some_and(|s| s.info.session_id == sid)
                    {
                        Err(ServerError::ProtocolRejection { code: ErrorCode::DeviceFenced })
                    } else {
                        user_actor_wake_ops::handle_query_book_progress_impl(&self.lsm, book_id)
                    };
                    send_reply(reply, res);
                }
                UserLibraryMsg::DisconnectSession { device_id, session_id } => {
                    if self.sessions.get(&device_id).is_some_and(|s| s.info.session_id == session_id) {
                        self.sessions.remove(&device_id);
                    }
                }
                UserLibraryMsg::HibernateAndDrain { reply } => {
                    self.lifecycle = ActorLifecycleState::Hibernating;
                    self.sessions.clear();
                    match self.hibernate_and_drain().await {
                        Ok(report) => {
                            send_reply(reply, Ok(report));
                            return Ok(report);
                        }
                        Err(err) => {
                            let code = err.error_code();
                            send_reply(reply, Err(err));
                            return Err(ServerError::ProtocolRejection { code });
                        }
                    }
                }
            }
        }
        self.lifecycle = ActorLifecycleState::Hibernating;
        self.hibernate_and_drain().await
    }

    /// Consumes the actor to drain pending messages, close LSM/SQLite handles, await
    /// [`shiro_sqlite_models::DrainedSqlitePath::wait_drained`], and run
    /// [`shiro_sqlite_models::run_wal_checkpoint`] (`§1.5.2`).
    pub async fn hibernate_and_drain(self) -> Result<WalCheckpointReport, ServerError> {
        let Self { mut rx, lsm, proj_write, proj_read, mut sessions, .. } = self;
        rx.close();
        sessions.clear();
        drop(rx);
        user_actor_wake_ops::run_hibernate_and_drain_impl(lsm, proj_write, proj_read).await
    }
}

impl UserLibraryHandle {
    #[must_use]
    pub const fn user_id(&self) -> UserId { self.user_id }

    #[must_use]
    pub(crate) fn is_closed(&self) -> bool { self.tx.is_closed() }

    pub async fn register_device(
        &self, device_id: DeviceId, device_model: DeviceModel,
        platform: ClientPlatform, active_at: Timestamp,
    ) -> Result<(), ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::RegisterDevice {
            device_id, device_model, platform, active_at, reply,
        })
        .await
    }

    pub async fn subscribe_catch_up(&self, input: SubscribeSessionInput) -> Result<(), ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::SubscribeCatchUp { input, reply }).await
    }

    pub async fn push_batch(
        &self, session_id: SessionId, device_id: DeviceId,
        batch_id: PushBatchId, envelopes: Vec<CommandEnvelope>,
    ) -> Result<Vec<PushCommandAck>, ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::PushBatch {
            session_id, device_id, batch_id, envelopes, reply,
        })
        .await
    }

    pub(crate) async fn push_batch_ws(
        &self, session_id: SessionId, device_id: DeviceId,
        batch_id: PushBatchId, envelopes: Vec<CommandEnvelope>,
    ) -> Result<PushBatchOutcome, ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::PushBatchWs {
            session_id, device_id, batch_id, envelopes, reply,
        })
        .await
    }

    pub async fn resume_push(
        &self, session_id: SessionId, device_id: DeviceId, pause_epoch: PauseEpoch,
    ) -> Result<bool, ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::ResumePush {
            session_id, device_id, pause_epoch, reply,
        })
        .await
    }

    pub async fn ingest_telemetry(
        &self, device_id: DeviceId, received_at: Timestamp,
        latest_positions: Vec<BookLatestPosition>, records: Vec<TelemetryRecord>,
    ) -> Result<ServerWsFrame, ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::IngestTelemetry {
            session_check: None, device_id, received_at, latest_positions, records, reply,
        })
        .await
    }

    pub(crate) async fn ingest_telemetry_for_session(
        &self, session_id: SessionId, device_id: DeviceId, received_at: Timestamp,
        latest_positions: Vec<BookLatestPosition>, records: Vec<TelemetryRecord>,
    ) -> Result<ServerWsFrame, ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::IngestTelemetry {
            session_check: Some((session_id, device_id)),
            device_id, received_at, latest_positions, records, reply,
        })
        .await
    }

    pub async fn query_book_progress(
        &self, query_id: QueryId, book_id: BookId,
    ) -> Result<Vec<DeviceBookProgressDto>, ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::QueryBookProgress {
            session_check: None, query_id, book_id, reply,
        })
        .await
    }

    pub(crate) async fn query_book_progress_for_session(
        &self, session_id: SessionId, device_id: DeviceId, query_id: QueryId, book_id: BookId,
    ) -> Result<Vec<DeviceBookProgressDto>, ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::QueryBookProgress {
            session_check: Some((session_id, device_id)), query_id, book_id, reply,
        })
        .await
    }

    pub async fn disconnect_session(&self, device_id: DeviceId, session_id: SessionId) -> Result<(), ServerError> {
        self.tx
            .send(UserLibraryMsg::DisconnectSession { device_id, session_id })
            .await
            .map_err(|_| ServerError::ActorChannelClosed { actor: "user_library_actor" })
    }

    pub async fn hibernate_and_drain(&self) -> Result<WalCheckpointReport, ServerError> {
        call_actor(&self.tx, |reply| UserLibraryMsg::HibernateAndDrain { reply }).await
    }
}

async fn call_actor<T>(
    tx: &mpsc::Sender<UserLibraryMsg>,
    build: impl FnOnce(oneshot::Sender<Result<T, ServerError>>) -> UserLibraryMsg,
) -> Result<T, ServerError> {
    let (reply, rx) = oneshot::channel();
    tx.send(build(reply))
        .await
        .map_err(|_| ServerError::ActorChannelClosed { actor: "user_library_actor" })?;
    rx.await
        .map_err(|_| ServerError::ActorChannelClosed { actor: "user_library_actor" })?
}

fn send_reply<T>(reply: oneshot::Sender<T>, value: T) {
    if reply.send(value).is_err() {}
}

#[cfg(test)]
mod round1_actor_tests {
    use std::{
        net::{IpAddr, Ipv4Addr, SocketAddr},
        num::{NonZeroU32, NonZeroUsize},
        sync::Arc,
        time::Duration,
    };

    use shiro_crypto::{Argon2Params, JwtSigningKey, JwtVerifyingKey};
    use shiro_domain::{CommandId, DeviceId, GroupId, GroupName, SessionId, Timestamp, UserId};
    use shiro_error_catalog::ErrorCode;
    use shiro_protocol::{
        CommandEnvelope, Hlc, LibraryCommand, NonZeroDuration, PushBatchId, PushCommandAck,
        QueryId, RawRuntimeConfig, ServerSeq, ServerWsFrame,
    };
    use shiro_sqlite_models::SqliteDriverConfig;
    use tokio::sync::mpsc;
    use uuid::Uuid;

    use crate::{
        EpubIngestionLimits, PdfSandboxLimits, ServerError, ServerLoggingConfig, ServerRuntimeConfig,
        actor::{SubscribeSessionInput, UserLibraryActor},
        cas::CasRegistry,
    };

    fn test_config(root: &std::path::Path) -> Result<Arc<ServerRuntimeConfig>, Box<dyn std::error::Error>> {
        let key = [0x44u8; 32];
        let raw = RawRuntimeConfig {
            ui_diff_coalesce_window_ms: 80,
            idle_keepalive_min_ms: 25_000,
            idle_keepalive_max_ms: 30_000,
            active_reading_pulse_min_ms: 10_000,
            active_reading_pulse_max_ms: 15_000,
            ws_inbound_idle_timeout_ms: 60_000,
            cross_device_progress_query_timeout_ms: 1_500,
            progress_sample_debounce_min_ms: 1_500,
            progress_sample_debounce_max_ms: 2_000,
            sensor_aggregation_window_min_ms: 3_000,
            sensor_aggregation_window_max_ms: 5_000,
            relational_batch_chunk_size: 200,
            db_max_bind_params: 32_766,
            max_unacked_ever_sent: 500,
            checkpoint_lag_threshold: 1_000,
            max_clock_drift_ms: 60_000,
            actor_idle_hibernation_timeout_ms: 60_000,
            sandbox_task_timeout_ms: 10_000,
            sandbox_rotation_quota: 50,
        };
        let cfg = ServerRuntimeConfig {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            data_root: root.to_path_buf(),
            runtime: ServerRuntimeConfig::validate_runtime_raw(raw)?,
            sqlite_driver: SqliteDriverConfig {
                busy_timeout: NonZeroDuration::try_new(Duration::from_secs(2))?,
                read_pool_max_connections: NonZeroUsize::new(2).ok_or("nonzero")?,
            },
            argon2: Argon2Params {
                memory_kib: NonZeroU32::new(1024).ok_or("nonzero")?,
                iterations: NonZeroU32::new(1).ok_or("nonzero")?,
                parallelism: NonZeroU32::new(1).ok_or("nonzero")?,
            },
            jwt_signing_key: JwtSigningKey::try_from_bytes(&key)?,
            jwt_verifying_key: JwtVerifyingKey::try_from_bytes(&key)?,
            access_token_ttl: NonZeroDuration::try_new(Duration::from_secs(900))?,
            refresh_token_ttl: NonZeroDuration::try_new(Duration::from_secs(86_400))?,
            epub_limits: EpubIngestionLimits {
                max_entry_bytes: NonZeroUsize::new(64 * 1024).ok_or("nonzero")?,
                max_total_bytes: NonZeroUsize::new(128 * 1024).ok_or("nonzero")?,
                max_concurrent_parses: NonZeroUsize::new(2).ok_or("nonzero")?,
            },
            pdf_limits: PdfSandboxLimits {
                max_workers: NonZeroUsize::new(1).ok_or("nonzero")?,
                idle_scale_down: NonZeroDuration::try_new(Duration::from_secs(30))?,
            },
            actor_mailbox_capacity: NonZeroUsize::new(64).ok_or("nonzero")?,
            logging: ServerLoggingConfig::default(),
        };
        Ok(Arc::new(cfg))
    }

    #[tokio::test]
    async fn precondition_cmd_ids_cascade_reject_and_fenced_session_blocks_telemetry()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let cfg = test_config(tmp.path())?;
        let cas = Arc::new(CasRegistry::new());
        let uid = UserId::from_uuid(Uuid::now_v7());
        let did = DeviceId::from_uuid(Uuid::now_v7());
        let sid1 = SessionId::from_uuid(Uuid::now_v7());
        let sid2 = SessionId::from_uuid(Uuid::now_v7());

        let (actor, handle) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), cas).await?;
        let task = tokio::spawn(actor.run());

        // Pre-subscribe telemetry & progress query with session check must fail with DeviceFenced.
        let pre_err = handle
            .ingest_telemetry_for_session(sid1, did, Timestamp::from_millis(1_700_000_000_000), vec![], vec![])
            .await;
        assert!(matches!(
            pre_err,
            Err(ServerError::ProtocolRejection { code: ErrorCode::DeviceFenced })
        ));

        let (tx1, mut rx1) = mpsc::channel(32);
        handle
            .subscribe_catch_up(SubscribeSessionInput {
                session_id: sid1,
                device_id: did,
                after_seq: ServerSeq::ZERO,
                after_event_id: None,
                after_chain_hash: None,
                ever_sent_cmd_ids: vec![],
                outbound_tx: tx1,
            })
            .await?;
        assert!(matches!(rx1.recv().await, Some(ServerWsFrame::CaughtUp { .. })));

        // Active subscribed session succeeds on session-checked telemetry/query.
        let _ack = handle
            .ingest_telemetry_for_session(sid1, did, Timestamp::from_millis(1_700_000_000_000), vec![], vec![])
            .await?;
        let _prog = handle
            .query_book_progress_for_session(
                sid1,
                did,
                QueryId::from_uuid(Uuid::now_v7()),
                shiro_domain::BookId::from_uuid(Uuid::now_v7()),
            )
            .await?;

        // Push batch with:
        // 1) parent DeleteGroup on nonexistent group -> Rejected(EntityNotFound)
        // 2) child CreateGroup with precondition_cmd_ids = [parent] -> cascade Rejected(EntityNotFound)
        // 3) grandchild CreateGroup with precondition_cmd_ids = [child] -> cascade Rejected(EntityNotFound)
        // 4) orphan CreateGroup with unapplied precondition_cmd_ids -> Rejected(EntityNotFound)
        let parent_cmd = CommandId::from_uuid(Uuid::now_v7());
        let child_cmd = CommandId::from_uuid(Uuid::now_v7());
        let grand_cmd = CommandId::from_uuid(Uuid::now_v7());
        let orphan_cmd = CommandId::from_uuid(Uuid::now_v7());
        let unapplied_cmd = CommandId::from_uuid(Uuid::now_v7());
        let now_ms = 1_700_000_001_000u64;
        let mk = |cid: CommandId, preconds: Vec<CommandId>, l: u16, cmd: LibraryCommand| CommandEnvelope {
            command_id: cid,
            precondition_cmd_ids: preconds,
            occurred_at: Timestamp::from_millis(now_ms as i64),
            hlc: Hlc::new(now_ms, l, did),
            command: cmd,
        };
        let acks = handle
            .push_batch(
                sid1,
                did,
                PushBatchId::from_uuid(Uuid::now_v7()),
                vec![
                    mk(parent_cmd, vec![], 0, LibraryCommand::DeleteGroup { group_id: GroupId::from_uuid(Uuid::now_v7()) }),
                    mk(
                        child_cmd,
                        vec![parent_cmd],
                        1,
                        LibraryCommand::CreateGroup {
                            group_id: GroupId::from_uuid(Uuid::now_v7()),
                            name: GroupName::parse("MustCascadeRejectChild".to_owned())?,
                            parent_id: None,
                        },
                    ),
                    mk(
                        grand_cmd,
                        vec![child_cmd],
                        2,
                        LibraryCommand::CreateGroup {
                            group_id: GroupId::from_uuid(Uuid::now_v7()),
                            name: GroupName::parse("MustCascadeRejectGrand".to_owned())?,
                            parent_id: None,
                        },
                    ),
                    mk(
                        orphan_cmd,
                        vec![unapplied_cmd],
                        3,
                        LibraryCommand::CreateGroup {
                            group_id: GroupId::from_uuid(Uuid::now_v7()),
                            name: GroupName::parse("MustRejectUnappliedParent".to_owned())?,
                            parent_id: None,
                        },
                    ),
                ],
            )
            .await?;
        assert_eq!(acks.len(), 4);
        for (idx, ack) in acks.iter().enumerate() {
            assert!(
                matches!(ack, PushCommandAck::Rejected { code: ErrorCode::EntityNotFound, .. }),
                "command {idx} must cascade-reject with EntityNotFound, got {ack:?}"
            );
        }

        // Fencing sid1 with sid2 revokes sid1 telemetry/progress queries.
        let (tx2, mut rx2) = mpsc::channel(32);
        handle
            .subscribe_catch_up(SubscribeSessionInput {
                session_id: sid2,
                device_id: did,
                after_seq: ServerSeq::ZERO,
                after_event_id: None,
                after_chain_hash: None,
                ever_sent_cmd_ids: vec![],
                outbound_tx: tx2,
            })
            .await?;
        assert!(matches!(rx2.recv().await, Some(ServerWsFrame::CaughtUp { .. })));
        let fenced_tel = handle
            .ingest_telemetry_for_session(sid1, did, Timestamp::from_millis(1_700_000_002_000), vec![], vec![])
            .await;
        assert!(matches!(
            fenced_tel,
            Err(ServerError::ProtocolRejection { code: ErrorCode::DeviceFenced })
        ));

        let _report = handle.hibernate_and_drain().await?;
        let _task_res = task.await?;
        Ok(())
    }
}
