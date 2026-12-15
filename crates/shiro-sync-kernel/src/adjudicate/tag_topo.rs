use std::collections::{BTreeMap, BTreeSet};

use shiro_domain::{BookId, EntityRef, TagId, TagName, TagSnapshot};
use shiro_error_catalog::CatalogMappedError;
use shiro_protocol::Hlc;

use crate::{
    AdjudicationOutcome, AttrClearScope, AttrHlcMap, AttrKey, HlcDelta, ReconciliationKind,
    RejectionReason, SliceMutation, StateTransitionEffect, TagTombstone, Tombstone, TombstoneDelta,
};

use super::name_split::{bump_updated_at, resolve_name_collision};
use super::tag_basic::{TagCtx, resolve_tag_tombstone_ancestor};

fn parse_tag_name(raw: String) -> Result<TagName, RejectionReason> {
    TagName::parse(raw).map_err(|err| RejectionReason::InvalidCommandPayload { code: err.error_code() })
}

fn preserved_name_hlc(attr_hlc: &AttrHlcMap, tag_id: TagId) -> Hlc {
    match attr_hlc.get(AttrKey::TagName(tag_id)).or_else(|| attr_hlc.get(AttrKey::TagCreate(tag_id))) {
        Some(hlc) => hlc,
        None => Hlc::ZERO,
    }
}

fn parent_hlc(attr_hlc: &AttrHlcMap, tag_id: TagId) -> Hlc {
    match attr_hlc.get(AttrKey::TagParent(tag_id)) {
        Some(hlc) => hlc,
        None => Hlc::ZERO,
    }
}

fn tag_move_effect(
    upserted: BTreeMap<TagId, TagSnapshot>,
    tag_id: TagId,
    hlc: Hlc,
) -> StateTransitionEffect {
    StateTransitionEffect {
        slice_delta: Some(SliceMutation {
            upsert_tags: upserted.into_values().collect(),
            ..SliceMutation::default()
        }),
        hlc_delta: HlcDelta { upserted: vec![(AttrKey::TagParent(tag_id), hlc)], cleared_scopes: Vec::new() },
        tombstone_delta: TombstoneDelta::default(),
    }
}

fn find_cycle_path(
    live_pid: TagId,
    target_id: TagId,
    tags: &BTreeMap<TagId, TagSnapshot>,
) -> Option<Vec<TagId>> {
    let mut visited = BTreeSet::new();
    let mut path = Vec::new();
    let mut cursor = Some(live_pid);
    while let Some(cur) = cursor {
        if cur == target_id { return Some(path); }
        if !visited.insert(cur) { return None; }
        path.push(cur);
        cursor = tags.get(&cur).and_then(|tag| tag.parent_id);
    }
    None
}

fn place_tag_in_working(
    working_tags: &mut BTreeMap<TagId, TagSnapshot>,
    upserted: &mut BTreeMap<TagId, TagSnapshot>,
    attr_hlc: &AttrHlcMap,
    mut tag: TagSnapshot,
) -> Result<bool, RejectionReason> {
    let (target_id, parent_id) = (tag.id, tag.parent_id);
    let target_hlc = preserved_name_hlc(attr_hlc, target_id);
    let siblings: Vec<(TagId, Hlc, String)> = working_tags
        .values()
        .filter(|sib| sib.parent_id == parent_id && sib.id != target_id)
        .map(|sib| (sib.id, preserved_name_hlc(attr_hlc, sib.id), sib.name.as_str().to_owned()))
        .collect();
    let split = resolve_name_collision(target_id, target_hlc, tag.name.as_str(), &siblings);
    tag.name = parse_tag_name(split.target_name)?;
    let mut bumped_snaps = Vec::with_capacity(split.bumped.len());
    for (bumped_id, bumped_raw_name) in split.bumped {
        if let Some(existing) = working_tags.get(&bumped_id) {
            let mut updated = existing.clone();
            updated.name = parse_tag_name(bumped_raw_name)?;
            bumped_snaps.push(updated);
        }
    }
    working_tags.insert(target_id, tag.clone());
    upserted.insert(target_id, tag);
    for updated in bumped_snaps {
        let id = updated.id;
        working_tags.insert(id, updated.clone());
        upserted.insert(id, updated);
    }
    Ok(split.collided)
}

fn move_tag_to_parent(
    ctx: TagCtx<'_>,
    existing: &TagSnapshot,
    target_parent: Option<TagId>,
) -> Result<(StateTransitionEffect, bool), RejectionReason> {
    let mut moved = existing.clone();
    moved.parent_id = target_parent;
    moved.updated_at = bump_updated_at(ctx.env.occurred_at, existing.created_at, existing.updated_at);
    let mut working_tags = ctx.snapshot.tags.clone();
    let mut upserted = BTreeMap::new();
    let collided = place_tag_in_working(&mut working_tags, &mut upserted, ctx.attr_hlc, moved)?;
    Ok((tag_move_effect(upserted, existing.id, ctx.env.hlc), collided))
}

fn break_move_cycle(
    ctx: TagCtx<'_>,
    tag_id: TagId,
    existing: &TagSnapshot,
    live_pid: TagId,
    u_min: TagId,
) -> AdjudicationOutcome {
    if (ctx.env.hlc, tag_id) < (parent_hlc(ctx.attr_hlc, u_min), u_min) {
        return match move_tag_to_parent(ctx, existing, None) {
            Ok((effect, _)) => AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::CycleBrokenByOldestEdge,
                effect: Some(effect),
            },
            Err(reason) => AdjudicationOutcome::HardRejection(reason),
        };
    }

    let mut working_tags = ctx.snapshot.tags.clone();
    let Some(mut promoted) = working_tags.remove(&u_min) else {
        return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(u_min) });
    };
    let Some(mut moved) = working_tags.remove(&tag_id) else {
        return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(tag_id) });
    };
    promoted.parent_id = None;
    moved.parent_id = Some(live_pid);
    moved.updated_at = bump_updated_at(ctx.env.occurred_at, moved.created_at, moved.updated_at);

    let mut upserted = BTreeMap::new();
    if let Err(reason) = place_tag_in_working(&mut working_tags, &mut upserted, ctx.attr_hlc, promoted) {
        return AdjudicationOutcome::HardRejection(reason);
    }
    if let Err(reason) = place_tag_in_working(&mut working_tags, &mut upserted, ctx.attr_hlc, moved) {
        return AdjudicationOutcome::HardRejection(reason);
    }
    AdjudicationOutcome::SemanticReconciliation {
        kind: ReconciliationKind::CycleBrokenByOldestEdge,
        effect: Some(tag_move_effect(upserted, tag_id, ctx.env.hlc)),
    }
}

pub(super) fn apply_move_tag(ctx: TagCtx<'_>, tag_id: TagId, parent_id: Option<TagId>) -> AdjudicationOutcome {
    if parent_id == Some(tag_id) {
        return AdjudicationOutcome::HardRejection(RejectionReason::CycleDetected);
    }
    if !ctx.snapshot.tags.contains_key(&tag_id) && !ctx.tombstones.tags.contains_key(&tag_id) {
        return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(tag_id) });
    }
    if let Some(pid) = parent_id
        && !ctx.snapshot.tags.contains_key(&pid)
        && !ctx.tombstones.tags.contains_key(&pid)
    {
        return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(pid) });
    }
    if ctx.tombstones.tags.contains_key(&tag_id) {
        return AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None };
    }
    let Some(existing) = ctx.snapshot.tags.get(&tag_id) else {
        return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(tag_id) });
    };
    if ctx.attr_hlc.get(AttrKey::TagParent(tag_id)).is_some_and(|cur| ctx.env.hlc <= cur) {
        return AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None };
    }

    let (resolved_parent, backtracked) = match parent_id {
        Some(pid) if ctx.tombstones.tags.contains_key(&pid) => {
            let anc = resolve_tag_tombstone_ancestor(pid, &ctx.snapshot.tags, &ctx.tombstones.tags);
            (if anc == Some(tag_id) { None } else { anc }, true)
        }
        other => (other, false),
    };
    if let Some(live_pid) = resolved_parent
        && let Some(path) = find_cycle_path(live_pid, tag_id, &ctx.snapshot.tags)
        && let Some(u_min) = path.iter().copied().min_by_key(|&u| (parent_hlc(ctx.attr_hlc, u), u))
    {
        return break_move_cycle(ctx, tag_id, existing, live_pid, u_min);
    }

    let (effect, collided) = match move_tag_to_parent(ctx, existing, resolved_parent) {
        Ok(res) => res,
        Err(reason) => return AdjudicationOutcome::HardRejection(reason),
    };
    if collided {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(effect) }
    } else if backtracked {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::TagDeletePromoteChildren, effect: Some(effect) }
    } else {
        AdjudicationOutcome::OrthogonalMerge(effect)
    }
}

pub(super) fn apply_delete_tag(ctx: TagCtx<'_>, tag_id: TagId) -> AdjudicationOutcome {
    if let Some(old) = ctx.tombstones.tags.get(&tag_id) {
        let effect = (ctx.env.hlc > old.deleted_hlc).then(|| StateTransitionEffect {
            slice_delta: None,
            hlc_delta: HlcDelta::default(),
            tombstone_delta: TombstoneDelta {
                upserted: vec![Tombstone::Tag(TagTombstone {
                    tag_id,
                    deleted_hlc: ctx.env.hlc,
                    last_parent_id: old.last_parent_id,
                })],
                removed_rich_groups: Vec::new(),
            },
        });
        return AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect };
    }
    let Some(target) = ctx.snapshot.tags.get(&tag_id) else {
        return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(tag_id) });
    };

    let p_target = target.parent_id;
    let mut working_tags = ctx.snapshot.tags.clone();
    working_tags.remove(&tag_id);
    let delete_book_tags: Vec<(BookId, TagId)> =
        ctx.snapshot.book_tags.keys().copied().filter(|&(_, t)| t == tag_id).collect();
    let child_ids: Vec<TagId> = working_tags
        .iter()
        .filter_map(|(&id, tag)| (tag.parent_id == Some(tag_id)).then_some(id))
        .collect();

    let mut upserted = BTreeMap::new();
    for &child_id in &child_ids {
        if let Some(mut child) = working_tags.get(&child_id).cloned() {
            child.parent_id = p_target;
            if let Err(reason) = place_tag_in_working(&mut working_tags, &mut upserted, ctx.attr_hlc, child) {
                return AdjudicationOutcome::HardRejection(reason);
            }
        }
    }

    let effect = StateTransitionEffect {
        slice_delta: Some(SliceMutation {
            upsert_tags: upserted.into_values().collect(),
            delete_tags: vec![tag_id],
            delete_book_tags,
            ..SliceMutation::default()
        }),
        hlc_delta: HlcDelta { upserted: Vec::new(), cleared_scopes: vec![AttrClearScope::TagOwnAttrs(tag_id)] },
        tombstone_delta: TombstoneDelta {
            upserted: vec![Tombstone::Tag(TagTombstone {
                tag_id,
                deleted_hlc: ctx.env.hlc,
                last_parent_id: p_target,
            })],
            removed_rich_groups: Vec::new(),
        },
    };
    if child_ids.is_empty() {
        AdjudicationOutcome::OrthogonalMerge(effect)
    } else {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::TagDeletePromoteChildren, effect: Some(effect) }
    }
}
