//! Zero-query, zero-cache, zero-timer bounded channel sink for `SyncEngineActor` side effects
//! (`§1.4.4` / `Rule G-9(3)` / `Rule D-9(4)`).

use std::num::NonZeroUsize;

use protocol::LibraryCommand;
use sync_kernel::Footprint;
use tokio::sync::mpsc;

use crate::{
    ClientEngineError,
    eviction::{BookEvictionHandler, BookEvictionNotice},
    scheduler::regions::{
        ClientNotificationEvent, RegionKind, map_footprint_to_regions,
        map_local_commands_to_regions,
    },
};

const DIRTY_REGIONS_SINK_ACTOR_NAME: &str = "engine_dirty_regions_sink";
const NOTIFICATION_SINK_ACTOR_NAME: &str = "engine_notification_sink";

/// Bounded channel receivers paired with [`EngineEffectSink::bounded_channels`].
#[derive(Debug)]
pub struct EngineEffectReceivers {
    pub dirty_regions_rx: mpsc::Receiver<Vec<RegionKind>>,
    pub notifications_rx: mpsc::Receiver<ClientNotificationEvent>,
}

/// Lightweight, cloneable side-effect sink forwarding dirty regions, book eviction notices,
/// and client notifications from `L5: client-engine` to the single outer `LibrarySchedulerActor`
/// over bounded channels with zero SQLite queries, zero caches, and zero timers.
#[derive(Debug, Clone)]
pub struct EngineEffectSink {
    dirty_regions_tx: mpsc::Sender<Vec<RegionKind>>,
    eviction: BookEvictionHandler,
    notifications_tx: mpsc::Sender<ClientNotificationEvent>,
}

impl EngineEffectSink {
    /// Constructs a sink from existing bounded senders and a [`BookEvictionHandler`].
    #[must_use]
    pub fn new(
        dirty_regions_tx: mpsc::Sender<Vec<RegionKind>>,
        eviction: BookEvictionHandler,
        notifications_tx: mpsc::Sender<ClientNotificationEvent>,
    ) -> Self {
        Self {
            dirty_regions_tx,
            eviction,
            notifications_tx,
        }
    }

    /// Creates bounded dirty-region and notification channels paired with an existing [`BookEvictionHandler`].
    #[must_use]
    pub fn bounded_channels(
        eviction: BookEvictionHandler,
        dirty_regions_capacity: NonZeroUsize,
        notification_capacity: NonZeroUsize,
    ) -> (Self, EngineEffectReceivers) {
        let (dirty_regions_tx, dirty_regions_rx) = mpsc::channel(dirty_regions_capacity.get());
        let (notifications_tx, notifications_rx) = mpsc::channel(notification_capacity.get());
        (
            Self {
                dirty_regions_tx,
                eviction,
                notifications_tx,
            },
            EngineEffectReceivers {
                dirty_regions_rx,
                notifications_rx,
            },
        )
    }

    /// Enqueues a non-empty batch of dirty [`RegionKind`] discriminants with bounded backpressure.
    pub async fn invalidate_regions(
        &self,
        regions: Vec<RegionKind>,
    ) -> Result<(), ClientEngineError> {
        if regions.is_empty() {
            return Ok(());
        }
        self.dirty_regions_tx.send(regions).await.map_err(|_| {
            ClientEngineError::ActorChannelClosed {
                actor: DIRTY_REGIONS_SINK_ACTOR_NAME,
            }
        })
    }

    /// Maps an affected sync [`Footprint`] to dirty [`RegionKind`] entries and enqueues them.
    pub async fn invalidate_footprint(
        &self,
        footprint: &Footprint,
    ) -> Result<(), ClientEngineError> {
        if footprint.slices.is_empty() {
            return Ok(());
        }
        self.invalidate_regions(map_footprint_to_regions(footprint))
            .await
    }

    /// Maps committed local write commands and their dynamic [`Footprint`] to precise dirty
    /// [`RegionKind`] entries and enqueues them.
    pub async fn invalidate_local_commands(
        &self,
        commands: &[LibraryCommand],
        affected_footprint: &Footprint,
    ) -> Result<(), ClientEngineError> {
        if affected_footprint.slices.is_empty() {
            return Ok(());
        }
        self.invalidate_regions(map_local_commands_to_regions(commands, affected_footprint))
            .await
    }

    /// Enqueues a book eviction notice onto the underlying [`BookEvictionHandler`].
    pub async fn trigger_eviction(
        &self,
        notice: BookEvictionNotice,
    ) -> Result<(), ClientEngineError> {
        self.eviction.notify(notice).await
    }

    /// Enqueues a client notification event with bounded backpressure.
    pub async fn publish_notification(
        &self,
        event: ClientNotificationEvent,
    ) -> Result<(), ClientEngineError> {
        self.notifications_tx.send(event).await.map_err(|_| {
            ClientEngineError::ActorChannelClosed {
                actor: NOTIFICATION_SINK_ACTOR_NAME,
            }
        })
    }
}
