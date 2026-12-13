//! Single-owner reactive `LibrarySchedulerActor` and bounded handle (`§1.4.4` / `Rule G-9(2)-(3)` / `附录 C.1`).

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
};

use shiro_protocol::ValidatedRuntimeConfig;
use shiro_sync_kernel::Footprint;
use tokio::sync::{mpsc, oneshot};

use crate::{
    ClientEngineError,
    db::ClientReadPool,
    eviction::{BookEvictionHandler, BookEvictionNotice},
    scheduler::regions::{ClientNotificationEvent, RegionFrame, RegionKind, RegionSubscriptionId},
};

#[derive(Debug)]
pub struct RegionSubscription {
    pub id: RegionSubscriptionId,
    pub region: RegionKind,
    pub initial_snapshot: RegionFrame,
    pub updates: mpsc::Receiver<RegionFrame>,
}

#[derive(Debug)]
enum SchedulerMsg {
    Subscribe {
        region: RegionKind,
        reply: oneshot::Sender<Result<RegionSubscription, ClientEngineError>>,
    },
    Unsubscribe { id: RegionSubscriptionId },
    InvalidateFootprint { footprint: Footprint },
    PublishNotification { event: ClientNotificationEvent },
    TriggerEviction { notice: BookEvictionNotice },
    Shutdown { reply: oneshot::Sender<()> },
}

#[derive(Debug, Clone)]
pub struct LibrarySchedulerHandle {
    tx: mpsc::Sender<SchedulerMsg>,
}

/// Single-owner reactive scheduler actor communicating strictly over bounded Tokio channels.
pub struct LibrarySchedulerActor {
    rx: mpsc::Receiver<SchedulerMsg>,
    read_pool: ClientReadPool,
    cfg: ValidatedRuntimeConfig,
    eviction: BookEvictionHandler,
    notifications_tx: mpsc::Sender<ClientNotificationEvent>,
    subscriptions: HashMap<RegionSubscriptionId, (RegionKind, mpsc::Sender<RegionFrame>)>,
    dirty_regions: HashSet<RegionKind>,
    next_sub_id: u64,
}

impl LibrarySchedulerActor {
    #[must_use]
    pub fn spawn_channel(
        read_pool: ClientReadPool,
        cfg: ValidatedRuntimeConfig,
        eviction: BookEvictionHandler,
        mailbox_capacity: NonZeroUsize,
        notification_capacity: NonZeroUsize,
    ) -> (Self, LibrarySchedulerHandle, mpsc::Receiver<ClientNotificationEvent>) {
        let (tx, rx) = mpsc::channel(mailbox_capacity.get());
        let (notifications_tx, notifications_rx) = mpsc::channel(notification_capacity.get());
        let actor = Self {
            rx,
            read_pool,
            cfg,
            eviction,
            notifications_tx,
            subscriptions: HashMap::new(),
            dirty_regions: HashSet::new(),
            next_sub_id: 1,
        };
        (actor, LibrarySchedulerHandle { tx }, notifications_rx)
    }

    pub async fn run(mut self) {
        let _ = (
            &self.read_pool,
            &self.cfg,
            &self.eviction,
            &self.notifications_tx,
            &mut self.subscriptions,
            &mut self.dirty_regions,
            &mut self.next_sub_id,
        );
        if let Some(msg) = self.rx.recv().await {
            match msg {
                SchedulerMsg::Subscribe { region, reply } => {
                    let _ = (region, reply);
                    todo!()
                }
                SchedulerMsg::Unsubscribe { id } => {
                    let _ = id;
                    todo!()
                }
                SchedulerMsg::InvalidateFootprint { footprint } => {
                    let _ = footprint;
                    todo!()
                }
                SchedulerMsg::PublishNotification { event } => {
                    let _ = event;
                    todo!()
                }
                SchedulerMsg::TriggerEviction { notice } => {
                    let _ = notice;
                    todo!()
                }
                SchedulerMsg::Shutdown { reply } => {
                    let _ = reply;
                    todo!()
                }
            }
        }
        todo!()
    }
}

impl LibrarySchedulerHandle {
    pub async fn subscribe(&self, region: RegionKind) -> Result<RegionSubscription, ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SchedulerMsg::Subscribe { region, reply });
        todo!()
    }

    pub async fn unsubscribe(&self, id: RegionSubscriptionId) -> Result<(), ClientEngineError> {
        let _ = (&self.tx, SchedulerMsg::Unsubscribe { id });
        todo!()
    }

    pub async fn invalidate_footprint(&self, footprint: Footprint) -> Result<(), ClientEngineError> {
        let _ = (&self.tx, SchedulerMsg::InvalidateFootprint { footprint });
        todo!()
    }

    pub async fn publish_notification(&self, event: ClientNotificationEvent) -> Result<(), ClientEngineError> {
        let _ = (&self.tx, SchedulerMsg::PublishNotification { event });
        todo!()
    }

    pub async fn trigger_eviction(&self, notice: BookEvictionNotice) -> Result<(), ClientEngineError> {
        let _ = (&self.tx, SchedulerMsg::TriggerEviction { notice });
        todo!()
    }

    pub async fn shutdown(&self) -> Result<(), ClientEngineError> {
        let (reply, _rx) = oneshot::channel();
        let _ = (&self.tx, SchedulerMsg::Shutdown { reply });
        todo!()
    }
}
