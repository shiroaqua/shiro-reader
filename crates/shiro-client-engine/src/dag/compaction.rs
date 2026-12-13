//! Unsent algebraic compaction classification and guard evaluation (`Rule D-3(1)-(3)`).
//!
//! Strictly partitions compaction candidates into four closed classes:
//! 1. 5 pure single-entity non-structural leaf commands (`SetBookMetadata`, `ArchiveBook`,
//!    `RecolorTag`, `UpdateBookmarkLabel`, `RestyleBookSpan`);
//! 2. 9 structural / namespace / rich-tombstone / relation leaf commands (`SetBookTitle`,
//!    `MoveBook`, `RenameGroup`, `ArchiveGroup`, `MoveGroup`, `RenameTag`, `MoveTag`,
//!    `AttachBookTag`, `DetachBookTag`), which additionally require the `Q_replay` suffix
//!    non-blocking guard;
//! 3. `UnsentAddBookAbsorption`, absorbing suffix `SetBookTitle` / `MoveBook` into an unsent
//!    `AddBook` (`ever_sent == false`) while preserving its `BlockedOnAsset` / ready state and
//!    enforcing the `Q_replay` suffix non-blocking guard;
//! 4. `CreateThenDeleteCancellation`, zero-trace cancellation of a closed unsent entity
//!    subgraph (including `BookEvictionReason::UnsentCompacted` signaling when cancelling a book).

use shiro_domain::{BookId, CommandId, Timestamp};
use shiro_protocol::{CommandEnvelope, LibraryCommand};
use shiro_sync_kernel::{Footprint, FootprintTopologyLookup};

use crate::dag::{FlatCausalDag, OutboxEdge};

/// Rule D-3(3): Strict classification of unsent algebraic compaction eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionLeafClass {
    /// 5 pure single-entity non-structural leaf classes (exempt from extra `Q_replay` suffix guard):
    /// `SetBookMetadata`, `ArchiveBook`, `RecolorTag`, `UpdateBookmarkLabel`, `RestyleBookSpan`.
    PureSingleEntityNonStructural,
    /// 9 structural / namespace / rich-tombstone / relation leaf classes (MUST satisfy `Q_replay`
    /// suffix guard): `SetBookTitle`, `MoveBook`, `RenameGroup`, `ArchiveGroup`, `MoveGroup`,
    /// `RenameTag`, `MoveTag`, `AttachBookTag`, `DetachBookTag`.
    StructuralOrNamespaceLeaf,
    /// Absorbing `SetBookTitle` / `MoveBook` into an unsent `AddBook` while preserving asset
    /// readiness (MUST satisfy `Q_replay` suffix guard).
    UnsentAddBookAbsorption,
    /// Closed create-then-delete entity subgraph cancellation (may emit `cancelled_book_id` for
    /// `BookEvictionReason::UnsentCompacted`).
    CreateThenDeleteCancellation,
}

/// Deterministic compaction plan produced when all Rule D-3(1)-(3) guards pass.
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedCompactionPlan {
    pub class: CompactionLeafClass,
    pub dropped_cmd_ids: Vec<CommandId>,
    pub replacement: Option<CommandEnvelope>,
    pub recomputed_edges: Vec<OutboxEdge>,
    pub seed_footprint: Footprint,
    pub cancelled_book_id: Option<BookId>,
}

/// Result of evaluating unsent algebraic compaction against the current flat causal DAG.
///
/// The applied plan is heap-boxed as a concrete value struct so `CompactionDecision` benefits from
/// `Box` non-null niche optimization (`size_of::<CompactionDecision>() == size_of::<usize>()`).
#[derive(Debug, Clone, PartialEq)]
pub enum CompactionDecision {
    /// Any Rule D-3 guard failed (`ever_sent`, external outgoing dependency, In-Flight Prefix
    /// Safety Guard, or `Q_replay` suffix guard); caller must fall back to appending the command.
    FallbackToAppend,
    /// All guards succeeded; caller atomically applies the replacement/cancellation plan.
    ApplyCompaction(Box<AppliedCompactionPlan>),
}

/// Classifies a newly submitted local command into its `Rule D-3(3)` compaction class, if eligible.
pub fn classify_compaction_trigger(
    dag: &FlatCausalDag,
    trigger: &LibraryCommand,
) -> Option<CompactionLeafClass> {
    let _ = (dag, trigger);
    todo!()
}

/// Evaluates `Rule D-3(1)` unified guard, `Rule D-3(2)` In-Flight Prefix Safety Guard, and the
/// 5-vs-9 `Q_replay` suffix guard using static dispatch over `FootprintTopologyLookup`.
pub fn evaluate_unsent_compaction(
    dag: &FlatCausalDag,
    trigger_cmd_id: CommandId,
    trigger: &LibraryCommand,
    local_now: Timestamp,
    topology: &impl FootprintTopologyLookup,
) -> CompactionDecision {
    let _ = (dag, trigger_cmd_id, trigger, local_now, topology);
    todo!()
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use super::{CompactionDecision, CompactionLeafClass};

    #[test]
    fn compaction_decision_uses_box_niche_layout() {
        assert_eq!(size_of::<CompactionDecision>(), size_of::<usize>());
    }

    #[test]
    fn compaction_leaf_class_variants_are_exhaustive_and_distinct() {
        let classes = [
            CompactionLeafClass::PureSingleEntityNonStructural,
            CompactionLeafClass::StructuralOrNamespaceLeaf,
            CompactionLeafClass::UnsentAddBookAbsorption,
            CompactionLeafClass::CreateThenDeleteCancellation,
        ];
        for (idx, class) in classes.iter().enumerate() {
            let tag = match class {
                CompactionLeafClass::PureSingleEntityNonStructural => 0,
                CompactionLeafClass::StructuralOrNamespaceLeaf => 1,
                CompactionLeafClass::UnsentAddBookAbsorption => 2,
                CompactionLeafClass::CreateThenDeleteCancellation => 3,
            };
            assert_eq!(idx, tag);
        }
    }
}
