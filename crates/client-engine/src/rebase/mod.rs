//! Four-phase sentinel differential writeback, zero-I/O three-path Scoped Rebase,
//! and Clock-Heal four-line defenses (`§1.2.2`, `§1.4.3`, `Rule D-4`, `Rule D-5`, `Rule D-7`).

pub mod clock_heal;
pub mod four_phase;
pub(crate) mod scoped_paths;
pub mod scoped_rebase;

pub use clock_heal::{
    ClockHealOutcome, MonotonicServerClockAnchor, PreSendDriftDecision,
    evaluate_pre_send_drift_gate,
};
pub use four_phase::{FourPhaseWritePlan, SentinelStagedRow};
pub use scoped_rebase::{
    InMemoryTopologyView, InboundServerDelta, RebaseOutcome, RebasePath, StagedCheckpointBundle,
    execute_local_work_replay,
};
#[cfg(test)] mod scoped_rebase_paths_tests;
#[cfg(test)] mod scoped_rebase_proptest_tests;
#[cfg(test)] mod clock_heal_fence_tests;
