use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use shiro_domain::{ArchiveState, BookId, BookSnapshot, BookTitle, BookType, CommandId, ContentHash, FileSize, GroupId, GroupSnapshot, NonEmptyVec, TagId};
use shiro_protocol::{LibraryCommand, TimelineCursor, ValidatedRuntimeConfig};
use shiro_sync_kernel::{AdjudicationOutcome, CasLookup, DomainSliceSnapshot, Footprint, HlcDelta, SliceMutation, StateSliceId, StateTransitionEffect, Tombstone, TombstoneDelta, apply_command, compute_footprint};
use crate::{
    ClientEngineError, cas::LocalCasRegistry, dag::{FlatCausalDag, OutboxEdge, OutboxEntryMeta},
    db::{BaseReadView, BaseSyncMetaState, ClientSliceBundle, LocalWriteTx, PersistedConflictInboxEntry, PersistedOutboxDep, PersistedOutboxRow, WorkWriteView, views_four_phase_exec::ScopedWorkRemovals, write_db::SyncWriteTx},
    eviction::{BookEvictionNotice, BookEvictionReason},
    rebase::scoped_rebase::{InMemoryTopologyView, InboundServerDelta, RebaseOutcome, RebasePath},
};

trait WorkReplayTx<'db> { fn base_read(&mut self) -> BaseReadView<'_, 'db>; fn work_write(&mut self) -> WorkWriteView<'_, 'db>; }
impl<'db> WorkReplayTx<'db> for LocalWriteTx<'db> { fn base_read(&mut self) -> BaseReadView<'_, 'db> { LocalWriteTx::base_read(self) } fn work_write(&mut self) -> WorkWriteView<'_, 'db> { LocalWriteTx::work_write(self) } }
impl<'db> WorkReplayTx<'db> for SyncWriteTx<'db> { fn base_read(&mut self) -> BaseReadView<'_, 'db> { SyncWriteTx::base_read(self) } fn work_write(&mut self) -> WorkWriteView<'_, 'db> { SyncWriteTx::work_write(self) } }

struct LocalAdmittedCasOverlay<'a> {
    base: &'a LocalCasRegistry,
    admitted: HashMap<ContentHash, (BookType, FileSize)>,
}

impl CasLookup for LocalAdmittedCasOverlay<'_> {
    fn lookup(&self, hash: ContentHash) -> Option<(BookType, FileSize)> {
        self.base.lookup(hash).or_else(|| self.admitted.get(&hash).copied())
    }
}

pub(crate) async fn build_topology_from_base(base: &mut BaseReadView<'_, '_>, _cfg: &ValidatedRuntimeConfig) -> Result<InMemoryTopologyView, ClientEngineError> {
    let (dir, pairs) = (base.load_base_book_directory().await?, base.load_base_book_tag_pairs().await?);
    Ok(topology_from_pairs(dir, &pairs))
}
pub(crate) async fn build_topology_from_work(work: &mut WorkWriteView<'_, '_>, _cfg: &ValidatedRuntimeConfig) -> Result<InMemoryTopologyView, ClientEngineError> {
    let (dir, pairs) = (work.load_work_book_directory().await?, work.load_work_book_tag_pairs().await?);
    Ok(topology_from_pairs(dir, &pairs))
}
fn topology_from_pairs(book_directory: BTreeMap<BookId, (Option<GroupId>, BookTitle)>, pairs: &[(BookId, TagId)]) -> InMemoryTopologyView {
    let mut books_by_tag: HashMap<TagId, Vec<BookId>> = HashMap::new();
    for &(bid, tid) in pairs { if book_directory.contains_key(&bid) { books_by_tag.entry(tid).or_default().push(bid); } }
    InMemoryTopologyView { book_directory, books_by_tag }
}
pub(crate) async fn replay_outbox_onto_work_local(tx: &mut LocalWriteTx<'_>, cas: &LocalCasRegistry, cfg: &ValidatedRuntimeConfig, seed: Footprint) -> Result<RebaseOutcome, ClientEngineError> {
    replay_outbox_onto_work_inner(tx, cas, cfg, seed).await
}
pub(crate) async fn replay_outbox_onto_work_sync(tx: &mut SyncWriteTx<'_>, cas: &LocalCasRegistry, cfg: &ValidatedRuntimeConfig, seed: Footprint) -> Result<RebaseOutcome, ClientEngineError> {
    replay_outbox_onto_work_inner(tx, cas, cfg, seed).await
}
async fn load_outbox(work: &mut WorkWriteView<'_, '_>) -> Result<(Vec<PersistedOutboxRow>, Vec<PersistedOutboxDep>), ClientEngineError> {
    let mut rows = work.load_all_outbox_rows().await?; rows.sort_by_key(|r| r.local_seq); Ok((rows, work.load_all_outbox_deps().await?))
}

pub(crate) async fn execute_remote_delta_rebase_impl(
    tx: &mut SyncWriteTx<'_>, cas: &LocalCasRegistry, cfg: &ValidatedRuntimeConfig, delta: &InboundServerDelta,
) -> Result<RebaseOutcome, ClientEngineError> {
    let (prev_meta, (rows, deps), base_topo) = (tx.base_read().load_sync_meta().await?, load_outbox(&mut tx.work_write()).await?, build_topology_from_base(&mut tx.base_read(), cfg).await?);
    let mut delta_fp = compute_footprint(&delta.envelope.command, &base_topo);
    let (mut base_snap, base_hlc, base_tomb) = tx.base_read().load_base_slice(&delta_fp, cfg).await?;
    base_snap.book_directory = base_topo.book_directory.clone();
    if let Some(eff) = delta_eff(apply_command(&base_snap, &base_hlc, &base_tomb, cas, &delta.envelope))? { tx.base_write().apply_base_slice_mutation_four_phase(&base_snap, &eff, cfg).await?; }
    let new_hlc = prev_meta.base_max_hlc.max(delta.envelope.hlc);
    tx.base_write().update_sync_meta(&BaseSyncMetaState { server_id: prev_meta.server_id, cursor: TimelineCursor::At { server_seq: delta.server_seq, event_id: delta.event_id, chain_hash: delta.chain_hash }, base_max_hlc: new_hlc }).await?;
    let mut sync_st = tx.work_write().load_sync_state().await?;
    if new_hlc > sync_st.hlc_watermark { sync_st.hlc_watermark = new_hlc; tx.work_write().save_sync_state(&sync_st).await?; }
    if let Some(head) = rows.first() && head.command_id == delta.event_id && head.envelope == delta.envelope {
        persist_outbox_removals(&mut tx.work_write(), &rows, &deps, &BTreeSet::from([head.command_id]), cfg).await?;
        return Ok(RebaseOutcome { path_taken: RebasePath::AckShortCircuit, evicted_to_inbox: Vec::new(), affected_footprint: Footprint::default(), eviction_notice: None });
    }
    let work_topo = if rows.is_empty() { base_topo.clone() } else { build_topology_from_work(&mut tx.work_write(), cfg).await? };
    let ack_ids: BTreeSet<CommandId> = rows.iter().filter(|r| r.command_id == delta.event_id || r.command_id == delta.envelope.command_id).map(|r| r.command_id).collect();
    if !ack_ids.is_empty() {
        for r in rows.iter().filter(|r| ack_ids.contains(&r.command_id)) { delta_fp.slices.extend(compute_footprint(&r.envelope.command, &base_topo).slices); delta_fp.slices.extend(compute_footprint(&r.envelope.command, &work_topo).slices); }
        persist_outbox_removals(&mut tx.work_write(), &rows, &deps, &ack_ids, cfg).await?;
        return replay_outbox_onto_work_sync(tx, cas, cfg, delta_fp).await;
    }
    if rows.iter().all(|r| delta_fp.slices.is_disjoint(&compute_footprint(&r.envelope.command, &base_topo).slices) && delta_fp.slices.is_disjoint(&compute_footprint(&r.envelope.command, &work_topo).slices)) {
        let (mut wb, wh, wt) = tx.work_write().load_work_slice(&delta_fp, cfg).await?;
        wb.book_directory = work_topo.book_directory.clone();
        let eviction_notice = if let Some(eff) = delta_eff(apply_command(&wb, &wh, &wt, cas, &delta.envelope))? {
            let (mut wa, mut wa_topo) = (wb.clone(), work_topo.clone());
            if let Some(m) = &eff.slice_delta { wa.apply_mutation(m); apply_mut_topo(&mut wa_topo, m); }
            tx.work_write().apply_work_slice_mutation_four_phase(&wb, &eff, cfg).await?;
            detect_eviction_notice(&wb, &wa, &work_topo, &wa_topo)
        } else { None };
        return Ok(RebaseOutcome { path_taken: RebasePath::DisjointPassThrough, evicted_to_inbox: Vec::new(), affected_footprint: delta_fp, eviction_notice });
    }
    replay_outbox_onto_work_sync(tx, cas, cfg, delta_fp).await
}

async fn replay_outbox_onto_work_inner<'db, T: WorkReplayTx<'db>>(
    tx: &mut T, cas: &LocalCasRegistry, cfg: &ValidatedRuntimeConfig, mut scope: Footprint,
) -> Result<RebaseOutcome, ClientEngineError> {
    let (rows, deps) = load_outbox(&mut tx.work_write()).await?;
    let (dag, base_topo, work_topo) = (build_dag(&rows, &deps), build_topology_from_base(&mut tx.base_read(), cfg).await?, build_topology_from_work(&mut tx.work_write(), cfg).await?);
    let mut admitted = HashMap::new();
    for row in &rows {
        if let LibraryCommand::AddBook { file_hash, book_type, file_size, .. } = &row.envelope.command {
            admitted.insert(*file_hash, (*book_type, *file_size));
        }
    }
    let replay_cas = LocalAdmittedCasOverlay { base: cas, admitted };
    let mut sel = HashSet::new();
    expand_closure(&dag, &base_topo, &work_topo, &mut scope, &mut sel);
    let (cur, cur_topo, evicted, evicted_order, inbox_new) = loop {
        let (mut snap, mut hlc, mut tomb) = tx.base_read().load_base_slice(&scope, cfg).await?;
        snap.book_directory = base_topo.book_directory.clone();
        let (mut cur_topo, mut evicted, mut ev_order, mut inbox, mut expanded) = (base_topo.clone(), BTreeSet::new(), Vec::new(), Vec::new(), false);
        for meta in dag.iter_topo().filter(|m| sel.contains(&m.command_id)) {
            if evicted.contains(&meta.command_id) { continue; }
            let dyn_fp = compute_footprint(&meta.envelope.command, &cur_topo);
            if !dyn_fp.slices.is_subset(&scope.slices) {
                scope.slices.extend(dyn_fp.slices); expand_closure(&dag, &base_topo, &work_topo, &mut scope, &mut sel); expanded = true; break;
            }
            match apply_command(&snap, &hlc, &tomb, &replay_cas, &meta.envelope) {
                AdjudicationOutcome::OrthogonalMerge(eff) | AdjudicationOutcome::SemanticReconciliation { effect: Some(eff), .. } => {
                    if let Some(m) = &eff.slice_delta { snap.apply_mutation(m); apply_mut_topo(&mut cur_topo, m); }
                    hlc.apply_delta(&eff.hlc_delta); tomb.apply_delta(&eff.tombstone_delta);
                }
                AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => {}
                AdjudicationOutcome::HardRejection(rej) => for eid in dag.plan_hard_precondition_eviction(&[meta.command_id]).evicted_cmd_ids {
                    if evicted.insert(eid) { ev_order.push(eid); if let Some(ev) = dag.get_by_cmd(eid) { inbox.push(PersistedConflictInboxEntry { command_id: eid, error_code: rej.catalog_code(), envelope: ev.envelope.clone(), detected_at: ev.envelope.occurred_at }); } }
                },
            }
        }
        if !expanded { break ((snap, hlc, tomb), cur_topo, evicted, ev_order, inbox); }
    };
    if !evicted.is_empty() { persist_outbox_removals(&mut tx.work_write(), &rows, &deps, &evicted, cfg).await?; tx.work_write().upsert_conflict_inbox_entries(&inbox_new).await?; }
    let wb = tx.work_write().load_work_slice(&scope, cfg).await?;
    let eviction_notice = detect_eviction_notice(&wb.0, &cur.0, &work_topo, &cur_topo);
    let (diff, removals) = build_diff_effect(&scope, &wb, &cur);
    if diff.slice_delta.is_some()
        || diff.hlc_delta != HlcDelta::default()
        || diff.tombstone_delta != TombstoneDelta::default()
    {
        tx.work_write().apply_work_slice_mutation_four_phase(&wb.0, &diff, cfg).await?;
    }
    if !removals.is_empty() {
        tx.work_write().apply_work_scoped_removals(&removals, cfg).await?;
    }
    Ok(RebaseOutcome { path_taken: RebasePath::CollidingScopedReplay, evicted_to_inbox: evicted_order, affected_footprint: scope, eviction_notice })
}

fn delta_eff(out: AdjudicationOutcome) -> Result<Option<StateTransitionEffect>, ClientEngineError> {
    match out {
        AdjudicationOutcome::OrthogonalMerge(e) | AdjudicationOutcome::SemanticReconciliation { effect: Some(e), .. } => Ok(Some(e)),
        AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => Ok(None),
        AdjudicationOutcome::HardRejection(r) => Err(ClientEngineError::RemoteProtocol { code: r.catalog_code() }),
    }
}
fn build_dag(rows: &[PersistedOutboxRow], deps: &[PersistedOutboxDep]) -> FlatCausalDag {
    FlatCausalDag::from_persisted(
        rows.iter().map(|r| OutboxEntryMeta { command_id: r.command_id, local_seq: r.local_seq, status: r.status.clone(), ever_sent: r.ever_sent, hlc: r.hlc, occurred_at: r.envelope.occurred_at, envelope: r.envelope.clone() }),
        deps.iter().map(|d| OutboxEdge { parent_cmd_id: d.parent_cmd_id, child_cmd_id: d.child_cmd_id, dep_kind: d.dep_kind }),
    )
}
fn expand_closure(dag: &FlatCausalDag, bt: &InMemoryTopologyView, wt: &InMemoryTopologyView, scope: &mut Footprint, sel: &mut HashSet<CommandId>) {
    let fps: HashMap<CommandId, BTreeSet<StateSliceId>> = dag.iter_topo().map(|e| { let mut s = compute_footprint(&e.envelope.command, bt).slices; s.extend(compute_footprint(&e.envelope.command, wt).slices); (e.command_id, s) }).collect();
    loop {
        let mut changed = false;
        for cid in dag.iter_topo().map(|e| e.command_id) {
            if !sel.contains(&cid) && (fps.get(&cid).is_some_and(|s| !scope.slices.is_disjoint(s)) || dag.parents_of(cid).iter().any(|(p, _)| sel.contains(p)) || dag.children_of(cid).iter().any(|(c, _)| sel.contains(c))) {
                sel.insert(cid); if let Some(s) = fps.get(&cid) { scope.slices.extend(s.iter().copied()); } changed = true;
            }
        }
        if !changed { break; }
    }
}
fn apply_mut_topo(topo: &mut InMemoryTopologyView, m: &SliceMutation) {
    for b in &m.upsert_books { topo.book_directory.insert(b.id, (b.group_id, b.title.clone())); }
    for (id, t) in &m.rename_books_title_only { if let Some((_, cur)) = topo.book_directory.get_mut(id) { *cur = t.clone(); } }
    for id in &m.delete_books { topo.book_directory.remove(id); for v in topo.books_by_tag.values_mut() { v.retain(|b| b != id); } }
    for tid in &m.delete_tags { topo.books_by_tag.remove(tid); }
    for bt in &m.upsert_book_tags { topo.books_by_tag.entry(bt.tag_id).or_default().push(bt.book_id); }
    for (bid, tid) in &m.delete_book_tags { if let Some(v) = topo.books_by_tag.get_mut(tid) { v.retain(|b| b != bid); } }
}
async fn persist_outbox_removals(work: &mut WorkWriteView<'_, '_>, rows: &[PersistedOutboxRow], deps: &[PersistedOutboxDep], rem: &BTreeSet<CommandId>, cfg: &ValidatedRuntimeConfig) -> Result<(), ClientEngineError> {
    work.delete_outbox_rows_chunked(&rem.iter().copied().collect::<Vec<_>>(), cfg).await?;
    let (mut kept_rows, mut kept_deps) = (Vec::new(), Vec::new());
    for row in rows.iter().filter(|r| !rem.contains(&r.command_id)) {
        let (mut touched, mut cdeps) = (false, Vec::new());
        for &d in deps.iter().filter(|d| d.child_cmd_id == row.command_id) { if rem.contains(&d.parent_cmd_id) { touched = true; } else { cdeps.push(d); } }
        if touched { work.replace_outbox_deps(row.command_id, &cdeps).await?; }
        kept_deps.extend(cdeps); kept_rows.push(row.clone());
    }
    let mut dag = build_dag(&kept_rows, &kept_deps);
    let _unlocked = dag.recompute_readiness_fixpoint();
    for row in &kept_rows { if let Some(meta) = dag.get_by_cmd(row.command_id) && meta.status != row.status { let mut u = row.clone(); u.status = meta.status.clone(); work.upsert_outbox_row(&u).await?; } }
    Ok(())
}
fn build_diff_effect(
    scope: &Footprint,
    (b, b_hlc, b_ts): &ClientSliceBundle,
    (a, a_hlc, a_ts): &ClientSliceBundle,
) -> (StateTransitionEffect, ScopedWorkRemovals) {
    let mut m = SliceMutation::default();
    let (del_b, del_t): (BTreeSet<BookId>, BTreeSet<TagId>) = (
        b.books.keys().copied().filter(|id| !a.books.contains_key(id)).collect(),
        b.tags.keys().copied().filter(|id| !a.tags.contains_key(id)).collect(),
    );
    m.delete_books.extend(del_b.iter().copied());
    for (&id, ab) in &a.books {
        match b.books.get(&id) {
            Some(bb) if bb == ab => {}
            Some(bb)
                if bb.title != ab.title && {
                    let mut c = bb.clone();
                    c.title = ab.title.clone();
                    c == *ab
                } =>
            {
                m.rename_books_title_only.push((id, ab.title.clone()));
            }
            _ => m.upsert_books.push(ab.clone()),
        }
    }
    if scope.slices.contains(&StateSliceId::GroupTree) {
        for (&id, (_, target_title)) in &a.book_directory {
            if !a.books.contains_key(&id)
                && !del_b.contains(&id)
                && b.book_directory.get(&id).is_some_and(|(_, cur_title)| cur_title != target_title)
            {
                m.rename_books_title_only.push((id, target_title.clone()));
            }
        }
    }
    m.upsert_book_metadata.extend(a.book_metadata.iter().filter(|(id, am)| b.book_metadata.get(*id) != Some(*am)).map(|(&id, am)| (id, am.clone())));
    m.delete_groups.extend(b.groups.keys().copied().filter(|id| !a.groups.contains_key(id)));
    m.upsert_groups.extend(a.groups.values().filter(|g| b.groups.get(&g.id) != Some(*g)).cloned());
    m.delete_tags.extend(del_t.iter().copied());
    m.upsert_tags.extend(a.tags.values().filter(|t| b.tags.get(&t.id) != Some(*t)).cloned());
    m.delete_book_tags.extend(b.book_tags.keys().copied().filter(|k| !a.book_tags.contains_key(k) && !del_b.contains(&k.0) && !del_t.contains(&k.1)));
    m.upsert_book_tags.extend(a.book_tags.iter().filter(|(k, v)| b.book_tags.get(*k) != Some(*v)).map(|(_, v)| v.clone()));
    m.delete_bookmarks.extend(b.bookmarks.iter().filter(|(id, bm)| !a.bookmarks.contains_key(*id) && !del_b.contains(&bm.book_id)).map(|(id, _)| *id));
    m.upsert_bookmarks.extend(a.bookmarks.values().filter(|bm| b.bookmarks.get(&bm.id) != Some(*bm)).cloned());
    m.delete_spans.extend(b.spans.iter().filter(|(id, sp)| !a.spans.contains_key(*id) && !del_b.contains(&sp.book_id)).map(|(id, _)| *id));
    m.upsert_spans.extend(a.spans.values().filter(|sp| b.spans.get(&sp.id) != Some(*sp)).cloned());

    let up_hlc = a_hlc
        .iter()
        .filter(|&(&k, &v)| b_hlc.get(k) != Some(v))
        .map(|(&k, &v)| (k, v))
        .collect();
    let mut ts_up: Vec<Tombstone> = a_ts.books.iter().filter(|(id, h)| b_ts.books.get(*id) != Some(*h)).map(|(&book_id, &deleted_hlc)| Tombstone::Book { book_id, deleted_hlc }).collect();
    ts_up.extend(a_ts.rich_groups.iter().filter(|(id, rg)| b_ts.rich_groups.get(*id) != Some(*rg)).map(|(_, rg)| Tombstone::RichGroup(rg.clone())));
    ts_up.extend(a_ts.tags.iter().filter(|(id, tg)| b_ts.tags.get(*id) != Some(*tg)).map(|(_, tg)| Tombstone::Tag(*tg)));
    ts_up.extend(a_ts.annotations.iter().filter(|(k, h)| b_ts.annotations.get(*k) != Some(*h)).map(|(&(book_id, annotation_id), &deleted_hlc)| Tombstone::Annotation { book_id, annotation_id, deleted_hlc }));
    let rem_rg = b_ts.rich_groups.keys().copied().filter(|g| !a_ts.rich_groups.contains_key(g)).collect();

    let removals = ScopedWorkRemovals {
        removed_book_metadata: b
            .book_metadata
            .keys()
            .copied()
            .filter(|id| !a.book_metadata.contains_key(id) && !del_b.contains(id))
            .collect(),
        removed_attr_hlc_keys: b_hlc
            .iter()
            .filter(|&(&k, _)| a_hlc.get(k).is_none())
            .map(|(&k, _)| k)
            .collect(),
        removed_book_tombstones: b_ts
            .books
            .keys()
            .copied()
            .filter(|id| !a_ts.books.contains_key(id))
            .collect(),
        removed_tag_tombstones: b_ts
            .tags
            .keys()
            .copied()
            .filter(|id| !a_ts.tags.contains_key(id))
            .collect(),
        removed_annotation_tombstones: b_ts
            .annotations
            .keys()
            .copied()
            .filter(|k| !a_ts.annotations.contains_key(k))
            .collect(),
    };

    let effect = StateTransitionEffect {
        slice_delta: (m != SliceMutation::default()).then_some(m),
        hlc_delta: HlcDelta { upserted: up_hlc, cleared_scopes: Vec::new() },
        tombstone_delta: TombstoneDelta { upserted: ts_up, removed_rich_groups: rem_rg },
    };
    (effect, removals)
}

pub(crate) fn is_group_eff_archived(gid: GroupId, groups: &BTreeMap<GroupId, GroupSnapshot>) -> bool {
    let (mut cur, mut visited) = (Some(gid), BTreeSet::new());
    while let Some(id) = cur {
        if !visited.insert(id) { break; }
        match groups.get(&id) { Some(g) if matches!(g.archive_state, ArchiveState::Archived { .. }) => return true, Some(g) => cur = g.parent_id, None => break }
    }
    false
}
fn detect_eviction_notice(before: &DomainSliceSnapshot, after: &DomainSliceSnapshot, before_topo: &InMemoryTopologyView, after_topo: &InMemoryTopologyView) -> Option<BookEvictionNotice> {
    if let Ok(book_ids) = NonEmptyVec::try_from_vec(before.books.keys().copied().filter(|id| !after.books.contains_key(id)).collect()) { return Some(BookEvictionNotice { book_ids, reason: BookEvictionReason::Deleted }); }
    let book_arch = |b: &BookSnapshot, gs: &BTreeMap<GroupId, GroupSnapshot>| matches!(b.archive_state, ArchiveState::Archived { .. }) || b.group_id.is_some_and(|g| is_group_eff_archived(g, gs));
    let mut archived: BTreeSet<BookId> = after.books.iter().filter(|(id, ab)| before.books.get(*id).is_some_and(|bb| !book_arch(bb, &before.groups)) && book_arch(ab, &after.groups)).map(|(&id, _)| id).collect();
    for &gid in after.groups.keys().filter(|&&g| !is_group_eff_archived(g, &before.groups) && is_group_eff_archived(g, &after.groups)) {
        archived.extend(after_topo.book_directory.iter().filter(|(bid, (bg, _))| *bg == Some(gid) && !after.books.contains_key(*bid) && before_topo.book_directory.contains_key(*bid)).map(|(&bid, _)| bid));
    }
    let mut it = archived.into_iter(); it.next().map(|first| BookEvictionNotice { book_ids: NonEmptyVec::new(first, it.collect()), reason: BookEvictionReason::EffectivelyArchived })
}
