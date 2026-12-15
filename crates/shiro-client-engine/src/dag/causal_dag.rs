//! Flat multi-parent Causal DAG and hard-precondition-only subgraph eviction skeleton
//! (`Rule G-5(3)`, `Rule D-2(1)-(3)`, `VETO-1.3`, `VETO-6.1`).

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    mem::discriminant,
    num::NonZeroUsize,
};

use shiro_domain::{
    BookId, BookTitle, CanonicalStem, CommandId, GroupId, GroupName, TagId, TagName, Timestamp,
};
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
        let (mut entry_map, mut seq_by_cmd) = (BTreeMap::new(), HashMap::new());
        for entry in entries {
            let (cmd_id, seq) = (entry.command_id, entry.local_seq);
            if let Some(prev_seq) = seq_by_cmd.insert(cmd_id, seq) && prev_seq != seq {
                entry_map.remove(&prev_seq);
            }
            if let Some(prev_entry) = entry_map.insert(seq, entry) && prev_entry.command_id != cmd_id {
                seq_by_cmd.remove(&prev_entry.command_id);
            }
        }
        let mut dedup: BTreeMap<(LocalSeq, LocalSeq), (CommandId, CommandId, DepKind)> = BTreeMap::new();
        for e in edges {
            if e.parent_cmd_id == e.child_cmd_id { continue; }
            let (Some(&ps), Some(&cs)) = (seq_by_cmd.get(&e.parent_cmd_id), seq_by_cmd.get(&e.child_cmd_id)) else { continue };
            dedup
                .entry((ps, cs))
                .and_modify(|s| if e.dep_kind == DepKind::HardPrecondition { s.2 = DepKind::HardPrecondition; })
                .or_insert((e.parent_cmd_id, e.child_cmd_id, e.dep_kind));
        }
        let mut parents: HashMap<CommandId, Vec<(CommandId, DepKind)>> = HashMap::new();
        let mut children: HashMap<CommandId, Vec<(CommandId, DepKind)>> = HashMap::new();
        for (_, (parent, child, kind)) in dedup {
            parents.entry(child).or_default().push((parent, kind));
            children.entry(parent).or_default().push((child, kind));
        }
        Self { entries: entry_map, seq_by_cmd, parents, children }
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
        self.extract_dependencies_with_base_catalog(
            child_cmd_id,
            command,
            local_now,
            ctx,
            &BaseNamespaceCatalog::default(),
        )
    }

    pub(crate) fn extract_dependencies_with_base_catalog(
        &self,
        child_cmd_id: CommandId,
        command: &LibraryCommand,
        local_now: Timestamp,
        ctx: &DepExtractionContext,
        base_catalog: &BaseNamespaceCatalog,
    ) -> DependencyExtractionResult {
        let mut tracker = NsTracker::from_context(ctx, base_catalog);
        let tracked: Vec<(&OutboxEntryMeta, NodeTrack)> = self
            .iter_topo()
            .filter(|e| e.command_id != child_cmd_id)
            .map(|e| (e, tracker.record(&e.envelope.command)))
            .collect();
        let landing = tracker.landing_slot(command);
        let (mut edges, mut hard_precondition_ids, mut occurred_at_floor) =
            (Vec::new(), Vec::new(), local_now);
        for (prev, track) in tracked {
            if let Some(dep_kind) = classify_dependency(
                prev,
                &track,
                command,
                landing.as_ref(),
                ctx,
                &base_catalog.base_tag_subtags,
            ) {
                edges.push(OutboxEdge { parent_cmd_id: prev.command_id, child_cmd_id, dep_kind });
                if dep_kind == DepKind::HardPrecondition {
                    hard_precondition_ids.push(prev.command_id);
                    if prev.occurred_at > occurred_at_floor {
                        occurred_at_floor = prev.occurred_at;
                    }
                }
            }
        }
        DependencyExtractionResult { edges, hard_precondition_ids, occurred_at_floor }
    }

    /// Plans hard-precondition-only eviction for rejected `roots` while unlinking `DepKind::OrderingBarrier` edges.
    pub fn plan_hard_precondition_eviction(&self, roots: &[CommandId]) -> CausalEvictionPlan {
        let (mut evicted, mut queue) = (HashSet::new(), VecDeque::new());
        for &root in roots {
            if self.seq_by_cmd.contains_key(&root) && evicted.insert(root) { queue.push_back(root); }
        }
        if evicted.is_empty() { return CausalEvictionPlan::default(); }
        while let Some(curr) = queue.pop_front() {
            for &(child, kind) in self.children_of(curr) {
                if kind == DepKind::HardPrecondition && evicted.insert(child) { queue.push_back(child); }
            }
        }
        let evicted_cmd_ids: Vec<CommandId> = self.iter_topo()
            .filter(|e| evicted.contains(&e.command_id)).map(|e| e.command_id).collect();
        let (mut removed_ordering_barriers, mut affected) = (Vec::new(), HashSet::new());
        for &parent in &evicted_cmd_ids {
            for &(child, kind) in self.children_of(parent) {
                if !evicted.contains(&child) && kind == DepKind::OrderingBarrier {
                    removed_ordering_barriers.push((parent, child));
                    if affected.insert(child) { queue.push_back(child); }
                }
            }
        }
        while let Some(curr) = queue.pop_front() {
            for &(child, _) in self.children_of(curr) {
                if !evicted.contains(&child) && affected.insert(child) { queue.push_back(child); }
            }
        }
        let refreshed_ready_ids = if affected.is_empty() {
            Vec::new()
        } else {
            let mut surviving = Self::from_persisted(
                self.iter_topo().filter(|e| !evicted.contains(&e.command_id)).cloned(),
                self.children.iter().flat_map(|(&p, cs)| {
                    cs.iter().map(move |&(c, dep_kind)| OutboxEdge { parent_cmd_id: p, child_cmd_id: c, dep_kind })
                }),
            );
            surviving.recompute_readiness_fixpoint().into_iter().filter(|id| affected.contains(id)).collect()
        };
        CausalEvictionPlan { evicted_cmd_ids, removed_ordering_barriers, refreshed_ready_ids }
    }

    /// Recomputes `OutboxStatus` readiness until fixpoint across the flat DAG and returns transitioned command IDs.
    pub fn recompute_readiness_fixpoint(&mut self) -> Vec<CommandId> {
        let initially_blocked: HashSet<CommandId> = self.entries.values()
            .filter(|e| matches!(e.status, OutboxStatus::BlockedOnCausal { .. }))
            .map(|e| e.command_id).collect();
        let seqs: Vec<LocalSeq> = self.entries.keys().copied().collect();
        for _ in 0..seqs.len().saturating_add(1) {
            let mut changed = false;
            for &seq in &seqs {
                let next_status = self.entries.get(&seq).and_then(|entry| {
                    if matches!(entry.status, OutboxStatus::BlockedOnAsset { .. } | OutboxStatus::InFlight { .. }) {
                        return None;
                    }
                    let unready = self.parents_of(entry.command_id).iter().filter(|&&(pid, _)| {
                        self.get_by_cmd(pid).is_some_and(|p| {
                            matches!(p.status, OutboxStatus::BlockedOnAsset { .. } | OutboxStatus::BlockedOnCausal { .. })
                        })
                    }).count();
                    let ever_sent = entry.ever_sent || matches!(entry.status, OutboxStatus::Queued { ever_sent: true });
                    let candidate = match NonZeroUsize::new(unready) {
                        Some(unmet_parent_count) => OutboxStatus::BlockedOnCausal { unmet_parent_count },
                        None => OutboxStatus::Queued { ever_sent },
                    };
                    (candidate != entry.status).then_some(candidate)
                });
                if let Some(status) = next_status && let Some(entry) = self.entries.get_mut(&seq) {
                    entry.status = status;
                    changed = true;
                }
            }
            if !changed { break; }
        }
        self.entries.values()
            .filter(|e| initially_blocked.contains(&e.command_id) && matches!(e.status, OutboxStatus::Queued { .. }))
            .map(|e| e.command_id).collect()
    }

    /// Selects `b_sent` then topological `b_new` push candidates under the `max_unacked_ever_sent` budget (`Rule D-2(2)-(3)`).
    pub fn select_topological_ready_candidates(
        &self,
        max_unacked_ever_sent: NonZeroUsize,
    ) -> ReadyPushCandidates {
        let total_ever_sent = self.iter_topo().filter(|e| {
            e.ever_sent || matches!(e.status, OutboxStatus::InFlight { .. } | OutboxStatus::Queued { ever_sent: true })
        }).count();
        let remaining_budget = max_unacked_ever_sent.get().saturating_sub(total_ever_sent);
        let (mut selected, mut out) = (HashSet::new(), ReadyPushCandidates::default());
        for entry in self.iter_topo() {
            let OutboxStatus::Queued { ever_sent } = entry.status else { continue };
            let parents_ready = self.parents_of(entry.command_id).iter().all(|&(pid, _)| {
                self.get_by_cmd(pid).is_none_or(|p| {
                    matches!(p.status, OutboxStatus::InFlight { .. }) || selected.contains(&pid)
                })
            });
            if !parents_ready { continue; }
            if entry.ever_sent || ever_sent {
                selected.insert(entry.command_id);
                out.b_sent.push(entry.clone());
            } else if out.b_new.len() < remaining_budget {
                selected.insert(entry.command_id);
                out.b_new.push(entry.clone());
            }
        }
        out
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum NsEntity { Book(BookId), Group(GroupId), Tag(TagId) }

#[derive(Clone, Copy, PartialEq, Eq)]
enum NsParent { Book(Option<GroupId>), Group(Option<GroupId>), Tag(Option<TagId>) }

enum NsOp<'a> {
    Create(NsEntity, NsParent, &'a str),
    Rename(NsEntity, &'a str),
    Move(NsEntity, NsParent),
    Delete(NsEntity),
}

type StemSlot = (NsEntity, Option<NsParent>, String);

struct NodeTrack {
    slots: Vec<StemSlot>,
    prior_parent: Option<NsParent>,
}

#[derive(Debug, Default)]
pub(crate) struct BaseNamespaceCatalog {
    pub(crate) books: HashMap<BookId, (Option<GroupId>, BookTitle)>,
    pub(crate) groups: HashMap<GroupId, (Option<GroupId>, GroupName)>,
    pub(crate) tags: HashMap<TagId, (Option<TagId>, TagName)>,
    pub(crate) base_tag_subtags: HashMap<TagId, Vec<TagId>>,
}

struct NsTracker {
    parent: HashMap<NsEntity, NsParent>,
    stem: HashMap<NsEntity, String>,
}

impl NsTracker {
    fn from_context(ctx: &DepExtractionContext, base_catalog: &BaseNamespaceCatalog) -> Self {
        let mut parent = HashMap::new();
        let mut stem = HashMap::new();
        for (&g, bs) in &ctx.base_group_member_books {
            for &b in bs { parent.insert(NsEntity::Book(b), NsParent::Book(Some(g))); }
        }
        for (&g, cs) in &ctx.base_group_member_subgroups {
            for &c in cs { parent.insert(NsEntity::Group(c), NsParent::Group(Some(g))); }
        }
        for (&t, cs) in &base_catalog.base_tag_subtags {
            for &c in cs { parent.insert(NsEntity::Tag(c), NsParent::Tag(Some(t))); }
        }
        for (&bid, (gid, title)) in &base_catalog.books {
            parent.insert(NsEntity::Book(bid), NsParent::Book(*gid));
            stem.insert(
                NsEntity::Book(bid),
                CanonicalStem::parse_from_name(title.as_str()).base().to_owned(),
            );
        }
        for (&gid, (pid, name)) in &base_catalog.groups {
            parent.insert(NsEntity::Group(gid), NsParent::Group(*pid));
            stem.insert(
                NsEntity::Group(gid),
                CanonicalStem::parse_from_name(name.as_str()).base().to_owned(),
            );
        }
        for (&tid, (pid, name)) in &base_catalog.tags {
            parent.insert(NsEntity::Tag(tid), NsParent::Tag(*pid));
            stem.insert(
                NsEntity::Tag(tid),
                CanonicalStem::parse_from_name(name.as_str()).base().to_owned(),
            );
        }
        Self { parent, stem }
    }

    fn record(&mut self, cmd: &LibraryCommand) -> NodeTrack {
        let base = |n: &str| CanonicalStem::parse_from_name(n).base().to_owned();
        match ns_op(cmd) {
            Some(NsOp::Create(id, p, name)) => {
                let s = base(name);
                self.parent.insert(id, p);
                self.stem.insert(id, s.clone());
                NodeTrack { slots: vec![(id, Some(p), s)], prior_parent: None }
            }
            Some(NsOp::Rename(id, name)) => {
                let (s, p) = (base(name), self.parent.get(&id).copied());
                let mut slots = Vec::with_capacity(2);
                if let Some(old) = self.stem.insert(id, s.clone()) && old != s { slots.push((id, p, old)); }
                slots.push((id, p, s));
                NodeTrack { slots, prior_parent: None }
            }
            Some(NsOp::Move(id, next)) => {
                let prev = self.parent.insert(id, next);
                let mut slots = Vec::with_capacity(2);
                if let Some(s) = self.stem.get(&id).cloned() {
                    if let Some(old_p) = prev && old_p != next { slots.push((id, Some(old_p), s.clone())); }
                    slots.push((id, Some(next), s));
                }
                NodeTrack { slots, prior_parent: prev }
            }
            Some(NsOp::Delete(id)) => {
                let prev = self.parent.remove(&id);
                let slots = self.stem.remove(&id).map_or_else(Vec::new, |s| vec![(id, prev, s)]);
                NodeTrack { slots, prior_parent: prev }
            }
            None => NodeTrack { slots: Vec::new(), prior_parent: None },
        }
    }

    fn landing_slot(&self, cmd: &LibraryCommand) -> Option<StemSlot> {
        let base = |n: &str| CanonicalStem::parse_from_name(n).base().to_owned();
        match ns_op(cmd)? {
            NsOp::Create(id, p, name) => Some((id, Some(p), base(name))),
            NsOp::Rename(id, name) => Some((id, self.parent.get(&id).copied(), base(name))),
            NsOp::Move(id, p) => self.stem.get(&id).cloned().map(|s| (id, Some(p), s)),
            NsOp::Delete(_) => None,
        }
    }
}

fn ns_op(cmd: &LibraryCommand) -> Option<NsOp<'_>> {
    use LibraryCommand as C;
    Some(match cmd {
        C::AddBook { book_id, title, group_id, .. } => NsOp::Create(NsEntity::Book(*book_id), NsParent::Book(*group_id), title.as_str()),
        C::SetBookTitle { book_id, title } => NsOp::Rename(NsEntity::Book(*book_id), title.as_str()),
        C::MoveBook { book_id, group_id } => NsOp::Move(NsEntity::Book(*book_id), NsParent::Book(*group_id)),
        C::DeleteBook { book_id } => NsOp::Delete(NsEntity::Book(*book_id)),
        C::CreateGroup { group_id, name, parent_id } => NsOp::Create(NsEntity::Group(*group_id), NsParent::Group(*parent_id), name.as_str()),
        C::RenameGroup { group_id, name } => NsOp::Rename(NsEntity::Group(*group_id), name.as_str()),
        C::MoveGroup { group_id, parent_id } => NsOp::Move(NsEntity::Group(*group_id), NsParent::Group(*parent_id)),
        C::DeleteGroup { group_id } => NsOp::Delete(NsEntity::Group(*group_id)),
        C::CreateTag { tag_id, name, parent_id, .. } => NsOp::Create(NsEntity::Tag(*tag_id), NsParent::Tag(*parent_id), name.as_str()),
        C::RenameTag { tag_id, name } => NsOp::Rename(NsEntity::Tag(*tag_id), name.as_str()),
        C::MoveTag { tag_id, parent_id } => NsOp::Move(NsEntity::Tag(*tag_id), NsParent::Tag(*parent_id)),
        C::DeleteTag { tag_id } => NsOp::Delete(NsEntity::Tag(*tag_id)),
        _ => return None,
    })
}

fn stem_conflicts(a: &StemSlot, b: &StemSlot) -> bool {
    a.2 == b.2
        && discriminant(&a.0) == discriminant(&b.0)
        && a.0 != b.0
        && !matches!((a.1, b.1), (Some(x), Some(y)) if x != y)
}

fn existing_book_ref(cmd: &LibraryCommand) -> Option<BookId> {
    use LibraryCommand as C;
    match cmd {
        C::SetBookTitle { book_id, .. } | C::SetBookMetadata { book_id, .. }
        | C::ArchiveBook { book_id, .. } | C::MoveBook { book_id, .. }
        | C::DeleteBook { book_id } | C::AttachBookTag { book_id, .. }
        | C::DetachBookTag { book_id, .. } | C::AddBookmark { book_id, .. }
        | C::AddBookSpan { book_id, .. } | C::UpdateBookmarkLabel { book_id, .. }
        | C::DeleteBookmark { book_id, .. } | C::RestyleBookSpan { book_id, .. }
        | C::DeleteBookSpan { book_id, .. } => Some(*book_id),
        _ => None,
    }
}

fn classify_dependency(
    prev: &OutboxEntryMeta,
    track: &NodeTrack,
    cmd: &LibraryCommand,
    landing: Option<&StemSlot>,
    ctx: &DepExtractionContext,
    base_tag_subtags: &HashMap<TagId, Vec<TagId>>,
) -> Option<DepKind> {
    use LibraryCommand as C;
    let prev_cmd = &prev.envelope.command;
    let base_book = |g: &GroupId, b: &BookId| ctx.base_group_member_books.get(g).is_some_and(|bs| bs.contains(b));
    let base_sub = |g: &GroupId, c: &GroupId| ctx.base_group_member_subgroups.get(g).is_some_and(|cs| cs.contains(c));
    let base_subtag = |t: &TagId, c: &TagId| base_tag_subtags.get(t).is_some_and(|cs| cs.contains(c));

    if matches!(cmd, C::DeleteGroup { .. } | C::DeleteTag { .. } | C::DeleteBook { .. })
        && ctx.same_tx_fanout_cmd_ids.contains(&prev.command_id)
    {
        return Some(DepKind::HardPrecondition);
    }
    if let C::AddBook { book_id: pb, .. } = prev_cmd && existing_book_ref(cmd) == Some(*pb) {
        return Some(DepKind::HardPrecondition);
    }
    if match (cmd, prev_cmd) {
        (
            C::AddBook { group_id: Some(g), .. } | C::MoveBook { group_id: Some(g), .. }
            | C::CreateGroup { parent_id: Some(g), .. } | C::RenameGroup { group_id: g, .. }
            | C::ArchiveGroup { group_id: g, .. } | C::DeleteGroup { group_id: g },
            C::CreateGroup { group_id: pg, .. },
        ) => pg == g,
        (C::MoveGroup { group_id: g, parent_id }, C::CreateGroup { group_id: pg, .. }) => pg == g || *parent_id == Some(*pg),
        (C::DeleteGroup { group_id: g }, C::MoveBook { book_id: b, .. } | C::DeleteBook { book_id: b }) => base_book(g, b),
        (C::DeleteGroup { group_id: g }, C::MoveGroup { group_id: c, .. } | C::DeleteGroup { group_id: c }) => c != g && base_sub(g, c),
        (C::UpdateBookmarkLabel { bookmark_id: bm, .. } | C::DeleteBookmark { bookmark_id: bm, .. }, C::AddBookmark { bookmark_id: pbm, .. }) => pbm == bm,
        (C::RestyleBookSpan { span_id: sp, .. } | C::DeleteBookSpan { span_id: sp, .. }, C::AddBookSpan { span_id: psp, .. }) => psp == sp,
        (
            C::CreateTag { parent_id: Some(t), .. } | C::RenameTag { tag_id: t, .. }
            | C::RecolorTag { tag_id: t, .. } | C::DeleteTag { tag_id: t }
            | C::AttachBookTag { tag_id: t, .. } | C::DetachBookTag { tag_id: t, .. },
            C::CreateTag { tag_id: pt, .. },
        ) => pt == t,
        (C::MoveTag { tag_id: t, parent_id }, C::CreateTag { tag_id: pt, .. }) => pt == t || *parent_id == Some(*pt),
        (C::DeleteTag { tag_id: t }, C::MoveTag { tag_id: c, .. } | C::DeleteTag { tag_id: c }) => c != t && base_subtag(t, c),
        _ => false,
    } {
        return Some(DepKind::HardPrecondition);
    }

    if let Some(target) = landing && track.slots.iter().any(|slot| stem_conflicts(target, slot)) {
        return Some(DepKind::OrderingBarrier);
    }
    if let C::DeleteBook { book_id: pb } = prev_cmd && existing_book_ref(cmd) == Some(*pb) {
        return Some(DepKind::OrderingBarrier);
    }
    match (cmd, prev_cmd) {
        (
            C::AddBook { group_id: Some(g), .. } | C::MoveBook { group_id: Some(g), .. }
            | C::CreateGroup { parent_id: Some(g), .. },
            C::MoveGroup { group_id: pg, .. } | C::DeleteGroup { group_id: pg },
        ) => pg == g,
        (C::MoveGroup { group_id: g, parent_id }, C::MoveGroup { group_id: pg, .. } | C::DeleteGroup { group_id: pg }) => {
            pg == g || *parent_id == Some(*pg)
        }
        (C::RenameGroup { group_id: g, .. } | C::ArchiveGroup { group_id: g, .. }, C::DeleteGroup { group_id: pg }) => pg == g,
        (C::CreateTag { parent_id: Some(t), .. }, C::MoveTag { tag_id: pt, .. } | C::DeleteTag { tag_id: pt }) => pt == t,
        (C::MoveTag { tag_id: t, parent_id }, C::MoveTag { tag_id: pt, .. } | C::DeleteTag { tag_id: pt }) => {
            pt == t || *parent_id == Some(*pt)
        }
        (
            C::RenameTag { tag_id: t, .. } | C::RecolorTag { tag_id: t, .. }
            | C::AttachBookTag { tag_id: t, .. } | C::DetachBookTag { tag_id: t, .. },
            C::DeleteTag { tag_id: pt },
        ) => pt == t,
        (C::DeleteGroup { group_id: g }, C::MoveGroup { group_id: pg, parent_id }) => {
            pg == g || ((*parent_id == Some(*g) || track.prior_parent == Some(NsParent::Group(Some(*g)))) && !base_sub(g, pg))
        }
        (C::DeleteGroup { group_id: g }, C::DeleteGroup { group_id: pg }) => {
            pg == g || (track.prior_parent == Some(NsParent::Group(Some(*g))) && !base_sub(g, pg))
        }
        (C::DeleteGroup { group_id: g }, C::CreateGroup { group_id: pg, parent_id: Some(p), .. }) => pg != g && p == g && !base_sub(g, pg),
        (C::DeleteGroup { group_id: g }, C::AddBook { book_id: b, group_id: Some(p), .. }) => p == g && !base_book(g, b),
        (C::DeleteGroup { group_id: g }, C::MoveBook { book_id: b, group_id }) => {
            (*group_id == Some(*g) || track.prior_parent == Some(NsParent::Book(Some(*g)))) && !base_book(g, b)
        }
        (C::DeleteGroup { group_id: g }, C::DeleteBook { book_id: b }) => {
            track.prior_parent == Some(NsParent::Book(Some(*g))) && !base_book(g, b)
        }
        (C::DeleteTag { tag_id: t }, C::MoveTag { tag_id: pt, parent_id }) => {
            pt == t || ((*parent_id == Some(*t) || track.prior_parent == Some(NsParent::Tag(Some(*t)))) && !base_subtag(t, pt))
        }
        (C::DeleteTag { tag_id: t }, C::DeleteTag { tag_id: pt }) => {
            pt == t || (track.prior_parent == Some(NsParent::Tag(Some(*t))) && !base_subtag(t, pt))
        }
        (C::DeleteTag { tag_id: t }, C::CreateTag { tag_id: pt, parent_id: Some(p), .. }) => pt != t && p == t,
        (C::DeleteTag { tag_id: t }, C::AttachBookTag { tag_id: pt, .. } | C::DetachBookTag { tag_id: pt, .. }) => pt == t,
        _ => false,
    }
    .then_some(DepKind::OrderingBarrier)
}
