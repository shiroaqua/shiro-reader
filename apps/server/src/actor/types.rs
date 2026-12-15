//! Lifecycle states, drift latch, active sessions, and internal mailbox messages for
//! [`crate::actor::UserLibraryActor`] (`§1.5.2`, `Rule D-7(3)`, `Rule D-9(1)-(4)`).

use std::collections::VecDeque;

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

/// Crate-private catch-up vs. live broadcast sequencing state for a subscribed device session.
#[derive(Debug)]
pub(crate) enum SessionDeliveryState {
    /// Catch-up frames up to `head_seq` plus `CaughtUp` are still streaming asynchronously;
    /// live `ServerDelta`s with `seq > head_seq` are queued here until `CaughtUp` is enqueued.
    CatchingUp {
        head_seq: ServerSeq,
        buffered_live: VecDeque<ServerWsFrame>,
    },
    /// Catch-up finished and all buffered live deltas have been handed off; live broadcasts
    /// deliver directly to `outbound_tx`.
    Live,
}

/// Crate-private tracked session wrapper keeping the frozen `ActiveDeviceSession` layout intact.
#[derive(Debug)]
pub(crate) struct ManagedSession {
    pub(crate) info: ActiveDeviceSession,
    pub(crate) delivery: SessionDeliveryState,
}

/// Crate-private push outcome allowing `/sync/ws` to emit `ClockDriftPaused` synchronously on
/// the socket without risking `outbound_tx` full-channel drops or write deadlocks.
#[derive(Debug)]
pub(crate) enum PushBatchOutcome {
    Acks(Vec<PushCommandAck>),
    DriftPaused {
        pause_epoch: PauseEpoch,
        server_now_ms: Timestamp,
    },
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
    DrainCatchUpBuffer {
        device_id: DeviceId,
        session_id: SessionId,
        reply: oneshot::Sender<Option<VecDeque<ServerWsFrame>>>,
    },
    AbortCatchUp {
        device_id: DeviceId,
        session_id: SessionId,
    },
    PushBatch {
        session_id: SessionId,
        device_id: DeviceId,
        batch_id: PushBatchId,
        envelopes: Vec<CommandEnvelope>,
        reply: oneshot::Sender<Result<Vec<PushCommandAck>, ServerError>>,
    },
    PushBatchWs {
        session_id: SessionId,
        device_id: DeviceId,
        batch_id: PushBatchId,
        envelopes: Vec<CommandEnvelope>,
        reply: oneshot::Sender<Result<PushBatchOutcome, ServerError>>,
    },
    ResumePush {
        session_id: SessionId,
        device_id: DeviceId,
        pause_epoch: PauseEpoch,
        reply: oneshot::Sender<Result<bool, ServerError>>,
    },
    IngestTelemetry {
        session_check: Option<(SessionId, DeviceId)>,
        device_id: DeviceId,
        received_at: Timestamp,
        latest_positions: Vec<BookLatestPosition>,
        records: Vec<TelemetryRecord>,
        reply: oneshot::Sender<Result<ServerWsFrame, ServerError>>,
    },
    QueryBookProgress {
        session_check: Option<(SessionId, DeviceId)>,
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
