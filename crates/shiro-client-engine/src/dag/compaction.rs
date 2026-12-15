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

use std::collections::{BTreeSet, HashSet};
use std::mem::{Discriminant, discriminant};

use shiro_domain::{BookId, BookmarkId, CommandId, GroupId, SpanId, TagId, Timestamp};
use shiro_protocol::{BookMetadataFieldPatch, CommandEnvelope, LibraryCommand, OutboxStatus};
use shiro_sync_kernel::{Footprint, FootprintTopologyLookup, compute_footprint};

use crate::dag::{DepExtractionContext, FlatCausalDag, OutboxEdge, OutboxEntryMeta};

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
    use CompactionLeafClass as Cls;
    use LibraryCommand as C;
    match trigger {
        C::DeleteBook { .. } | C::DeleteGroup { .. } | C::DeleteTag { .. }
        | C::DeleteBookmark { .. } | C::DeleteBookSpan { .. } => {
            has_unsent_create_root(dag, trigger).then_some(Cls::CreateThenDeleteCancellation)
        }
        C::SetBookTitle { .. } | C::MoveBook { .. } => Some(if has_unsent_create_root(dag, trigger) {
            Cls::UnsentAddBookAbsorption
        } else {
            Cls::StructuralOrNamespaceLeaf
        }),
        C::SetBookMetadata { .. } | C::ArchiveBook { .. } | C::RecolorTag { .. }
        | C::UpdateBookmarkLabel { .. } | C::RestyleBookSpan { .. } => Some(Cls::PureSingleEntityNonStructural),
        C::RenameGroup { .. } | C::ArchiveGroup { .. } | C::MoveGroup { .. }
        | C::RenameTag { .. } | C::MoveTag { .. } | C::AttachBookTag { .. }
        | C::DetachBookTag { .. } => Some(Cls::StructuralOrNamespaceLeaf),
        C::AddBook { .. } | C::CreateGroup { .. } | C::CreateTag { .. }
        | C::AddBookmark { .. } | C::AddBookSpan { .. } => None,
    }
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
    use CompactionDecision::FallbackToAppend as Fb;
    use CompactionLeafClass as Cls;
    let Some(class) = classify_compaction_trigger(dag, trigger) else { return Fb };
    let dropped = collect_dropped_candidates(dag, class, trigger);
    let Some(first_dropped) = dropped.first().copied() else { return Fb };
    if dropped.iter().any(|d| is_ever_sent_or_inflight(d)) { return Fb; }
    let d_ids: HashSet<CommandId> = dropped.iter().map(|d| d.command_id).collect();
    let has_external_out = dropped.iter().any(|d| {
        dag.children_of(d.command_id).iter().any(|&(cid, _)| !d_ids.contains(&cid))
    }) || dag.iter_topo().any(|c| {
        !d_ids.contains(&c.command_id) && c.envelope.precondition_cmd_ids.iter().any(|pid| d_ids.contains(pid))
    });
    if has_external_out { return Fb; }

    let replacement_cmd = match class {
        Cls::CreateThenDeleteCancellation => None,
        Cls::PureSingleEntityNonStructural | Cls::StructuralOrNamespaceLeaf => Some(trigger.clone()),
        Cls::UnsentAddBookAbsorption => {
            let Some(folded) = fold_add_book_absorption(&dropped, trigger) else { return Fb };
            Some(folded)
        }
    };

    let (slices, q_replay) = compute_replay_closure(dag, &dropped, &d_ids, trigger, replacement_cmd.as_ref(), topology);
    let min_d_seq = dropped.iter().fold(first_dropped.local_seq, |m, e| m.min(e.local_seq));
    let blocks_sent_prefix = q_replay.iter().any(|e| is_ever_sent_or_inflight(e) && e.local_seq > min_d_seq);
    let blocks_suffix = matches!(class, Cls::StructuralOrNamespaceLeaf | Cls::UnsentAddBookAbsorption)
        && q_replay.iter().any(|q| q.local_seq > min_d_seq);
    if blocks_sent_prefix || blocks_suffix { return Fb; }

    let dropped_cmd_ids: Vec<CommandId> = dropped.iter().map(|d| d.command_id).collect();
    let seed_footprint = Footprint { slices };
    let Some(repl_cmd) = replacement_cmd else {
        let cancelled_book_id = match trigger {
            LibraryCommand::DeleteBook { book_id } => Some(*book_id),
            _ => None,
        };
        return CompactionDecision::ApplyCompaction(Box::new(AppliedCompactionPlan {
            class, dropped_cmd_ids, replacement: None, recomputed_edges: Vec::new(),
            seed_footprint, cancelled_book_id,
        }));
    };

    let d_ref = &d_ids;
    let reduced_dag = FlatCausalDag::from_persisted(
        dag.iter_topo().filter(|e| !d_ref.contains(&e.command_id)).cloned(),
        dag.iter_topo().filter(|e| !d_ref.contains(&e.command_id)).flat_map(|e| {
            let p = e.command_id;
            dag.children_of(p).iter().filter_map(move |&(c, dep_kind)| {
                (!d_ref.contains(&c)).then_some(OutboxEdge { parent_cmd_id: p, child_cmd_id: c, dep_kind })
            })
        }),
    );
    let dep = reduced_dag.extract_dependencies_for(trigger_cmd_id, &repl_cmd, local_now, &DepExtractionContext::default());
    let occurred_at = dropped.iter().fold(dep.occurred_at_floor, |acc, d| acc.max(d.occurred_at));
    let hlc = dropped.iter().fold(first_dropped.hlc, |acc, d| acc.max(d.hlc));
    CompactionDecision::ApplyCompaction(Box::new(AppliedCompactionPlan {
        class,
        dropped_cmd_ids,
        replacement: Some(CommandEnvelope {
            command_id: trigger_cmd_id,
            precondition_cmd_ids: dep.hard_precondition_ids,
            occurred_at,
            hlc,
            command: repl_cmd,
        }),
        recomputed_edges: dep.edges,
        seed_footprint,
        cancelled_book_id: None,
    }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LeafKey {
    BookTitle(BookId), BookMove(BookId), BookArchive(BookId),
    BookMeta(BookId, Discriminant<BookMetadataFieldPatch>), BookTag(BookId, TagId),
    GroupRename(GroupId), GroupArchive(GroupId), GroupMove(GroupId),
    TagRename(TagId), TagRecolor(TagId), TagMove(TagId),
    BookmarkLabel(BookId, BookmarkId), BookSpanStyle(BookId, SpanId),
}

fn is_ever_sent_or_inflight(e: &OutboxEntryMeta) -> bool {
    e.ever_sent || matches!(e.status, OutboxStatus::InFlight { .. } | OutboxStatus::Queued { ever_sent: true })
}

fn has_unsent_create_root(dag: &FlatCausalDag, trigger: &LibraryCommand) -> bool {
    use LibraryCommand as C;
    dag.iter_topo().any(|e| !is_ever_sent_or_inflight(e) && match (trigger, &e.envelope.command) {
        (C::DeleteBook { book_id } | C::SetBookTitle { book_id, .. } | C::MoveBook { book_id, .. }, C::AddBook { book_id: b, .. }) => b == book_id,
        (C::DeleteGroup { group_id }, C::CreateGroup { group_id: g, .. }) => g == group_id,
        (C::DeleteTag { tag_id }, C::CreateTag { tag_id: t, .. }) => t == tag_id,
        (C::DeleteBookmark { book_id, bookmark_id }, C::AddBookmark { book_id: b, bookmark_id: bm, .. }) => b == book_id && bm == bookmark_id,
        (C::DeleteBookSpan { book_id, span_id }, C::AddBookSpan { book_id: b, span_id: sp, .. }) => b == book_id && sp == span_id,
        _ => false,
    })
}

fn leaf_key(cmd: &LibraryCommand) -> Option<LeafKey> {
    use LibraryCommand as C;
    Some(match cmd {
        C::SetBookTitle { book_id, .. } => LeafKey::BookTitle(*book_id),
        C::MoveBook { book_id, .. } => LeafKey::BookMove(*book_id),
        C::ArchiveBook { book_id, .. } => LeafKey::BookArchive(*book_id),
        C::SetBookMetadata { book_id, patch } => LeafKey::BookMeta(*book_id, discriminant(patch)),
        C::AttachBookTag { book_id, tag_id, .. } | C::DetachBookTag { book_id, tag_id } => LeafKey::BookTag(*book_id, *tag_id),
        C::RenameGroup { group_id, .. } => LeafKey::GroupRename(*group_id),
        C::ArchiveGroup { group_id, .. } => LeafKey::GroupArchive(*group_id),
        C::MoveGroup { group_id, .. } => LeafKey::GroupMove(*group_id),
        C::RenameTag { tag_id, .. } => LeafKey::TagRename(*tag_id),
        C::RecolorTag { tag_id, .. } => LeafKey::TagRecolor(*tag_id),
        C::MoveTag { tag_id, .. } => LeafKey::TagMove(*tag_id),
        C::UpdateBookmarkLabel { book_id, bookmark_id, .. } => LeafKey::BookmarkLabel(*book_id, *bookmark_id),
        C::RestyleBookSpan { book_id, span_id, .. } => LeafKey::BookSpanStyle(*book_id, *span_id),
        _ => return None,
    })
}

fn collect_dropped_candidates<'a>(dag: &'a FlatCausalDag, class: CompactionLeafClass, trigger: &LibraryCommand) -> Vec<&'a OutboxEntryMeta> {
    use CompactionLeafClass as Cls;
    use LibraryCommand as C;
    match class {
        Cls::PureSingleEntityNonStructural | Cls::StructuralOrNamespaceLeaf => {
            let Some(key) = leaf_key(trigger) else { return Vec::new() };
            let mut out = Vec::new();
            for e in dag.iter_topo() {
                if leaf_key(&e.envelope.command) == Some(key) {
                    if is_ever_sent_or_inflight(e) { out.clear(); } else { out.push(e); }
                }
            }
            out
        }
        Cls::UnsentAddBookAbsorption => {
            let (C::SetBookTitle { book_id, .. } | C::MoveBook { book_id, .. }) = trigger else { return Vec::new() };
            dag.iter_topo().filter(|e| matches!(
                &e.envelope.command,
                C::AddBook { book_id: b, .. } | C::SetBookTitle { book_id: b, .. } | C::MoveBook { book_id: b, .. } if b == book_id
            )).collect()
        }
        Cls::CreateThenDeleteCancellation => {
            dag.iter_topo().filter(|e| belongs_to_cancel_chain(trigger, &e.envelope.command)).collect()
        }
    }
}

fn belongs_to_cancel_chain(trigger: &LibraryCommand, cmd: &LibraryCommand) -> bool {
    use LibraryCommand as C;
    match trigger {
        C::DeleteBook { book_id } => matches!(cmd,
            C::AddBook { book_id: b, .. } | C::SetBookTitle { book_id: b, .. } | C::SetBookMetadata { book_id: b, .. }
            | C::MoveBook { book_id: b, .. } | C::ArchiveBook { book_id: b, .. } | C::DeleteBook { book_id: b }
            | C::AttachBookTag { book_id: b, .. } | C::DetachBookTag { book_id: b, .. } | C::AddBookmark { book_id: b, .. }
            | C::UpdateBookmarkLabel { book_id: b, .. } | C::DeleteBookmark { book_id: b, .. } | C::AddBookSpan { book_id: b, .. }
            | C::RestyleBookSpan { book_id: b, .. } | C::DeleteBookSpan { book_id: b, .. } if b == book_id),
        C::DeleteGroup { group_id } => matches!(cmd,
            C::CreateGroup { group_id: g, .. } | C::RenameGroup { group_id: g, .. } | C::ArchiveGroup { group_id: g, .. }
            | C::MoveGroup { group_id: g, .. } | C::DeleteGroup { group_id: g } if g == group_id),
        C::DeleteTag { tag_id } => matches!(cmd,
            C::CreateTag { tag_id: t, .. } | C::RenameTag { tag_id: t, .. } | C::RecolorTag { tag_id: t, .. }
            | C::MoveTag { tag_id: t, .. } | C::DeleteTag { tag_id: t } if t == tag_id),
        C::DeleteBookmark { book_id, bookmark_id } => matches!(cmd,
            C::AddBookmark { book_id: b, bookmark_id: bm, .. } | C::UpdateBookmarkLabel { book_id: b, bookmark_id: bm, .. }
            | C::DeleteBookmark { book_id: b, bookmark_id: bm } if b == book_id && bm == bookmark_id),
        C::DeleteBookSpan { book_id, span_id } => matches!(cmd,
            C::AddBookSpan { book_id: b, span_id: sp, .. } | C::RestyleBookSpan { book_id: b, span_id: sp, .. }
            | C::DeleteBookSpan { book_id: b, span_id: sp } if b == book_id && sp == span_id),
        _ => false,
    }
}

fn fold_add_book_absorption(dropped: &[&OutboxEntryMeta], trigger: &LibraryCommand) -> Option<LibraryCommand> {
    use LibraryCommand as C;
    let mut base: Option<LibraryCommand> = None;
    for cmd in dropped.iter().map(|e| &e.envelope.command).chain(std::iter::once(trigger)) {
        match cmd {
            C::AddBook { .. } if base.is_none() => base = Some(cmd.clone()),
            C::SetBookTitle { title: t, .. } => {
                let Some(C::AddBook { title, .. }) = base.as_mut() else { return None };
                *title = t.clone();
            }
            C::MoveBook { group_id: g, .. } => {
                let Some(C::AddBook { group_id, .. }) = base.as_mut() else { return None };
                *group_id = *g;
            }
            _ => return None,
        }
    }
    base
}

fn compute_replay_closure<'a>(
    dag: &'a FlatCausalDag,
    dropped: &[&OutboxEntryMeta],
    d_ids: &HashSet<CommandId>,
    trigger: &LibraryCommand,
    replacement_cmd: Option<&LibraryCommand>,
    topology: &impl FootprintTopologyLookup,
) -> (BTreeSet<shiro_sync_kernel::StateSliceId>, Vec<&'a OutboxEntryMeta>) {
    let mut slices = BTreeSet::new();
    for d in dropped { slices.extend(compute_footprint(&d.envelope.command, topology).slices); }
    slices.extend(compute_footprint(trigger, topology).slices);
    if let Some(repl) = replacement_cmd && repl != trigger {
        slices.extend(compute_footprint(repl, topology).slices);
    }
    let mut remaining: Vec<(&OutboxEntryMeta, Footprint)> = dag.iter_topo()
        .filter(|e| !d_ids.contains(&e.command_id))
        .map(|e| (e, compute_footprint(&e.envelope.command, topology)))
        .collect();
    let mut selected_ids: HashSet<CommandId> = d_ids.clone();
    let mut q_replay = Vec::new();
    loop {
        let (mut progressed, mut next) = (false, Vec::with_capacity(remaining.len()));
        for (entry, fp) in remaining {
            let touches_slice = fp.slices.iter().any(|s| slices.contains(s));
            let linked_in_dag = dag
                .parents_of(entry.command_id)
                .iter()
                .any(|(p, _)| selected_ids.contains(p))
                || dag
                    .children_of(entry.command_id)
                    .iter()
                    .any(|(c, _)| selected_ids.contains(c));
            if touches_slice || linked_in_dag {
                selected_ids.insert(entry.command_id);
                slices.extend(fp.slices);
                q_replay.push(entry);
                progressed = true;
            } else {
                next.push((entry, fp));
            }
        }
        remaining = next;
        if !progressed { break; }
    }
    (slices, q_replay)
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
