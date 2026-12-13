//! Single-owner client `SyncEngineActor`, bounded `SyncEngineHandle`, and `Tier P-1` config validators (`§1.2.2`, `§1.2.4`, `Rule D-7`, `Rule D-9`).

use std::{num::NonZeroUsize, sync::Arc};

use shiro_domain::{BookId, CommandId, DeviceId, DeviceModel};
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, LibraryCommand, LocalTelemetryHeader, RawRuntimeConfig,
    TelemetryPayload, ValidatedRuntimeConfig,
};
use shiro_sqlite_models::MAX_COLS_PER_MODEL;
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    ClientEngineError,
    cas::LocalCasStore,
    dag::LocalWriteOutcome,
    rebase::MonotonicServerClockAnchor,
    scheduler::{CrossDeviceProgressPrompt, LibrarySchedulerHandle},
    sync::{ContentPlaneClient, SyncConnectionSnapshot, WsSyncPhase},
    workspace::WorkspaceHandle,
};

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
            rx, status_tx, workspace, cas_store, content_client, scheduler, bootstrap,
            phase: None, clock_anchor: None, access_token: None,
        };
        (actor, SyncEngineHandle { tx, status_rx })
    }

    pub async fn run(mut self) -> Result<(), ClientEngineError> {
        let _ = (
            &self.status_tx, &mut self.workspace, &self.cas_store,
            &self.content_client, &self.scheduler, &self.bootstrap,
            &mut self.phase, &mut self.clock_anchor, &mut self.access_token,
            std::marker::PhantomData::<tokio_tungstenite::tungstenite::Message>,
        );
        if let Some(msg) = self.rx.recv().await {
            match msg {
                SyncEngineMsg::SubmitLocalCommand { command_id, command, reply } => {
                    let _ = (command_id, command, reply);
                    todo!()
                }
                SyncEngineMsg::SubmitFanoutCommands { commands, reply } => {
                    let _ = (commands, reply);
                    todo!()
                }
                SyncEngineMsg::OnBookOpened { book_id, reply } => {
                    let _ = (book_id, reply);
                    todo!()
                }
                SyncEngineMsg::OnBookClosed { book_id, tail_progress, close_header, reply } => {
                    let _ = (book_id, tail_progress, close_header, reply);
                    todo!()
                }
                SyncEngineMsg::RecordTelemetry { header, payload, reply } => {
                    let _ = (header, payload, reply);
                    todo!()
                }
                SyncEngineMsg::QueryCrossDeviceProgress { book_id, reply } => {
                    let _ = (book_id, reply);
                    todo!()
                }
                SyncEngineMsg::UpdateBearerToken { access_token } => {
                    let _ = access_token;
                    todo!()
                }
                SyncEngineMsg::TriggerSyncCycle => todo!(),
                SyncEngineMsg::Shutdown { reply } => {
                    let _ = reply;
                    todo!()
                }
            }
        }
        todo!()
    }
}

impl SyncEngineHandle {
    pub fn status_receiver(&self) -> watch::Receiver<SyncConnectionSnapshot> {
        self.status_rx.clone()
    }

    pub async fn submit_local_command(
        &self,
        command_id: CommandId,
        command: LibraryCommand,
    ) -> Result<LocalWriteOutcome, ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SyncEngineMsg::SubmitLocalCommand { command_id, command, reply });
        todo!()
    }

    pub async fn submit_fanout_commands(
        &self,
        commands: Vec<(CommandId, LibraryCommand)>,
    ) -> Result<LocalWriteOutcome, ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SyncEngineMsg::SubmitFanoutCommands { commands, reply });
        todo!()
    }

    pub async fn on_book_opened(
        &self,
        book_id: BookId,
    ) -> Result<Option<BookLatestPosition>, ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SyncEngineMsg::OnBookOpened { book_id, reply });
        todo!()
    }

    pub async fn on_book_closed(
        &self,
        book_id: BookId,
        tail_progress: (LocalTelemetryHeader, TelemetryPayload),
        close_header: LocalTelemetryHeader,
    ) -> Result<(), ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SyncEngineMsg::OnBookClosed { book_id, tail_progress, close_header, reply });
        todo!()
    }

    pub async fn record_telemetry(
        &self,
        header: LocalTelemetryHeader,
        payload: TelemetryPayload,
    ) -> Result<(), ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SyncEngineMsg::RecordTelemetry { header, payload, reply });
        todo!()
    }

    /// Rule D-9(4): Async cross-device progress query bounded by `CROSS_DEVICE_PROGRESS_QUERY_TIMEOUT`; silent fallback on offline/timeout.
    pub async fn query_cross_device_progress(
        &self,
        book_id: BookId,
    ) -> Result<Option<CrossDeviceProgressPrompt>, ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SyncEngineMsg::QueryCrossDeviceProgress { book_id, reply });
        todo!()
    }

    pub async fn update_bearer_token(&self, access_token: String) -> Result<(), ClientEngineError> {
        let _ = (&self.tx, SyncEngineMsg::UpdateBearerToken { access_token });
        todo!()
    }

    pub async fn trigger_sync_cycle(&self) -> Result<(), ClientEngineError> {
        let _ = (&self.tx, SyncEngineMsg::TriggerSyncCycle);
        todo!()
    }

    pub async fn shutdown(&self) -> Result<(), ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SyncEngineMsg::Shutdown { reply });
        todo!()
    }
}
