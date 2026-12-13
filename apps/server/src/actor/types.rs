//! Lifecycle states, drift latch, active sessions, and internal mailbox messages for
//! [`crate::actor::UserLibraryActor`] (`§1.5.2`, `Rule D-7(3)`, `Rule D-9(1)-(4)`).

use shiro_domain::{BookId, ChainHash, CommandId, DeviceId, DeviceModel, SessionId, Timestamp};
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, CommandEnvelope, DeviceBookProgressDto, PauseEpoch,
    PushBatchId, PushCommandAck, QueryId, ServerSeq, ServerWsFrame, TelemetryRecord,
};
use shiro_sqlite_models::WalCheckpointReport;
use tokio::sync::{mpsc, oneshot};

use crate::ServerError;

/// Explicit lifecycle state of a per-user [`crate::actor::UserLibraryActor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorLifecycleState {
    Loading,
    Active,
    Hibernating,
}

/// Per-session forward clock-drift pause latch (`Rule D-7(3)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionDriftLatch {
    pub drift_paused: bool,
    pub pause_epoch: PauseEpoch,
}

impl SessionDriftLatch {
    #[must_use]
    pub const fn initial() -> Self {
        Self { drift_paused: false, pause_epoch: PauseEpoch::ZERO }
    }
}

/// Active WebSocket device session tracked by [`crate::actor::UserLibraryActor`].
#[derive(Debug)]
pub struct ActiveDeviceSession {
    pub session_id: SessionId,
    pub device_id: DeviceId,
    pub outbound_tx: mpsc::Sender<ServerWsFrame>,
    pub drift_latch: SessionDriftLatch,
}

/// Input payload for subscribing a device session and launching three-gate catch-up (`Rule D-8`).
#[derive(Debug)]
pub struct SubscribeSessionInput {
    pub session_id: SessionId,
    pub device_id: DeviceId,
    pub after_seq: ServerSeq,
    pub after_event_id: Option<CommandId>,
    pub after_chain_hash: Option<ChainHash>,
    pub ever_sent_cmd_ids: Vec<CommandId>,
    pub outbound_tx: mpsc::Sender<ServerWsFrame>,
}

/// Crate-private bounded mailbox commands handled serially by [`crate::actor::UserLibraryActor`].
#[derive(Debug)]
pub(crate) enum UserLibraryMsg {
    RegisterDevice {
        device_id: DeviceId,
        device_model: DeviceModel,
        platform: ClientPlatform,
        active_at: Timestamp,
        reply: oneshot::Sender<Result<(), ServerError>>,
    },
    SubscribeCatchUp {
        input: SubscribeSessionInput,
        reply: oneshot::Sender<Result<(), ServerError>>,
    },
    PushBatch {
        session_id: SessionId,
        device_id: DeviceId,
        batch_id: PushBatchId,
        envelopes: Vec<CommandEnvelope>,
        reply: oneshot::Sender<Result<Vec<PushCommandAck>, ServerError>>,
    },
    ResumePush {
        session_id: SessionId,
        device_id: DeviceId,
        pause_epoch: PauseEpoch,
        reply: oneshot::Sender<Result<bool, ServerError>>,
    },
    IngestTelemetry {
        device_id: DeviceId,
        received_at: Timestamp,
        latest_positions: Vec<BookLatestPosition>,
        records: Vec<TelemetryRecord>,
        reply: oneshot::Sender<Result<ServerWsFrame, ServerError>>,
    },
    QueryBookProgress {
        query_id: QueryId,
        book_id: BookId,
        reply: oneshot::Sender<Result<Vec<DeviceBookProgressDto>, ServerError>>,
    },
    DisconnectSession {
        device_id: DeviceId,
        session_id: SessionId,
    },
    HibernateAndDrain {
        reply: oneshot::Sender<Result<WalCheckpointReport, ServerError>>,
    },
}
