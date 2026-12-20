//! Reactive region discriminants, pure dirty-region mappers, and bounded engine side-effect sink
//! (`§1.4.4` / `Rule G-9(2)-(3)` / `Rule D-9(4)`).

pub mod regions;
pub mod sink;

pub use regions::{
    ClientNotificationEvent, CrossDeviceProgressPrompt, RegionKind, map_footprint_to_regions,
    map_local_commands_to_regions,
};
pub use sink::{EngineEffectReceivers, EngineEffectSink};
