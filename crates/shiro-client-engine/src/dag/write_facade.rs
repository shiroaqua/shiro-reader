//! Local Write Path A facade (`§1.3.3`, `§1.4.3`, `Rule G-7(1)`, `Rule G-8(1)`, `Rule D-2(1)`).
//!
//! Enforces compile-time write-path isolation (`VETO-2.3`): every entrypoint accepts strictly
//! `&mut LocalWriteTx<'_>` (sequentially re-borrowing `.base_read()` and `.work_write()`), so
//! local writes can never mutate the authoritative `base_*` table family.
//!
//! Before enqueuing or compacting into `pending_outbox` / `outbox_deps`, each command passes the
//! four declarative `Rule D-2(1)` pre-write checks against current `work_*` state:
//! 1. Newly created entity IDs do not collide with live `work_*` rows or `work_tombstones`;
//! 2. Referenced entities are alive and `DeleteGroup` targets an empty group (or uses fan-out);
//! 3. `MoveGroup` / `MoveTag` does not introduce a self-loop or subtree cycle;
//! 4. Names do not start with `RESERVED_TEMP_NAME_PREFIX` or collide under the same parent scope,
//!    and `TagValueRule` constraints hold.
//!
//! Any violation returns `Err(ClientEngineError::PreWriteRejected { .. })` without mutating queues.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::num::NonZeroUsize;
use shiro_domain::{AnnotationId, ArchiveState, BookId, BookSnapshot, BookTitle, CommandId, DeviceId, GroupId, GroupSnapshot, NonEmptyVec, RESERVED_TEMP_NAME_PREFIX, TagId, Timestamp};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{CommandEnvelope, Hlc, LibraryCommand, LocalSeq, OutboxStatus, ValidatedRuntimeConfig};
use shiro_sync_kernel::{AdjudicationOutcome, AttrHlcMap, DomainSliceSnapshot, Footprint, FootprintTopologyLookup, StateSliceId, TombstoneSet, apply_command, compute_footprint};
use crate::{
    ClientEngineError, cas::LocalCasRegistry,
    dag::{AppliedCompactionPlan, CompactionDecision, CompactionLeafClass, DepExtractionContext, DependencyExtractionResult, FlatCausalDag, OutboxEdge, OutboxEntryMeta, causal_dag::BaseNamespaceCatalog, evaluate_unsent_compaction},
    db::{LocalWriteTx, PersistedOutboxDep, PersistedOutboxRow, SyncRuntimeMetaState},
    eviction::{BookEvictionNotice, BookEvictionReason},
    rebase::{scoped_paths::{build_topology_from_base, build_topology_from_work, replay_outbox_onto_work_local}, scoped_rebase::InMemoryTopologyView},
};

struct UnionTopologyView<'a> {
    base: &'a InMemoryTopologyView,
    work: &'a InMemoryTopologyView,
}

impl FootprintTopologyLookup for UnionTopologyView<'_> {
    fn live_books_in_group(&self, group_id: Option<GroupId>) -> Vec<(BookId, BookTitle)> {
        let mut merged: BTreeMap<BookId, BookTitle> = self
            .base
            .live_books_in_group(group_id)
            .into_iter()
            .collect();
        for (id, title) in self.work.live_books_in_group(group_id) {
            merged.insert(id, title);
        }
        merged.into_iter().collect()
    }

    fn book_group_and_title(&self, book_id: BookId) -> Option<(Option<GroupId>, BookTitle)> {
        self.work
            .book_group_and_title(book_id)
            .or_else(|| self.base.book_group_and_title(book_id))
    }

    fn live_book_ids_with_tag(&self, tag_id: TagId) -> Vec<BookId> {
        let mut ids: BTreeSet<BookId> = self
            .base
            .live_book_ids_with_tag(tag_id)
            .into_iter()
            .collect();
        ids.extend(self.work.live_book_ids_with_tag(tag_id));
        ids.into_iter().collect()
    }
}

struct CompactionApplyCtx<'a> {
    cas: &'a LocalCasRegistry,
    cfg: &'a ValidatedRuntimeConfig,
    clock: LocalWriteClockInput,
    rows: &'a [PersistedOutboxRow],
    deps: &'a [PersistedOutboxDep],
    same_tx: &'a [CommandId],
    hlc: Hlc,
}

/// Host-supplied clock and device identity for local Write Path A command submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalWriteClockInput {
    pub local_device_id: DeviceId,
    pub local_now_ms: Timestamp,
}

/// Deterministic outcome committed within a single `LocalWriteTx` transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalWriteOutcome {
    pub committed_envelopes: Vec<CommandEnvelope>,
    pub compacted_cmd_ids: Vec<CommandId>,
    pub affected_footprint: Footprint,
    pub eviction_notice: Option<BookEvictionNotice>,
}

/// Write Path A single-command entrypoint (strictly `&mut LocalWriteTx<'_>` with compile-time
/// zero `base_*` write capability).
pub async fn submit_local_command(
    tx: &mut LocalWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    clock: LocalWriteClockInput,
    command_id: CommandId,
    command: LibraryCommand,
) -> Result<LocalWriteOutcome, ClientEngineError> {
    submit_one(tx, cas, cfg, clock, command_id, command, &[]).await
}

/// Write Path A Single-Tx Fan-out entrypoint (`§1.3.3` / `Rule G-8(1)`), atomically fanning out
/// composite actions such as `DeleteGroup` member evacuation plus group deletion with linked
/// `HardPrecondition` edges inside one `LocalWriteTx`.
pub async fn submit_single_tx_fanout(
    tx: &mut LocalWriteTx<'_>,
    cas: &LocalCasRegistry,
    cfg: &ValidatedRuntimeConfig,
    clock: LocalWriteClockInput,
    commands: Vec<(CommandId, LibraryCommand)>,
) -> Result<LocalWriteOutcome, ClientEngineError> {
    let (mut committed_envelopes, mut compacted_cmd_ids, mut affected_footprint, mut eviction_notice, mut same_tx) =
        (Vec::new(), Vec::new(), Footprint::default(), None, Vec::new());
    for (cmd_id, cmd) in commands {
        let out = submit_one(tx, cas, cfg, clock, cmd_id, cmd, &same_tx).await?;
        same_tx.extend(out.committed_envelopes.iter().map(|e| e.command_id));
        committed_envelopes.extend(out.committed_envelopes); compacted_cmd_ids.extend(out.compacted_cmd_ids);
        affected_footprint.slices.extend(out.affected_footprint.slices);
        eviction_notice = merge_eviction_notice(eviction_notice, out.eviction_notice);
    }
    Ok(LocalWriteOutcome { committed_envelopes, compacted_cmd_ids, affected_footprint, eviction_notice })
}

async fn submit_one(
    tx: &mut LocalWriteTx<'_>, cas: &LocalCasRegistry, cfg: &ValidatedRuntimeConfig,
    clock: LocalWriteClockInput, command_id: CommandId, command: LibraryCommand, same_tx: &[CommandId],
) -> Result<LocalWriteOutcome, ClientEngineError> {
    let (mut sync_meta, rows, deps, work_topo) = {
        let mut w = tx.work_write();
        (w.load_sync_state().await?, w.load_all_outbox_rows().await?, w.load_all_outbox_deps().await?, build_topology_from_work(&mut w, cfg).await?)
    };
    let dag = FlatCausalDag::from_persisted(
        rows.iter().map(|r| OutboxEntryMeta { command_id: r.command_id, local_seq: r.local_seq, status: r.status.clone(), ever_sent: r.ever_sent, hlc: r.hlc, occurred_at: r.envelope.occurred_at, envelope: r.envelope.clone() }),
        deps.iter().map(|d| OutboxEdge { parent_cmd_id: d.parent_cmd_id, child_cmd_id: d.child_cmd_id, dep_kind: d.dep_kind }),
    );
    if dag.get_by_cmd(command_id).is_some() { return Err(pre_write_err(ErrorCode::EntityAlreadyExists, format!("command {command_id:?} already queued"))); }
    let cmd_fp = compute_footprint(&command, &work_topo);
    let (mut work_snap, work_hlc, work_tomb) = tx.work_write().load_work_slice(&expand_validation_footprint(&cmd_fp, &command), cfg).await?;
    work_snap.book_directory = work_topo.book_directory.clone();
    let now_raw = clock.local_now_ms.as_millis();
    let hlc = Hlc::tick(Some(sync_meta.hlc_watermark), if now_raw > 0 { now_raw.unsigned_abs() } else { 0 }, clock.local_device_id)?;
    validate_pre_write(&command, (&work_snap, &work_hlc, &work_tomb), &work_topo, cas, command_id, clock.local_now_ms, hlc)?;

    let can_compact = !rows.is_empty()
        && !matches!(
            &command,
            LibraryCommand::AddBook { .. }
                | LibraryCommand::CreateGroup { .. }
                | LibraryCommand::CreateTag { .. }
                | LibraryCommand::AddBookmark { .. }
                | LibraryCommand::AddBookSpan { .. }
        );
    let mut cached_base_dir: Option<BTreeMap<BookId, (Option<GroupId>, BookTitle)>> = None;
    let compaction = if !can_compact || delete_target_exists_in_base(tx, &command, cfg).await? {
        CompactionDecision::FallbackToAppend
    } else {
        let needs_tag_pairs = matches!(&command, LibraryCommand::DeleteTag { .. })
            || rows.iter().any(|r| matches!(r.envelope.command, LibraryCommand::DeleteTag { .. }));
        let base_topo = if needs_tag_pairs {
            build_topology_from_base(&mut tx.base_read(), cfg).await?
        } else {
            let dir = tx.base_read().load_base_book_directory().await?;
            InMemoryTopologyView { book_directory: dir, books_by_tag: HashMap::new() }
        };
        let union_topo = UnionTopologyView { base: &base_topo, work: &work_topo };
        let decision =
            evaluate_unsent_compaction(&dag, command_id, &command, clock.local_now_ms, &union_topo);
        cached_base_dir = Some(base_topo.book_directory);
        decision
    };
    match compaction {
        CompactionDecision::ApplyCompaction(plan) => {
            let ctx = CompactionApplyCtx { cas, cfg, clock, rows: &rows, deps: &deps, same_tx, hlc };
            apply_compaction_plan(tx, &ctx, &mut sync_meta, *plan, cached_base_dir).await
        }
        CompactionDecision::FallbackToAppend => {
            let dep = if rows.is_empty() {
                DependencyExtractionResult {
                    edges: Vec::new(),
                    hard_precondition_ids: Vec::new(),
                    occurred_at_floor: clock.local_now_ms,
                }
            } else {
                let (dep_ctx, base_catalog) =
                    build_dep_context(tx, same_tx, &rows, &command, cached_base_dir).await?;
                dag.extract_dependencies_with_base_catalog(command_id, &command, clock.local_now_ms, &dep_ctx, &base_catalog)
            };
            let env = CommandEnvelope { command_id, precondition_cmd_ids: dep.hard_precondition_ids, occurred_at: dep.occurred_at_floor, hlc, command };
            let eff = match apply_command(&work_snap, &work_hlc, &work_tomb, cas, &env) {
                AdjudicationOutcome::OrthogonalMerge(e) | AdjudicationOutcome::SemanticReconciliation { effect: Some(e), .. } => Some(e),
                AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => None,
                AdjudicationOutcome::HardRejection(rej) => return Err(pre_write_err(rej.catalog_code(), format!("{rej:?}"))),
            };
            let eviction_notice = if let Some(eff) = &eff {
                let (mut after_snap, mut after_topo) = (work_snap.clone(), work_topo.clone());
                if let Some(m) = &eff.slice_delta {
                    after_snap.apply_mutation(m);
                    for b in &m.upsert_books { after_topo.book_directory.insert(b.id, (b.group_id, b.title.clone())); }
                    for id in &m.delete_books { after_topo.book_directory.remove(id); }
                }
                tx.work_write().apply_work_slice_mutation_four_phase(&work_snap, eff, cfg).await?;
                detect_eviction_notice(&work_snap, &after_snap, &work_topo, &after_topo)
            } else { None };
            let status = initial_outbox_status_for_command(&env.command, &dep.edges, &dag, &HashSet::new());
            persist_enqueued_row(tx, &mut sync_meta, &env, status, clock.local_now_ms, &dep.edges).await?;
            Ok(LocalWriteOutcome { committed_envelopes: vec![env], compacted_cmd_ids: Vec::new(), affected_footprint: cmd_fp, eviction_notice })
        }
    }
}

async fn apply_compaction_plan(
    tx: &mut LocalWriteTx<'_>,
    ctx: &CompactionApplyCtx<'_>,
    sync_meta: &mut SyncRuntimeMetaState,
    plan: AppliedCompactionPlan,
    cached_base_dir: Option<BTreeMap<BookId, (Option<GroupId>, BookTitle)>>,
) -> Result<LocalWriteOutcome, ClientEngineError> {
    let dropped: HashSet<CommandId> = plan.dropped_cmd_ids.iter().copied().collect();
    let mut kept_rows = Vec::new();
    let mut kept_deps = Vec::new();
    {
        let mut w = tx.work_write();
        for &cid in &plan.dropped_cmd_ids { w.replace_outbox_deps(cid, &[]).await?; }
        for r in ctx.rows.iter().filter(|r| !dropped.contains(&r.command_id)) {
            let (mut touched, mut kept) = (false, Vec::new());
            for &d in ctx.deps.iter().filter(|d| d.child_cmd_id == r.command_id) {
                if dropped.contains(&d.parent_cmd_id) { touched = true; } else { kept.push(d); }
            }
            if touched { w.replace_outbox_deps(r.command_id, &kept).await?; }
            kept_deps.extend(kept);
            kept_rows.push(r.clone());
        }
        w.delete_outbox_rows_chunked(&plan.dropped_cmd_ids, ctx.cfg).await?;
    }
    let committed_envelopes = if let Some(mut repl) = plan.replacement {
        let reduced_dag = FlatCausalDag::from_persisted(
            kept_rows.iter().map(|r| OutboxEntryMeta {
                command_id: r.command_id, local_seq: r.local_seq, status: r.status.clone(),
                ever_sent: r.ever_sent, hlc: r.hlc, occurred_at: r.envelope.occurred_at, envelope: r.envelope.clone(),
            }),
            kept_deps.iter().map(|d| OutboxEdge {
                parent_cmd_id: d.parent_cmd_id, child_cmd_id: d.child_cmd_id, dep_kind: d.dep_kind,
            }),
        );
        let dep = if kept_rows.is_empty() {
            DependencyExtractionResult {
                edges: Vec::new(),
                hard_precondition_ids: Vec::new(),
                occurred_at_floor: ctx.clock.local_now_ms,
            }
        } else {
            let (dep_ctx, base_catalog) =
                build_dep_context(tx, ctx.same_tx, &kept_rows, &repl.command, cached_base_dir).await?;
            reduced_dag.extract_dependencies_with_base_catalog(
                repl.command_id,
                &repl.command,
                ctx.clock.local_now_ms,
                &dep_ctx,
                &base_catalog,
            )
        };
        repl.precondition_cmd_ids = dep.hard_precondition_ids;
        repl.occurred_at = ctx
            .rows
            .iter()
            .filter(|r| dropped.contains(&r.command_id))
            .fold(dep.occurred_at_floor, |acc, r| acc.max(r.envelope.occurred_at));
        repl.hlc = ctx.hlc.max(repl.hlc);
        let asset_status = (plan.class == CompactionLeafClass::UnsentAddBookAbsorption)
            .then(|| ctx.rows.iter().filter(|r| dropped.contains(&r.command_id)).find_map(|r| match &r.status {
                OutboxStatus::BlockedOnAsset { pending_blobs } => Some(OutboxStatus::BlockedOnAsset { pending_blobs: pending_blobs.clone() }),
                _ => None,
            })).flatten();
        let status = asset_status.unwrap_or_else(|| initial_outbox_status(&dep.edges, &reduced_dag, &HashSet::new()));
        persist_enqueued_row(tx, sync_meta, &repl, status, ctx.clock.local_now_ms, &dep.edges).await?;
        vec![repl]
    } else {
        sync_meta.hlc_watermark = sync_meta.hlc_watermark.max(ctx.hlc);
        tx.work_write().save_sync_state(sync_meta).await?;
        Vec::new()
    };
    let rebase_out = replay_outbox_onto_work_local(tx, ctx.cas, ctx.cfg, plan.seed_footprint.clone()).await?;
    let cancelled_notice = plan.cancelled_book_id.map(|bid| BookEvictionNotice {
        book_ids: NonEmptyVec::singleton(bid),
        reason: BookEvictionReason::UnsentCompacted,
    });
    let eviction_notice = merge_eviction_notice(rebase_out.eviction_notice, cancelled_notice);
    Ok(LocalWriteOutcome {
        committed_envelopes,
        compacted_cmd_ids: plan.dropped_cmd_ids,
        affected_footprint: rebase_out.affected_footprint,
        eviction_notice,
    })
}

async fn persist_enqueued_row(
    tx: &mut LocalWriteTx<'_>, sync_meta: &mut SyncRuntimeMetaState, env: &CommandEnvelope,
    status: OutboxStatus, created_at: Timestamp, edges: &[OutboxEdge],
) -> Result<(), ClientEngineError> {
    let local_seq = sync_meta.next_local_seq;
    sync_meta.next_local_seq = next_seq(local_seq)?;
    sync_meta.hlc_watermark = sync_meta.hlc_watermark.max(env.hlc);
    let row = PersistedOutboxRow { command_id: env.command_id, local_seq, status, ever_sent: false, hlc: env.hlc, created_at, envelope: env.clone() };
    let pdeps: Vec<PersistedOutboxDep> = edges.iter().map(|e| PersistedOutboxDep { parent_cmd_id: e.parent_cmd_id, child_cmd_id: e.child_cmd_id, dep_kind: e.dep_kind }).collect();
    let mut w = tx.work_write();
    w.upsert_outbox_row(&row).await?; w.replace_outbox_deps(env.command_id, &pdeps).await?; w.save_sync_state(sync_meta).await?;
    Ok(())
}

fn validate_pre_write(
    cmd: &LibraryCommand, (snap, hlc_map, tomb): (&DomainSliceSnapshot, &AttrHlcMap, &TombstoneSet),
    topo: &InMemoryTopologyView, cas: &LocalCasRegistry, command_id: CommandId, local_now: Timestamp, hlc: Hlc,
) -> Result<(), ClientEngineError> {
    use LibraryCommand as C;
    // Clause 1: new entity ID uniqueness across live work_* and work_tombstones.
    if match cmd {
        C::AddBook { book_id, .. } => snap.books.contains_key(book_id) || topo.book_directory.contains_key(book_id) || tomb.books.contains_key(book_id),
        C::CreateGroup { group_id, .. } => snap.groups.contains_key(group_id) || tomb.rich_groups.contains_key(group_id),
        C::CreateTag { tag_id, .. } => snap.tags.contains_key(tag_id) || tomb.tags.contains_key(tag_id),
        C::AddBookmark { book_id, bookmark_id, .. } => snap.bookmarks.contains_key(bookmark_id) || tomb.annotations.contains_key(&(*book_id, AnnotationId::Bookmark(*bookmark_id))),
        C::AddBookSpan { book_id, span_id, .. } => snap.spans.contains_key(span_id) || tomb.annotations.contains_key(&(*book_id, AnnotationId::Span(*span_id))),
        _ => false,
    } { return Err(pre_write_err(ErrorCode::EntityAlreadyExists, "entity ID already exists in live work_* or tombstones")); }
    // Clause 2: existing target & FK liveness + standalone DeleteGroup emptiness check.
    let req_b = |b| if snap.books.contains_key(&b) { Ok(()) } else if tomb.books.contains_key(&b) { Err(pre_write_err(ErrorCode::BookPurged, format!("book {b:?} purged"))) } else { Err(pre_write_err(ErrorCode::EntityNotFound, format!("book {b:?} not found"))) };
    let req_g = |g| if snap.groups.contains_key(&g) { Ok(()) } else { Err(pre_write_err(ErrorCode::EntityNotFound, format!("group {g:?} not found"))) };
    let req_t = |t| if snap.tags.contains_key(&t) { Ok(()) } else if tomb.tags.contains_key(&t) { Err(pre_write_err(ErrorCode::TagDeleted, format!("tag {t:?} deleted"))) } else { Err(pre_write_err(ErrorCode::EntityNotFound, format!("tag {t:?} not found"))) };
    match cmd {
        C::AddBook { group_id: Some(g), .. } | C::CreateGroup { parent_id: Some(g), .. } | C::RenameGroup { group_id: g, .. } | C::ArchiveGroup { group_id: g, .. } => req_g(*g)?,
        C::SetBookTitle { book_id, .. } | C::SetBookMetadata { book_id, .. } | C::ArchiveBook { book_id, .. } | C::DeleteBook { book_id } | C::AddBookmark { book_id, .. } | C::AddBookSpan { book_id, .. } => req_b(*book_id)?,
        C::MoveBook { book_id, group_id } => { req_b(*book_id)?; if let Some(g) = group_id { req_g(*g)?; } }
        C::MoveGroup { group_id, parent_id } => { req_g(*group_id)?; if let Some(p) = parent_id { req_g(*p)?; } }
        C::DeleteGroup { group_id } => {
            req_g(*group_id)?;
            if topo.book_directory.values().any(|(bg, _)| *bg == Some(*group_id)) || snap.groups.values().any(|g| g.parent_id == Some(*group_id)) {
                return Err(pre_write_err(ErrorCode::EntityAlreadyExists, "group is not empty; evacuate members via submit_single_tx_fanout"));
            }
        }
        C::CreateTag { parent_id: Some(t), .. } | C::RenameTag { tag_id: t, .. } | C::RecolorTag { tag_id: t, .. } | C::DeleteTag { tag_id: t } => req_t(*t)?,
        C::MoveTag { tag_id, parent_id } => { req_t(*tag_id)?; if let Some(p) = parent_id { req_t(*p)?; } }
        C::AttachBookTag { book_id, tag_id, .. } | C::DetachBookTag { book_id, tag_id } => { req_b(*book_id)?; req_t(*tag_id)?; }
        C::UpdateBookmarkLabel { book_id, bookmark_id, .. } | C::DeleteBookmark { book_id, bookmark_id } => {
            req_b(*book_id)?;
            if !snap.bookmarks.get(bookmark_id).is_some_and(|bm| bm.book_id == *book_id) { return Err(pre_write_err(ErrorCode::EntityNotFound, format!("bookmark {bookmark_id:?} not found"))); }
        }
        C::RestyleBookSpan { book_id, span_id, .. } | C::DeleteBookSpan { book_id, span_id } => {
            req_b(*book_id)?;
            if !snap.spans.get(span_id).is_some_and(|sp| sp.book_id == *book_id) { return Err(pre_write_err(ErrorCode::EntityNotFound, format!("span {span_id:?} not found"))); }
        }
        C::AddBook { group_id: None, .. } | C::CreateGroup { parent_id: None, .. } | C::CreateTag { parent_id: None, .. } => {}
    }
    // Clause 3: forbid self-loop and multi-node ancestor cycles for MoveGroup / MoveTag.
    if matches!(cmd, C::MoveGroup { group_id, parent_id: Some(p) } if has_ancestor_cycle(*p, *group_id, |id| snap.groups.get(&id).and_then(|g| g.parent_id)))
        || matches!(cmd, C::MoveTag { tag_id, parent_id: Some(p) } if has_ancestor_cycle(*p, *tag_id, |id| snap.tags.get(&id).and_then(|t| t.parent_id)))
    { return Err(pre_write_err(ErrorCode::CycleDetected, "move command introduces a hierarchy cycle")); }
    // Clause 4: reserved prefix, same-parent sibling uniqueness, and State (3) kernel probe.
    let raw_name = match cmd { C::AddBook { title, .. } | C::SetBookTitle { title, .. } => Some(title.as_str()), C::CreateGroup { name, .. } | C::RenameGroup { name, .. } => Some(name.as_str()), C::CreateTag { name, .. } | C::RenameTag { name, .. } => Some(name.as_str()), _ => None };
    if raw_name.is_some_and(|n| n.starts_with(RESERVED_TEMP_NAME_PREFIX)) { return Err(pre_write_err(ErrorCode::ReservedNamePrefix, "name uses reserved sentinel prefix")); }
    if match cmd {
        C::AddBook { book_id, title, group_id, .. } => topo.book_directory.iter().any(|(id, (g, t))| id != book_id && g == group_id && t == title),
        C::SetBookTitle { book_id, title } => topo.book_directory.get(book_id).is_some_and(|(cg, _)| topo.book_directory.iter().any(|(id, (g, t))| id != book_id && g == cg && t == title)),
        C::MoveBook { book_id, group_id } => topo.book_directory.get(book_id).is_some_and(|(_, ct)| topo.book_directory.iter().any(|(id, (g, t))| id != book_id && g == group_id && t == ct)),
        C::CreateGroup { group_id, name, parent_id } => snap.groups.values().any(|g| g.id != *group_id && g.parent_id == *parent_id && g.name == *name),
        C::RenameGroup { group_id, name } => snap.groups.get(group_id).is_some_and(|c| snap.groups.values().any(|g| g.id != *group_id && g.parent_id == c.parent_id && g.name == *name)),
        C::MoveGroup { group_id, parent_id } => snap.groups.get(group_id).is_some_and(|c| snap.groups.values().any(|g| g.id != *group_id && g.parent_id == *parent_id && g.name == c.name)),
        C::CreateTag { tag_id, name, parent_id, .. } => snap.tags.values().any(|t| t.id != *tag_id && t.parent_id == *parent_id && t.name == *name),
        C::RenameTag { tag_id, name } => snap.tags.get(tag_id).is_some_and(|c| snap.tags.values().any(|t| t.id != *tag_id && t.parent_id == c.parent_id && t.name == *name)),
        C::MoveTag { tag_id, parent_id } => snap.tags.get(tag_id).is_some_and(|c| snap.tags.values().any(|t| t.id != *tag_id && t.parent_id == *parent_id && t.name == c.name)),
        _ => false,
    } { return Err(pre_write_err(ErrorCode::EntityAlreadyExists, "duplicate sibling name within same parent scope")); }
    let probe = CommandEnvelope { command_id, precondition_cmd_ids: Vec::new(), occurred_at: local_now, hlc, command: cmd.clone() };
    if let AdjudicationOutcome::HardRejection(rej) = apply_command(snap, hlc_map, tomb, cas, &probe) {
        return Err(pre_write_err(rej.catalog_code(), format!("{rej:?}")));
    }
    Ok(())
}

fn has_ancestor_cycle<K: Copy + Ord>(start: K, target: K, parent_of: impl Fn(K) -> Option<K>) -> bool {
    let (mut cur, mut seen) = (Some(start), BTreeSet::new());
    while let Some(id) = cur { if id == target { return true; } else if !seen.insert(id) { break; } cur = parent_of(id); }
    false
}
async fn delete_target_exists_in_base(tx: &mut LocalWriteTx<'_>, cmd: &LibraryCommand, cfg: &ValidatedRuntimeConfig) -> Result<bool, ClientEngineError> {
    match cmd {
        LibraryCommand::DeleteGroup { group_id } => {
            let (snap, _, tomb) = tx.base_read().load_base_slice(&Footprint { slices: BTreeSet::from([StateSliceId::GroupTree]) }, cfg).await?;
            Ok(snap.groups.contains_key(group_id) || tomb.rich_groups.contains_key(group_id))
        }
        LibraryCommand::DeleteTag { tag_id } => {
            let (snap, _, tomb) = tx.base_read().load_base_slice(&Footprint { slices: BTreeSet::from([StateSliceId::TagTree]) }, cfg).await?;
            Ok(snap.tags.contains_key(tag_id) || tomb.tags.contains_key(tag_id))
        }
        LibraryCommand::DeleteBook { book_id } => {
            let (snap, _, tomb) = tx.base_read().load_base_slice(&Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(*book_id)]) }, cfg).await?;
            Ok(snap.books.contains_key(book_id) || tomb.books.contains_key(book_id))
        }
        LibraryCommand::DeleteBookmark { book_id, bookmark_id } => {
            let (snap, _, tomb) = tx.base_read().load_base_slice(&Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(*book_id)]) }, cfg).await?;
            Ok(snap.bookmarks.contains_key(bookmark_id) || tomb.annotations.contains_key(&(*book_id, AnnotationId::Bookmark(*bookmark_id))))
        }
        LibraryCommand::DeleteBookSpan { book_id, span_id } => {
            let (snap, _, tomb) = tx.base_read().load_base_slice(&Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(*book_id)]) }, cfg).await?;
            Ok(snap.spans.contains_key(span_id) || tomb.annotations.contains_key(&(*book_id, AnnotationId::Span(*span_id))))
        }
        _ => Ok(false),
    }
}
fn cmd_needs_base_groups(cmd: &LibraryCommand) -> bool {
    matches!(
        cmd,
        LibraryCommand::CreateGroup { .. }
            | LibraryCommand::RenameGroup { .. }
            | LibraryCommand::ArchiveGroup { .. }
            | LibraryCommand::MoveGroup { .. }
            | LibraryCommand::DeleteGroup { .. }
            | LibraryCommand::MoveBook { .. }
            | LibraryCommand::AddBook { group_id: Some(_), .. }
    )
}

fn cmd_needs_base_tags(cmd: &LibraryCommand) -> bool {
    matches!(
        cmd,
        LibraryCommand::CreateTag { .. }
            | LibraryCommand::RenameTag { .. }
            | LibraryCommand::RecolorTag { .. }
            | LibraryCommand::MoveTag { .. }
            | LibraryCommand::DeleteTag { .. }
            | LibraryCommand::AttachBookTag { .. }
            | LibraryCommand::DetachBookTag { .. }
    )
}

async fn build_dep_context(
    tx: &mut LocalWriteTx<'_>,
    same_tx: &[CommandId],
    rows: &[PersistedOutboxRow],
    new_cmd: &LibraryCommand,
    cached_base_dir: Option<BTreeMap<BookId, (Option<GroupId>, BookTitle)>>,
) -> Result<(DepExtractionContext, BaseNamespaceCatalog), ClientEngineError> {
    let need_groups = cmd_needs_base_groups(new_cmd)
        || rows.iter().any(|r| cmd_needs_base_groups(&r.envelope.command));
    let need_tags = cmd_needs_base_tags(new_cmd)
        || rows.iter().any(|r| cmd_needs_base_tags(&r.envelope.command));
    let mut base = tx.base_read();
    let dir = match cached_base_dir {
        Some(dir) => dir,
        None => base.load_base_book_directory().await?,
    };
    let groups = if need_groups { base.load_base_group_tree().await? } else { Vec::new() };
    let tags = if need_tags { base.load_base_tag_tree().await? } else { Vec::new() };
    let mut base_group_member_books: HashMap<GroupId, Vec<BookId>> = HashMap::new();
    let mut base_group_member_subgroups: HashMap<GroupId, Vec<GroupId>> = HashMap::new();
    let mut catalog = BaseNamespaceCatalog::default();
    for (bid, (gid, title)) in dir {
        if let Some(g) = gid { base_group_member_books.entry(g).or_default().push(bid); }
        catalog.books.insert(bid, (gid, title));
    }
    for g in groups {
        if let Some(p) = g.parent_id { base_group_member_subgroups.entry(p).or_default().push(g.id); }
        catalog.groups.insert(g.id, (g.parent_id, g.name));
    }
    for t in tags {
        if let Some(p) = t.parent_id { catalog.base_tag_subtags.entry(p).or_default().push(t.id); }
        catalog.tags.insert(t.id, (t.parent_id, t.name));
    }
    Ok((DepExtractionContext { base_group_member_books, base_group_member_subgroups, same_tx_fanout_cmd_ids: same_tx.to_vec() }, catalog))
}
fn expand_validation_footprint(cmd_fp: &Footprint, cmd: &LibraryCommand) -> Footprint {
    use LibraryCommand as C;
    let mut slices = cmd_fp.slices.clone();
    match cmd {
        C::AddBook { book_id, .. } | C::MoveBook { book_id, .. } | C::ArchiveBook { book_id, .. } | C::DeleteBook { book_id } => { slices.insert(StateSliceId::BookSlice(*book_id)); slices.insert(StateSliceId::GroupTree); }
        C::SetBookTitle { book_id, .. } | C::SetBookMetadata { book_id, .. } | C::AddBookmark { book_id, .. } | C::UpdateBookmarkLabel { book_id, .. } | C::DeleteBookmark { book_id, .. } | C::AddBookSpan { book_id, .. } | C::RestyleBookSpan { book_id, .. } | C::DeleteBookSpan { book_id, .. } => { slices.insert(StateSliceId::BookSlice(*book_id)); }
        C::AttachBookTag { book_id, .. } | C::DetachBookTag { book_id, .. } => { slices.insert(StateSliceId::BookSlice(*book_id)); slices.insert(StateSliceId::TagTree); }
        C::CreateGroup { .. } | C::RenameGroup { .. } | C::ArchiveGroup { .. } | C::MoveGroup { .. } | C::DeleteGroup { .. } => { slices.insert(StateSliceId::GroupTree); }
        C::CreateTag { .. } | C::RenameTag { .. } | C::RecolorTag { .. } | C::MoveTag { .. } | C::DeleteTag { .. } => { slices.insert(StateSliceId::TagTree); }
    }
    Footprint { slices }
}
fn initial_outbox_status_for_command(
    command: &LibraryCommand,
    edges: &[OutboxEdge],
    dag: &FlatCausalDag,
    dropped: &HashSet<CommandId>,
) -> OutboxStatus {
    if let LibraryCommand::AddBook { file_hash, .. } = command {
        return OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(*file_hash) };
    }
    initial_outbox_status(edges, dag, dropped)
}
fn initial_outbox_status(edges: &[OutboxEdge], dag: &FlatCausalDag, dropped: &HashSet<CommandId>) -> OutboxStatus {
    let unready = edges.iter().filter(|e| !dropped.contains(&e.parent_cmd_id) && dag.get_by_cmd(e.parent_cmd_id).is_some_and(|p| matches!(p.status, OutboxStatus::BlockedOnAsset { .. } | OutboxStatus::BlockedOnCausal { .. }))).count();
    NonZeroUsize::new(unready).map_or(OutboxStatus::Queued { ever_sent: false }, |unmet_parent_count| OutboxStatus::BlockedOnCausal { unmet_parent_count })
}
fn is_group_eff_archived(gid: GroupId, groups: &BTreeMap<GroupId, GroupSnapshot>) -> bool {
    let (mut cur, mut visited) = (Some(gid), BTreeSet::new());
    while let Some(id) = cur { if !visited.insert(id) { break; } match groups.get(&id) { Some(g) if matches!(g.archive_state, ArchiveState::Archived { .. }) => return true, Some(g) => cur = g.parent_id, None => break } }
    false
}
fn detect_eviction_notice(before: &DomainSliceSnapshot, after: &DomainSliceSnapshot, before_topo: &InMemoryTopologyView, after_topo: &InMemoryTopologyView) -> Option<BookEvictionNotice> {
    if let Ok(book_ids) = NonEmptyVec::try_from_vec(before.books.keys().copied().filter(|id| !after.books.contains_key(id)).collect()) { return Some(BookEvictionNotice { book_ids, reason: BookEvictionReason::Deleted }); }
    let book_arch = |b: &BookSnapshot, gs: &BTreeMap<GroupId, GroupSnapshot>| matches!(b.archive_state, ArchiveState::Archived { .. }) || b.group_id.is_some_and(|g| is_group_eff_archived(g, gs));
    let mut archived: BTreeSet<BookId> = after.books.iter().filter(|(id, ab)| before.books.get(*id).is_some_and(|bb| !book_arch(bb, &before.groups)) && book_arch(ab, &after.groups)).map(|(&id, _)| id).collect();
    for &gid in after.groups.keys().filter(|&&g| !is_group_eff_archived(g, &before.groups) && is_group_eff_archived(g, &after.groups)) {
        archived.extend(after_topo.book_directory.iter().filter(|(bid, (bg, _))| *bg == Some(gid) && !after.books.contains_key(*bid) && before_topo.book_directory.contains_key(*bid)).map(|(&bid, _)| bid));
    }
    let mut it = archived.into_iter();
    it.next().map(|first| BookEvictionNotice { book_ids: NonEmptyVec::new(first, it.collect()), reason: BookEvictionReason::EffectivelyArchived })
}
fn merge_eviction_notice(prev: Option<BookEvictionNotice>, next: Option<BookEvictionNotice>) -> Option<BookEvictionNotice> {
    match (prev, next) {
        (None, n) => n, (p, None) => p,
        (Some(a), Some(b)) if a.reason == b.reason => {
            let mut it = a.book_ids.iter().chain(b.book_ids.iter()).copied().collect::<BTreeSet<_>>().into_iter();
            it.next().map(|first| BookEvictionNotice { book_ids: NonEmptyVec::new(first, it.collect()), reason: a.reason })
        }
        (Some(a), Some(b)) => Some(if matches!(b.reason, BookEvictionReason::Deleted | BookEvictionReason::UnsentCompacted) { b } else { a }),
    }
}
fn pre_write_err(code: ErrorCode, detail: impl Into<String>) -> ClientEngineError { ClientEngineError::PreWriteRejected { code, detail: detail.into() } }
fn next_seq(seq: LocalSeq) -> Result<LocalSeq, ClientEngineError> { seq.next().ok_or_else(|| pre_write_err(ErrorCode::CommonInternalServerError, "local_seq overflow")) }
