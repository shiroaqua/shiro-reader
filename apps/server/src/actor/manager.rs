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
    actor::{UserLibraryActor, UserLibraryHandle},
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
        while let Some(msg) = self.rx.recv().await {
            match msg {
                ActorManagerMsg::AcquireUserActor { user_id, reply } => {
                    let res = self.acquire_user_actor(user_id).await;
                    send_reply(reply, res);
                }
                ActorManagerMsg::NotifyConnectionClosed { user_id } => {
                    if let Some(entry) = self.active_users.get_mut(&user_id) {
                        entry.active_connections = entry.active_connections.saturating_sub(1);
                        entry.last_activity = Instant::now();
                    }
                }
                ActorManagerMsg::SweepIdleHibernation => {
                    self.sweep_idle_users().await;
                }
                ActorManagerMsg::ShutdownAll { reply } => {
                    let res = self.drain_all_users().await;
                    send_reply(reply, res);
                    return;
                }
            }
        }
        if let Err(err) = self.drain_all_users().await {
            tracing::warn!(%err, "failed to drain active user actors on manager shutdown");
        }
    }

    async fn acquire_user_actor(&mut self, user_id: UserId) -> Result<UserLibraryHandle, ServerError> {
        if let Some(entry) = self.active_users.get_mut(&user_id) {
            if !entry.handle.is_closed() {
                entry.active_connections = entry.active_connections.saturating_add(1);
                entry.last_activity = Instant::now();
                return Ok(entry.handle.clone());
            }
            self.active_users.remove(&user_id);
        }
        let (actor, handle) = UserLibraryActor::open_and_wake(
            user_id,
            Arc::clone(&self.config),
            Arc::clone(&self.cas_registry),
        )
        .await?;
        tokio::spawn(async move {
            if let Err(err) = actor.run().await {
                tracing::warn!(
                    user_id = %user_id.as_uuid(),
                    %err,
                    "user library actor terminated with error"
                );
            }
        });
        self.active_users.insert(
            user_id,
            ManagedUserEntry {
                handle: handle.clone(),
                active_connections: 1,
                last_activity: Instant::now(),
            },
        );
        Ok(handle)
    }

    async fn sweep_idle_users(&mut self) {
        let now = Instant::now();
        let timeout = self.config.runtime.actor_idle_hibernation_timeout().get();
        let idle_ids: Vec<UserId> = self
            .active_users
            .iter()
            .filter_map(|(&user_id, entry)| {
                if entry.handle.is_closed()
                    || (entry.active_connections == 0
                        && now.saturating_duration_since(entry.last_activity) >= timeout)
                {
                    Some(user_id)
                } else {
                    None
                }
            })
            .collect();
        for user_id in idle_ids {
            if let Some(entry) = self.active_users.remove(&user_id) {
                if entry.handle.is_closed() {
                    continue;
                }
                match entry.handle.hibernate_and_drain().await {
                    Ok(report) if report.busy > 0 => {
                        tracing::warn!(
                            user_id = %user_id.as_uuid(),
                            busy = report.busy,
                            "idle hibernation WAL checkpoint reported busy frames"
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(
                            user_id = %user_id.as_uuid(),
                            %err,
                            "idle hibernation drain failed for user actor"
                        );
                    }
                }
            }
        }
    }

    async fn drain_all_users(&mut self) -> Result<(), ServerError> {
        let entries: Vec<(UserId, ManagedUserEntry)> = self.active_users.drain().collect();
        let mut first_err: Option<ServerError> = None;
        for (user_id, entry) in entries {
            if entry.handle.is_closed() {
                continue;
            }
            if let Err(err) = entry.handle.hibernate_and_drain().await {
                tracing::warn!(
                    user_id = %user_id.as_uuid(),
                    %err,
                    "shutdown drain failed for user actor"
                );
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

impl ActorManagerHandle {
    /// Lazily wakes or returns the active [`UserLibraryHandle`] for `user_id`.
    pub async fn acquire_user_actor(
        &self,
        user_id: UserId,
    ) -> Result<UserLibraryHandle, ServerError> {
        call_manager(&self.tx, |reply| ActorManagerMsg::AcquireUserActor { user_id, reply }).await
    }

    /// Records a WebSocket disconnect for `user_id` to track idle hibernation eligibility.
    pub async fn notify_connection_closed(&self, user_id: UserId) -> Result<(), ServerError> {
        self.tx
            .send(ActorManagerMsg::NotifyConnectionClosed { user_id })
            .await
            .map_err(|_| ServerError::ActorChannelClosed { actor: "actor_manager_actor" })
    }

    /// Triggers an idle-hibernation sweep for user actors exceeding
    /// `ACTOR_IDLE_HIBERNATION_TIMEOUT`.
    pub async fn sweep_idle_hibernation(&self) -> Result<(), ServerError> {
        self.tx
            .send(ActorManagerMsg::SweepIdleHibernation)
            .await
            .map_err(|_| ServerError::ActorChannelClosed { actor: "actor_manager_actor" })
    }

    /// Drains and hibernates all active user actors during server shutdown.
    pub async fn shutdown_all(&self) -> Result<(), ServerError> {
        call_manager(&self.tx, |reply| ActorManagerMsg::ShutdownAll { reply }).await
    }
}

async fn call_manager<T>(
    tx: &mpsc::Sender<ActorManagerMsg>,
    build: impl FnOnce(oneshot::Sender<Result<T, ServerError>>) -> ActorManagerMsg,
) -> Result<T, ServerError> {
    let (reply, rx) = oneshot::channel();
    tx.send(build(reply))
        .await
        .map_err(|_| ServerError::ActorChannelClosed { actor: "actor_manager_actor" })?;
    rx.await
        .map_err(|_| ServerError::ActorChannelClosed { actor: "actor_manager_actor" })?
}

fn send_reply<T>(reply: oneshot::Sender<T>, value: T) {
    if reply.send(value).is_err() {}
}
