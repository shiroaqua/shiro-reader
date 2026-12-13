//! Flat dual-edge Causal DAG, unsent algebraic compaction, and local Write Path A facade
//! (`Rule D-2(1)-(3)`, `Rule D-3(1)-(3)`).

pub mod causal_dag;
pub mod compaction;
pub mod write_facade;

pub use causal_dag::{
    CausalEvictionPlan, DepExtractionContext, DependencyExtractionResult, FlatCausalDag,
    OutboxEdge, OutboxEntryMeta, ReadyPushCandidates,
};
pub use compaction::{
    AppliedCompactionPlan, CompactionDecision, CompactionLeafClass, classify_compaction_trigger,
    evaluate_unsent_compaction,
};
pub use write_facade::{
    LocalWriteClockInput, LocalWriteOutcome, submit_local_command, submit_single_tx_fanout,
};
