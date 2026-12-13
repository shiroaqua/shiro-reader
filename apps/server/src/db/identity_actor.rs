//! Single-owner `identity.db` authentication actor and bounded channel handle.

use std::sync::Arc;

use shiro_domain::{ServerId, UserId};
use shiro_protocol::{
    AuthTokenPairDto, LoginRequestDto, LogoutRequestDto, RefreshTokenRequestDto,
};
use shiro_sqlite_models::{DrainedSqlitePath, WalCheckpointReport, run_wal_checkpoint};
use tokio::sync::{mpsc, oneshot};

use crate::{
    ServerError, ServerRuntimeConfig,
    db::identity_db::{
        IdentityReadHandle, IdentityReadPool, IdentityReadTx, IdentityWriteDb, IdentityWriteTx,
    },
};

#[derive(Debug)]
enum IdentityAuthMsg {
    EnsureServerId { reply: oneshot::Sender<Result<ServerId, ServerError>> },
    Login { req: LoginRequestDto, reply: oneshot::Sender<Result<AuthTokenPairDto, ServerError>> },
    Refresh { req: RefreshTokenRequestDto, reply: oneshot::Sender<Result<AuthTokenPairDto, ServerError>> },
    Logout { user_id: UserId, req: LogoutRequestDto, reply: oneshot::Sender<Result<(), ServerError>> },
    Shutdown { reply: oneshot::Sender<Result<WalCheckpointReport, ServerError>> },
}

/// Single-owner `identity.db` authentication actor (non-clonable; message-passing only).
pub struct IdentityAuthActor {
    rx: mpsc::Receiver<IdentityAuthMsg>,
    write_db: IdentityWriteDb,
    read_pool: IdentityReadPool,
    config: Arc<ServerRuntimeConfig>,
}

/// Cheaply clonable bounded-channel handle for dispatching requests to [`IdentityAuthActor`].
#[derive(Debug, Clone)]
pub struct IdentityAuthHandle {
    tx: mpsc::Sender<IdentityAuthMsg>,
}

impl IdentityAuthActor {
    /// Opens `identity.db` handles and constructs the actor paired with its bounded handle.
    pub async fn open_and_channel(
        config: Arc<ServerRuntimeConfig>,
    ) -> Result<(Self, IdentityAuthHandle), ServerError> {
        let (_tx, _rx) = mpsc::channel::<IdentityAuthMsg>(config.actor_mailbox_capacity.get());
        let _ = (
            config,
            IdentityWriteDb::open,
            IdentityWriteDb::begin_identity_tx,
            IdentityWriteDb::into_drain_barrier,
            IdentityWriteTx::<'static>::ensure_server_id,
            IdentityWriteTx::<'static>::insert_user,
            IdentityWriteTx::<'static>::create_session,
            IdentityWriteTx::<'static>::rotate_session_refresh,
            IdentityWriteTx::<'static>::revoke_session,
            IdentityWriteTx::<'static>::commit,
            IdentityWriteTx::<'static>::rollback,
            IdentityReadPool::open,
            IdentityReadPool::checkout,
            IdentityReadHandle::begin_read_tx,
            IdentityReadTx::<'static>::find_system_identity,
            IdentityReadTx::<'static>::find_user_by_username,
            IdentityReadTx::<'static>::find_session_by_refresh_hash,
            IdentityReadTx::<'static>::finish,
            DrainedSqlitePath::wait_drained,
            run_wal_checkpoint,
        );
        todo!()
    }

    /// Runs the single-owner event loop until shutdown or channel closure.
    pub async fn run(mut self) -> Result<WalCheckpointReport, ServerError> {
        let _ = (&mut self.write_db, &self.read_pool, &self.config);
        if let Some(msg) = self.rx.recv().await {
            match msg {
                IdentityAuthMsg::EnsureServerId { reply } => { let _ = reply; todo!() }
                IdentityAuthMsg::Login { req, reply } => { let _ = (req, reply); todo!() }
                IdentityAuthMsg::Refresh { req, reply } => { let _ = (req, reply); todo!() }
                IdentityAuthMsg::Logout { user_id, req, reply } => { let _ = (user_id, req, reply); todo!() }
                IdentityAuthMsg::Shutdown { reply } => { let _ = reply; todo!() }
            }
        }
        todo!()
    }
}

impl IdentityAuthHandle {
    pub async fn ensure_server_id(&self) -> Result<ServerId, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, IdentityAuthMsg::EnsureServerId { reply });
        todo!()
    }

    pub async fn login(&self, req: LoginRequestDto) -> Result<AuthTokenPairDto, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, IdentityAuthMsg::Login { req, reply });
        todo!()
    }

    pub async fn refresh(&self, req: RefreshTokenRequestDto) -> Result<AuthTokenPairDto, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, IdentityAuthMsg::Refresh { req, reply });
        todo!()
    }

    pub async fn logout(&self, user_id: UserId, req: LogoutRequestDto) -> Result<(), ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, IdentityAuthMsg::Logout { user_id, req, reply });
        todo!()
    }

    pub async fn shutdown(&self) -> Result<WalCheckpointReport, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, IdentityAuthMsg::Shutdown { reply });
        todo!()
    }
}
