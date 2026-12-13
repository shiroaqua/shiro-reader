//! Single-owner per-user library write & projection coordinator actor (`§1.5.2`, `Rule D-7(3)`,
//! `Rule D-9(1)-(4)`, `VETO-2.1`, `VETO-2.5`, `VETO-2.6`, `VETO-4.5`).

use std::{collections::HashMap, sync::Arc};

use shiro_domain::{BookId, DeviceId, DeviceModel, SessionId, Timestamp, UserId};
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, CommandEnvelope, DeviceBookProgressDto, PauseEpoch,
    PushBatchId, PushCommandAck, QueryId, ServerWsFrame, TelemetryRecord,
};
use shiro_sqlite_models::{DrainedSqlitePath, WalCheckpointReport, run_wal_checkpoint};
use shiro_sync_kernel::CasLookup;
use shiro_telemetry::{ServerLsmSnapshot, ServerLsmStore};
use tokio::sync::{mpsc, oneshot};

use crate::{
    ServerError, ServerRuntimeConfig,
    actor::types::{
        ActiveDeviceSession, ActorLifecycleState, SessionDriftLatch, SubscribeSessionInput,
        UserLibraryMsg,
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
    lsm: ServerLsmStore,
    proj_write: ProjectionWriteDb,
    proj_read: ProjectionReadPool,
    cas_registry: Arc<CasRegistry>,
    config: Arc<ServerRuntimeConfig>,
    lifecycle: ActorLifecycleState,
    server_clock_floor_ms: Timestamp,
    sessions: HashMap<DeviceId, ActiveDeviceSession>,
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
        let (_tx, _rx) = mpsc::channel::<UserLibraryMsg>(config.actor_mailbox_capacity.get());
        let _ = (
            user_id, config, cas_registry,
            ServerLsmStore::open, ProjectionWriteDb::open, ProjectionReadPool::open,
            SessionDriftLatch::initial,
        );
        todo!()
    }

    /// Reconciles `Server Projection DB` watermark skew against the authoritative LSM event log
    /// (`Rule D-9(2)`) before transitioning to [`ActorLifecycleState::Active`].
    pub async fn wake_and_reconcile(&mut self) -> Result<(), ServerError> {
        let _ = (
            self.user_id, &mut self.lsm, &mut self.proj_write, &self.config,
            &mut self.lifecycle, &mut self.server_clock_floor_ms,
            ActorLifecycleState::Loading, ActorLifecycleState::Active,
            ServerLsmStore::snapshot, ServerLsmSnapshot::plan_projection_wake_reconcile,
            ProjectionWriteDb::begin_projection_tx,
        );
        todo!()
    }

    /// Runs the serial mailbox loop until hibernation or channel closure drains the actor.
    pub async fn run(mut self) -> Result<WalCheckpointReport, ServerError> {
        let _ = (
            self.user_id, &mut self.lsm, &mut self.proj_write, &self.proj_read,
            &self.cas_registry, &self.config, &mut self.lifecycle,
            &mut self.server_clock_floor_ms, &mut self.sessions,
        );
        if let Some(msg) = self.rx.recv().await {
            match msg {
                UserLibraryMsg::RegisterDevice {
                    device_id, device_model, platform, active_at, reply,
                } => {
                    let _ = (device_id, device_model, platform, active_at, reply, ServerLsmStore::upsert_device_profile);
                    todo!()
                }
                UserLibraryMsg::SubscribeCatchUp { input, reply } => {
                    let SubscribeSessionInput {
                        session_id, device_id, after_seq, after_event_id,
                        after_chain_hash, ever_sent_cmd_ids, outbound_tx,
                    } = input;
                    let _ = (session_id, device_id, after_seq, after_event_id, after_chain_hash, ever_sent_cmd_ids, outbound_tx, reply);
                    todo!()
                }
                UserLibraryMsg::PushBatch { session_id, device_id, batch_id, envelopes, reply } => {
                    assert_static_cas_lookup(&*self.cas_registry);
                    let _ = (
                        session_id, device_id, batch_id, envelopes, reply,
                        ServerLsmStore::commit_authoritative_batch, ProjectionWriteDb::begin_projection_tx,
                    );
                    todo!()
                }
                UserLibraryMsg::ResumePush { session_id, device_id, pause_epoch, reply } => {
                    let _ = (session_id, device_id, pause_epoch, reply);
                    todo!()
                }
                UserLibraryMsg::IngestTelemetry { device_id, received_at, latest_positions, records, reply } => {
                    let _ = (device_id, received_at, latest_positions, records, reply, ServerLsmStore::ingest_telemetry_batch);
                    todo!()
                }
                UserLibraryMsg::QueryBookProgress { query_id, book_id, reply } => {
                    let _ = (query_id, book_id, reply, ServerLsmStore::query_book_device_progress);
                    todo!()
                }
                UserLibraryMsg::DisconnectSession { device_id, session_id } => {
                    let _ = (device_id, session_id);
                    todo!()
                }
                UserLibraryMsg::HibernateAndDrain { reply } => {
                    let _ = reply;
                    return self.hibernate_and_drain().await;
                }
            }
        }
        self.hibernate_and_drain().await
    }

    /// Consumes the actor to drain pending messages, close LSM/SQLite handles, await
    /// [`DrainedSqlitePath::wait_drained`], and run [`run_wal_checkpoint`] (`§1.5.2`, `VETO-2.6`).
    pub async fn hibernate_and_drain(self) -> Result<WalCheckpointReport, ServerError> {
        let Self {
            user_id, rx, lsm, proj_write, proj_read, cas_registry,
            config, lifecycle, server_clock_floor_ms, sessions,
        } = self;
        let _ = (
            user_id, rx, lsm, proj_write, proj_read, cas_registry,
            config, lifecycle, server_clock_floor_ms, sessions,
            ActorLifecycleState::Hibernating,
            ServerLsmStore::close_and_drain,
            ProjectionWriteDb::into_drain_barrier,
            DrainedSqlitePath::wait_drained,
            run_wal_checkpoint,
        );
        todo!()
    }
}

impl UserLibraryHandle {
    #[must_use]
    pub const fn user_id(&self) -> UserId { self.user_id }

    pub async fn register_device(
        &self, device_id: DeviceId, device_model: DeviceModel,
        platform: ClientPlatform, active_at: Timestamp,
    ) -> Result<(), ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, UserLibraryMsg::RegisterDevice { device_id, device_model, platform, active_at, reply });
        todo!()
    }

    pub async fn subscribe_catch_up(&self, input: SubscribeSessionInput) -> Result<(), ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, UserLibraryMsg::SubscribeCatchUp { input, reply });
        todo!()
    }

    pub async fn push_batch(
        &self, session_id: SessionId, device_id: DeviceId,
        batch_id: PushBatchId, envelopes: Vec<CommandEnvelope>,
    ) -> Result<Vec<PushCommandAck>, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, UserLibraryMsg::PushBatch { session_id, device_id, batch_id, envelopes, reply });
        todo!()
    }

    pub async fn resume_push(
        &self, session_id: SessionId, device_id: DeviceId, pause_epoch: PauseEpoch,
    ) -> Result<bool, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, UserLibraryMsg::ResumePush { session_id, device_id, pause_epoch, reply });
        todo!()
    }

    pub async fn ingest_telemetry(
        &self, device_id: DeviceId, received_at: Timestamp,
        latest_positions: Vec<BookLatestPosition>, records: Vec<TelemetryRecord>,
    ) -> Result<ServerWsFrame, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, UserLibraryMsg::IngestTelemetry { device_id, received_at, latest_positions, records, reply });
        todo!()
    }

    pub async fn query_book_progress(
        &self, query_id: QueryId, book_id: BookId,
    ) -> Result<Vec<DeviceBookProgressDto>, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, UserLibraryMsg::QueryBookProgress { query_id, book_id, reply });
        todo!()
    }

    pub async fn disconnect_session(&self, device_id: DeviceId, session_id: SessionId) -> Result<(), ServerError> {
        let _ = (&self.tx, UserLibraryMsg::DisconnectSession { device_id, session_id });
        todo!()
    }

    pub async fn hibernate_and_drain(&self) -> Result<WalCheckpointReport, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, UserLibraryMsg::HibernateAndDrain { reply });
        todo!()
    }
}

#[inline]
fn assert_static_cas_lookup(cas: &impl CasLookup) {
    let _ = cas;
}
