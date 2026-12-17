//! Isolated client workspace lifecycle FSM and `ClientLsmStore` telemetry bridge (`§1.4.1`, `§1.4.5`).

pub mod manager;
pub mod telemetry_bridge;

pub use manager::{WorkspaceClonePlan, WorkspaceHandle, WorkspaceState};
pub use telemetry_bridge::{
    flush_book_close_or_eviction_tail, open_book_instant_resume, record_local_telemetry_event,
};
