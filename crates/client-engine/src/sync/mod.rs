//! Client sync Content Plane, dual-track CAS backfill, WS four-phase FSM, and sync engine actor (`§1.2.2`, `§1.2.3`, `§1.2.4`).

pub mod content_plane;
pub mod engine;
pub(crate) mod full_duplex;
pub mod state;
pub(crate) mod ws_session;

pub use content_plane::{
    CasHeadProbeOutcome, CasUploadOutcome, ContentPlaneClient, ContentPlaneLimits,
    LiveBookAssetRequirement,
};
pub use engine::{
    SyncEngineActor, SyncEngineBootstrap, SyncEngineHandle, default_client_runtime_config,
    validate_client_runtime_config,
};
pub use state::{CatchUpPath, KeepaliveMode, SyncConnectionSnapshot, WsSyncPhase};
