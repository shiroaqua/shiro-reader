//! Single-owner multi-tenant user actor supervisor (`§1.5.2`, `VETO-2.1`, `VETO-2.5`).
//!
//! [`ActorManagerActor`] exclusively owns the active `HashMap<UserId, ManagedUserEntry>` table,
//! lazily wakes per-user [`crate::actor::UserLibraryActor`] instances, enforces idle hibernation
//! against `ValidatedRuntimeConfig::actor_idle_hibernation_timeout()`
//! (`ACTOR_IDLE_HIBERNATION_TIMEOUT`), and drains all user actors on shutdown. External Axum
//! routes coordinate exclusively through the bounded [`ActorManagerHandle`] mailbox.

use std::{collections::HashMap, sync::Arc};

use shiro_domain::UserId;
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

use crate::{
    ServerError, ServerRuntimeConfig,
    actor::{
        UserLibraryHandle,
        catchup::{plan_catchup_after_gate2, stream_catchup_frames},
    },
    cas::CasRegistry,
};

#[derive(Debug)]
struct ManagedUserEntry {
    handle: UserLibraryHandle,
    active_connections: usize,
    last_activity: Instant,
}

#[derive(Debug)]
enum ActorManagerMsg {
    AcquireUserActor {
        user_id: UserId,
        reply: oneshot::Sender<Result<UserLibraryHandle, ServerError>>,
    },
    NotifyConnectionClosed {
        user_id: UserId,
    },
    SweepIdleHibernation,
    ShutdownAll {
        reply: oneshot::Sender<Result<(), ServerError>>,
    },
}

/// Single-owner multi-tenant actor supervisor (exclusively owns `active_users` without shared
/// mutable locks).
pub struct ActorManagerActor {
    rx: mpsc::Receiver<ActorManagerMsg>,
    config: Arc<ServerRuntimeConfig>,
    cas_registry: Arc<CasRegistry>,
    active_users: HashMap<UserId, ManagedUserEntry>,
}

/// Cloneable bounded mailbox handle to [`ActorManagerActor`].
#[derive(Debug, Clone)]
pub struct ActorManagerHandle {
    tx: mpsc::Sender<ActorManagerMsg>,
}

impl ActorManagerActor {
    /// Creates a new [`ActorManagerActor`] paired with a bounded [`ActorManagerHandle`].
    #[must_use]
    pub fn new(
        config: Arc<ServerRuntimeConfig>,
        cas_registry: Arc<CasRegistry>,
    ) -> (Self, ActorManagerHandle) {
        let cap = config.actor_mailbox_capacity.get();
        let (tx, rx) = mpsc::channel(cap);
        let actor = Self {
            rx,
            config,
            cas_registry,
            active_users: HashMap::new(),
        };
        (actor, ActorManagerHandle { tx })
    }

    /// Runs the serial multi-tenant supervision event loop, managing lazy wake,
    /// `ACTOR_IDLE_HIBERNATION_TIMEOUT` hibernation sweeps, and graceful shutdown draining.
    pub async fn run(mut self) {
        let _ = (
            &self.config,
            &self.cas_registry,
            plan_catchup_after_gate2,
            stream_catchup_frames,
        );
        for entry in self.active_users.values() {
            let _ = (&entry.handle, entry.active_connections, entry.last_activity);
        }
        if let Some(msg) = self.rx.recv().await {
            match msg {
                ActorManagerMsg::AcquireUserActor { user_id, reply } => {
                    let _ = (user_id, reply);
                    todo!()
                }
                ActorManagerMsg::NotifyConnectionClosed { user_id } => {
                    let _ = user_id;
                    todo!()
                }
                ActorManagerMsg::SweepIdleHibernation => todo!(),
                ActorManagerMsg::ShutdownAll { reply } => {
                    let _ = reply;
                    todo!()
                }
            }
        }
        todo!()
    }
}

impl ActorManagerHandle {
    /// Lazily wakes or returns the active [`UserLibraryHandle`] for `user_id`.
    pub async fn acquire_user_actor(
        &self,
        user_id: UserId,
    ) -> Result<UserLibraryHandle, ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, ActorManagerMsg::AcquireUserActor { user_id, reply });
        todo!()
    }

    /// Records a WebSocket disconnect for `user_id` to track idle hibernation eligibility.
    pub async fn notify_connection_closed(&self, user_id: UserId) -> Result<(), ServerError> {
        let _ = (&self.tx, ActorManagerMsg::NotifyConnectionClosed { user_id });
        todo!()
    }

    /// Triggers an idle-hibernation sweep for user actors exceeding
    /// `ACTOR_IDLE_HIBERNATION_TIMEOUT`.
    pub async fn sweep_idle_hibernation(&self) -> Result<(), ServerError> {
        let _ = (&self.tx, ActorManagerMsg::SweepIdleHibernation);
        todo!()
    }

    /// Drains and hibernates all active user actors during server shutdown.
    pub async fn shutdown_all(&self) -> Result<(), ServerError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, ActorManagerMsg::ShutdownAll { reply });
        todo!()
    }
}
