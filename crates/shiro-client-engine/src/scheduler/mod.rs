//! Single-owner reactive library scheduler actor and 8 `RegionStore` models (`§1.4.4` / `Rule G-9(2)-(3)` / `Rule D-9(4)`).

pub mod actor;
pub(crate) mod diff;
pub mod regions;

pub use actor::{LibrarySchedulerActor, LibrarySchedulerHandle, RegionSubscription};
pub use regions::{
    ClientNotificationEvent, CrossDeviceProgressPrompt, RegionBatchDiffPayload, RegionFrame,
    RegionKind, RegionSnapshotPayload, RegionSubscriptionId, map_footprint_to_regions,
};
