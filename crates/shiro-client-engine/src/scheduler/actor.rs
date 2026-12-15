//! Single-owner reactive `LibrarySchedulerActor` and bounded handle (`§1.4.4` / `Rule G-9(2)-(3)` / `附录 C.1`).

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
    time::Duration,
};

use shiro_protocol::ValidatedRuntimeConfig;
use shiro_sync_kernel::Footprint;
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

use crate::{
    ClientEngineError,
    db::ClientReadPool,
    eviction::{BookEvictionHandler, BookEvictionNotice},
    scheduler::{
        diff,
        regions::{
            ClientNotificationEvent, RegionBatchDiffPayload, RegionFrame, RegionKind,
            RegionSnapshotPayload, RegionSubscriptionId, map_footprint_to_regions,
        },
    },
};

const SCHEDULER_ACTOR_NAME: &str = "library_scheduler";
const SUBSCRIPTION_UPDATE_CAPACITY: usize = 32;

fn scheduler_channel_closed() -> ClientEngineError {
    ClientEngineError::ActorChannelClosed {
        actor: SCHEDULER_ACTOR_NAME,
    }
}

async fn sleep_until_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(target) => tokio::time::sleep_until(target).await,
        None => std::future::pending().await,
    }
}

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
        let mut last_snapshots: HashMap<RegionSubscriptionId, RegionSnapshotPayload> =
            HashMap::new();
        let mut coalesce_deadline: Option<Instant> = None;

        loop {
            tokio::select! {
                maybe_msg = self.rx.recv() => {
                    let Some(msg) = maybe_msg else {
                        break;
                    };
                    if self
                        .handle_msg(msg, &mut last_snapshots, &mut coalesce_deadline)
                        .await
                    {
                        break;
                    }
                }
                () = sleep_until_deadline(coalesce_deadline), if coalesce_deadline.is_some() => {
                    coalesce_deadline = None;
                    let dirty: Vec<RegionKind> = self.dirty_regions.drain().collect();
                    let deferred = self.flush_dirty_regions(dirty, &mut last_snapshots).await;
                    if !deferred.is_empty() {
                        self.dirty_regions.extend(deferred);
                        let retry_delay = self
                            .cfg
                            .ui_diff_coalesce_window()
                            .max(Duration::from_millis(15));
                        let now = Instant::now();
                        coalesce_deadline = Some(now.checked_add(retry_delay).unwrap_or(now));
                    }
                }
            }
        }
    }

    async fn handle_msg(
        &mut self,
        msg: SchedulerMsg,
        last_snapshots: &mut HashMap<RegionSubscriptionId, RegionSnapshotPayload>,
        coalesce_deadline: &mut Option<Instant>,
    ) -> bool {
        match msg {
            SchedulerMsg::Subscribe { region, reply } => {
                self.handle_subscribe(region, reply, last_snapshots).await;
            }
            SchedulerMsg::Unsubscribe { id } => {
                self.handle_unsubscribe(id, last_snapshots, coalesce_deadline);
            }
            SchedulerMsg::InvalidateFootprint { footprint } => {
                self.handle_invalidate(&footprint, last_snapshots, coalesce_deadline);
            }
            SchedulerMsg::PublishNotification { event } => {
                if let Err(err) = self.notifications_tx.try_send(event) {
                    tracing::warn!(error = %err, "dropping client notification: channel full or closed");
                }
            }
            SchedulerMsg::TriggerEviction { notice } => {
                if let Err(err) = self.eviction.notify(notice).await {
                    tracing::warn!(error = %err, "dropping book eviction notice: receiver closed");
                }
            }
            SchedulerMsg::Shutdown { reply } => {
                *coalesce_deadline = None;
                self.dirty_regions.clear();
                let _ = reply.send(());
                return true;
            }
        }
        false
    }

    async fn handle_subscribe(
        &mut self,
        region: RegionKind,
        reply: oneshot::Sender<Result<RegionSubscription, ClientEngineError>>,
        last_snapshots: &mut HashMap<RegionSubscriptionId, RegionSnapshotPayload>,
    ) {
        let result = diff::load_region_snapshot(&self.read_pool, region)
            .await
            .map(|snapshot| {
                let id = RegionSubscriptionId::new(self.next_sub_id);
                self.next_sub_id = self.next_sub_id.wrapping_add(1).max(1);
                let (tx, updates) = mpsc::channel(SUBSCRIPTION_UPDATE_CAPACITY);
                self.subscriptions.insert(id, (region, tx));
                last_snapshots.insert(id, snapshot.clone());
                RegionSubscription {
                    id,
                    region,
                    initial_snapshot: RegionFrame::InitialSnapshot(snapshot),
                    updates,
                }
            });
        if let Err(Ok(sub)) = reply.send(result) {
            self.subscriptions.remove(&sub.id);
            last_snapshots.remove(&sub.id);
        }
    }

    fn handle_unsubscribe(
        &mut self,
        id: RegionSubscriptionId,
        last_snapshots: &mut HashMap<RegionSubscriptionId, RegionSnapshotPayload>,
        coalesce_deadline: &mut Option<Instant>,
    ) {
        last_snapshots.remove(&id);
        if let Some((region, _tx)) = self.subscriptions.remove(&id)
            && !self.subscriptions.values().any(|(r, _)| *r == region)
        {
            self.dirty_regions.remove(&region);
            if self.dirty_regions.is_empty() {
                *coalesce_deadline = None;
            }
        }
    }

    fn handle_invalidate(
        &mut self,
        footprint: &Footprint,
        last_snapshots: &mut HashMap<RegionSubscriptionId, RegionSnapshotPayload>,
        coalesce_deadline: &mut Option<Instant>,
    ) {
        self.prune_closed_subscriptions(last_snapshots);
        if self.subscriptions.is_empty() {
            self.dirty_regions.clear();
            *coalesce_deadline = None;
            return;
        }
        let active_regions: HashSet<RegionKind> =
            self.subscriptions.values().map(|(region, _)| *region).collect();
        self.dirty_regions.retain(|region| active_regions.contains(region));
        for region in map_footprint_to_regions(footprint) {
            if active_regions.contains(&region) {
                self.dirty_regions.insert(region);
            }
        }
        if self.dirty_regions.is_empty() {
            *coalesce_deadline = None;
        } else if coalesce_deadline.is_none() {
            let now = Instant::now();
            *coalesce_deadline =
                Some(now.checked_add(self.cfg.ui_diff_coalesce_window()).unwrap_or(now));
        }
    }

    async fn flush_dirty_regions(
        &mut self,
        dirty: Vec<RegionKind>,
        last_snapshots: &mut HashMap<RegionSubscriptionId, RegionSnapshotPayload>,
    ) -> Vec<RegionKind> {
        self.prune_closed_subscriptions(last_snapshots);
        let mut deferred_regions = Vec::new();
        for region in dirty {
            if !self.subscriptions.values().any(|(r, _)| *r == region) {
                continue;
            }
            let fresh = match diff::load_region_snapshot(&self.read_pool, region).await {
                Ok(snapshot) => snapshot,
                Err(err) => {
                    tracing::warn!(?region, error = %err, "failed to load dirty region snapshot");
                    continue;
                }
            };
            let mut dead_ids = Vec::new();
            let mut any_full = false;
            for (&sub_id, (sub_region, tx)) in &self.subscriptions {
                if *sub_region != region {
                    continue;
                }
                if tx.is_closed() {
                    dead_ids.push(sub_id);
                    continue;
                }
                let maybe_diff = match last_snapshots.get(&sub_id) {
                    Some(prev) => diff::compute_region_batch_diff(prev, &fresh),
                    None => Some(RegionBatchDiffPayload::ReplaceSnapshot(fresh.clone())),
                };
                let Some(batch_diff) = maybe_diff else {
                    continue;
                };
                match tx.try_send(RegionFrame::CoalescedBatchDiff(batch_diff)) {
                    Ok(()) => {
                        last_snapshots.insert(sub_id, fresh.clone());
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => dead_ids.push(sub_id),
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        any_full = true;
                        tracing::warn!(
                            subscription_id = sub_id.as_u64(),
                            ?region,
                            "region update channel full; deferring snapshot baseline update and re-queuing region"
                        );
                    }
                }
            }
            for dead_id in dead_ids {
                self.subscriptions.remove(&dead_id);
                last_snapshots.remove(&dead_id);
            }
            if any_full && self.subscriptions.values().any(|(r, _)| *r == region) {
                deferred_regions.push(region);
            }
        }
        deferred_regions
    }

    fn prune_closed_subscriptions(
        &mut self,
        last_snapshots: &mut HashMap<RegionSubscriptionId, RegionSnapshotPayload>,
    ) {
        self.subscriptions.retain(|id, (_, tx)| {
            if tx.is_closed() {
                last_snapshots.remove(id);
                false
            } else {
                true
            }
        });
    }
}

impl LibrarySchedulerHandle {
    async fn send_msg(&self, msg: SchedulerMsg) -> Result<(), ClientEngineError> {
        self.tx.send(msg).await.map_err(|_| scheduler_channel_closed())
    }

    pub async fn subscribe(&self, region: RegionKind) -> Result<RegionSubscription, ClientEngineError> {
        let (reply, rx) = oneshot::channel();
        self.send_msg(SchedulerMsg::Subscribe { region, reply }).await?;
        rx.await.map_err(|_| scheduler_channel_closed())?
    }

    pub async fn unsubscribe(&self, id: RegionSubscriptionId) -> Result<(), ClientEngineError> {
        self.send_msg(SchedulerMsg::Unsubscribe { id }).await
    }

    pub async fn invalidate_footprint(&self, footprint: Footprint) -> Result<(), ClientEngineError> {
        self.send_msg(SchedulerMsg::InvalidateFootprint { footprint }).await
    }

    pub async fn publish_notification(&self, event: ClientNotificationEvent) -> Result<(), ClientEngineError> {
        self.send_msg(SchedulerMsg::PublishNotification { event }).await
    }

    pub async fn trigger_eviction(&self, notice: BookEvictionNotice) -> Result<(), ClientEngineError> {
        self.send_msg(SchedulerMsg::TriggerEviction { notice }).await
    }

    pub async fn shutdown(&self) -> Result<(), ClientEngineError> {
        let (reply, rx) = oneshot::channel();
        self.send_msg(SchedulerMsg::Shutdown { reply }).await?;
        rx.await.map_err(|_| scheduler_channel_closed())
    }
}
