//! Flat multi-parent Causal DAG and hard-precondition-only subgraph eviction skeleton
//! (`Rule G-5(3)`, `Rule D-2(1)-(3)`, `VETO-1.3`, `VETO-6.1`).

use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroUsize,
};

use shiro_domain::{BookId, CommandId, GroupId, Timestamp};
use shiro_protocol::{
    CommandEnvelope, DepKind, Hlc, LibraryCommand, LocalSeq, OutboxStatus,
};

/// In-memory metadata for a single pending outbox node indexed inside [`FlatCausalDag`].
#[derive(Debug, Clone, PartialEq)]
pub struct OutboxEntryMeta {
    pub command_id: CommandId,
    pub local_seq: LocalSeq,
    pub status: OutboxStatus,
    pub ever_sent: bool,
    pub hlc: Hlc,
    pub occurred_at: Timestamp,
    pub envelope: CommandEnvelope,
}

/// Directed causal or ordering edge stored in `outbox_deps` using [`DepKind`] (`Rule D-2(1)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutboxEdge {
    pub parent_cmd_id: CommandId,
    pub child_cmd_id: CommandId,
    pub dep_kind: DepKind,
}

/// Context needed by `Rule D-2(1)` to attach `HardPrecondition` / `OrderingBarrier` & `CanonicalStem` sibling barriers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepExtractionContext {
    pub base_group_member_books: HashMap<GroupId, Vec<BookId>>,
    pub base_group_member_subgroups: HashMap<GroupId, Vec<GroupId>>,
    pub same_tx_fanout_cmd_ids: Vec<CommandId>,
}

/// Extracted dependency edges, wire-level hard preconditions, and `Rule G-5(3)` monotonic `occurred_at` floor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyExtractionResult {
    pub edges: Vec<OutboxEdge>,
    pub hard_precondition_ids: Vec<CommandId>,
    pub occurred_at_floor: Timestamp,
}

/// Output of `Causal Subgraph Eviction`: cascades ONLY along `DepKind::HardPrecondition`;
/// deletes outgoing `DepKind::OrderingBarrier` edges and unlocks downstream nodes without evicting them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CausalEvictionPlan {
    pub evicted_cmd_ids: Vec<CommandId>,
    pub removed_ordering_barriers: Vec<(CommandId, CommandId)>,
    pub refreshed_ready_ids: Vec<CommandId>,
}

/// Ready-to-push candidates partitioned under `max_unacked_ever_sent` budget (`Rule D-2(2)-(3)`):
/// previously sent prefix `b_sent` drained before newly eligible topological candidates `b_new`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReadyPushCandidates {
    pub b_sent: Vec<OutboxEntryMeta>,
    pub b_new: Vec<OutboxEntryMeta>,
}

/// Flat multi-parent Causal DAG indexed by `LocalSeq` + adjacency maps (zero pointer trees, VETO-6.1).
#[derive(Debug, Clone, Default)]
pub struct FlatCausalDag {
    entries: BTreeMap<LocalSeq, OutboxEntryMeta>,
    seq_by_cmd: HashMap<CommandId, LocalSeq>,
    parents: HashMap<CommandId, Vec<(CommandId, DepKind)>>,
    children: HashMap<CommandId, Vec<(CommandId, DepKind)>>,
}

impl FlatCausalDag {
    /// Reconstructs a flat Causal DAG from persisted outbox entries and directed edges.
    pub fn from_persisted(
        entries: impl IntoIterator<Item = OutboxEntryMeta>,
        edges: impl IntoIterator<Item = OutboxEdge>,
    ) -> Self {
        let _ = (entries, edges);
        todo!()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get_by_cmd(&self, id: CommandId) -> Option<&OutboxEntryMeta> {
        self.seq_by_cmd
            .get(&id)
            .and_then(|seq| self.entries.get(seq))
    }

    pub fn parents_of(&self, child: CommandId) -> &[(CommandId, DepKind)] {
        self.parents.get(&child).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn children_of(&self, parent: CommandId) -> &[(CommandId, DepKind)] {
        self.children.get(&parent).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn iter_topo(&self) -> impl Iterator<Item = &OutboxEntryMeta> {
        self.entries.values()
    }

    /// Computes `DepKind::HardPrecondition` / `DepKind::OrderingBarrier` edges and the `occurred_at` floor (`Rule G-5(3)`).
    pub fn extract_dependencies_for(
        &self,
        child_cmd_id: CommandId,
        command: &LibraryCommand,
        local_now: Timestamp,
        ctx: &DepExtractionContext,
    ) -> DependencyExtractionResult {
        let _ = (self, child_cmd_id, command, local_now, ctx);
        todo!()
    }

    /// Plans hard-precondition-only eviction for rejected `roots` while unlinking `DepKind::OrderingBarrier` edges.
    pub fn plan_hard_precondition_eviction(&self, roots: &[CommandId]) -> CausalEvictionPlan {
        let _ = (self, roots);
        todo!()
    }

    /// Recomputes `OutboxStatus` readiness until fixpoint across the flat DAG and returns transitioned command IDs.
    pub fn recompute_readiness_fixpoint(&mut self) -> Vec<CommandId> {
        let _ = self;
        todo!()
    }

    /// Selects `b_sent` then topological `b_new` push candidates under the `max_unacked_ever_sent` budget (`Rule D-2(2)-(3)`).
    pub fn select_topological_ready_candidates(
        &self,
        max_unacked_ever_sent: NonZeroUsize,
    ) -> ReadyPushCandidates {
        let _ = (self, max_unacked_ever_sent);
        todo!()
    }
}
