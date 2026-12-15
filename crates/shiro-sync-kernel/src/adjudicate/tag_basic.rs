use std::collections::{BTreeMap, BTreeSet};

use shiro_domain::{EntityRef, TagColor, TagId, TagName, TagSnapshot, TagValueRule};
use shiro_error_catalog::CatalogMappedError;
use shiro_protocol::{CommandEnvelope, Hlc};

use crate::{
    AdjudicationOutcome, AttrHlcMap, AttrKey, DomainSliceSnapshot, HlcDelta, ReconciliationKind,
    RejectionReason, SliceMutation, StateTransitionEffect, TagTombstone, TombstoneDelta,
    TombstoneSet,
};

use super::name_split::{bump_updated_at, has_reserved_prefix, resolve_name_collision};

#[derive(Clone, Copy)]
pub(super) struct TagCtx<'a> {
    pub(super) snapshot: &'a DomainSliceSnapshot,
    pub(super) attr_hlc: &'a AttrHlcMap,
    pub(super) tombstones: &'a TombstoneSet,
    pub(super) env: &'a CommandEnvelope,
}

enum TagLookup<'a> {
    Live(&'a TagSnapshot),
    Absorbed(ReconciliationKind),
    NotFound,
}

/// Rule D-12(1): Backtrack along `TagTombstone::last_parent_id` with cycle protection
/// to locate the nearest surviving ancestor tag (or root `None`).
pub(super) fn resolve_tag_tombstone_ancestor(
    start_dead: TagId,
    live_tags: &BTreeMap<TagId, TagSnapshot>,
    tag_tombstones: &BTreeMap<TagId, TagTombstone>,
) -> Option<TagId> {
    let mut visited = BTreeSet::new();
    let mut cursor = Some(start_dead);
    while let Some(id) = cursor {
        if live_tags.contains_key(&id) { return Some(id); }
        if !visited.insert(id) { return None; }
        cursor = tag_tombstones.get(&id)?.last_parent_id;
    }
    None
}

fn parse_tag_name(raw: String) -> Result<TagName, RejectionReason> {
    TagName::parse(raw).map_err(|err| RejectionReason::InvalidCommandPayload { code: err.error_code() })
}

fn tag_effect(upsert_tags: Vec<TagSnapshot>, upserted: Vec<(AttrKey, Hlc)>) -> StateTransitionEffect {
    StateTransitionEffect {
        slice_delta: Some(SliceMutation { upsert_tags, ..SliceMutation::default() }),
        hlc_delta: HlcDelta { upserted, cleared_scopes: Vec::new() },
        tombstone_delta: TombstoneDelta::default(),
    }
}

fn check_live_tag<'a>(ctx: TagCtx<'a>, tag_id: TagId, attr_key: AttrKey) -> TagLookup<'a> {
    if ctx.tombstones.tags.contains_key(&tag_id) {
        return TagLookup::Absorbed(ReconciliationKind::DeleteWinsAbsorbed);
    }
    let Some(existing) = ctx.snapshot.tags.get(&tag_id) else { return TagLookup::NotFound; };
    if ctx.attr_hlc.get(attr_key).is_some_and(|cur| ctx.env.hlc <= cur) {
        return TagLookup::Absorbed(ReconciliationKind::StaleHlcAbsorbed);
    }
    TagLookup::Live(existing)
}

fn build_split_upserts(
    ctx: TagCtx<'_>,
    tag_id: TagId,
    parent_id: Option<TagId>,
    requested_name: &TagName,
    make_primary: impl FnOnce(TagName) -> TagSnapshot,
) -> Result<(Vec<TagSnapshot>, bool), RejectionReason> {
    let siblings: Vec<(TagId, Hlc, String)> = ctx.snapshot.tags.values()
        .filter(|tag| tag.parent_id == parent_id && tag.id != tag_id)
        .map(|tag| {
            let hlc = ctx.attr_hlc.get(AttrKey::TagName(tag.id))
                .or_else(|| ctx.attr_hlc.get(AttrKey::TagCreate(tag.id)))
                .unwrap_or(Hlc::ZERO);
            (tag.id, hlc, tag.name.as_str().to_owned())
        })
        .collect();
    let split = resolve_name_collision(tag_id, ctx.env.hlc, requested_name.as_str(), &siblings);
    let mut upsert_tags = Vec::with_capacity(1 + split.bumped.len());
    upsert_tags.push(make_primary(parse_tag_name(split.target_name)?));
    for (bumped_id, bumped_raw_name) in split.bumped {
        if let Some(existing) = ctx.snapshot.tags.get(&bumped_id) {
            let mut updated = existing.clone();
            updated.name = parse_tag_name(bumped_raw_name)?;
            upsert_tags.push(updated);
        }
    }
    Ok((upsert_tags, split.collided))
}

pub(super) fn apply_create_tag(
    ctx: TagCtx<'_>, tag_id: TagId, name: &TagName,
    parent_id: Option<TagId>, color: &TagColor, value_rule: &TagValueRule,
) -> AdjudicationOutcome {
    if has_reserved_prefix(name.as_str()) {
        return AdjudicationOutcome::HardRejection(RejectionReason::ReservedNamePrefix);
    }
    if let Some(pid) = parent_id
        && !ctx.snapshot.tags.contains_key(&pid)
        && !ctx.tombstones.tags.contains_key(&pid)
    {
        return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(pid) });
    }
    if ctx.tombstones.tags.contains_key(&tag_id) {
        return AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Tag(tag_id) });
    }
    if ctx.snapshot.tags.contains_key(&tag_id) {
        return if ctx.attr_hlc.get(AttrKey::TagCreate(tag_id)) == Some(ctx.env.hlc) {
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::IdempotentNoop, effect: None }
        } else {
            AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Tag(tag_id) })
        };
    }

    let (resolved_parent, backtracked) = match parent_id {
        Some(pid) if ctx.tombstones.tags.contains_key(&pid) => (
            resolve_tag_tombstone_ancestor(pid, &ctx.snapshot.tags, &ctx.tombstones.tags), true,
        ),
        other => (other, false),
    };
    let (upsert_tags, collided) = match build_split_upserts(ctx, tag_id, resolved_parent, name, |n| {
        TagSnapshot {
            id: tag_id, parent_id: resolved_parent, name: n,
            color: color.clone(), value_rule: value_rule.clone(),
            created_at: ctx.env.occurred_at, updated_at: ctx.env.occurred_at,
        }
    }) {
        Ok(res) => res,
        Err(reason) => return AdjudicationOutcome::HardRejection(reason),
    };
    let effect = tag_effect(upsert_tags, vec![
        (AttrKey::TagCreate(tag_id), ctx.env.hlc),
        (AttrKey::TagName(tag_id), ctx.env.hlc),
        (AttrKey::TagParent(tag_id), ctx.env.hlc),
        (AttrKey::TagColor(tag_id), ctx.env.hlc),
    ]);
    if collided {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(effect) }
    } else if backtracked {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::TagDeletePromoteChildren, effect: Some(effect) }
    } else {
        AdjudicationOutcome::OrthogonalMerge(effect)
    }
}

pub(super) fn apply_rename_tag(ctx: TagCtx<'_>, tag_id: TagId, name: &TagName) -> AdjudicationOutcome {
    if has_reserved_prefix(name.as_str()) {
        return AdjudicationOutcome::HardRejection(RejectionReason::ReservedNamePrefix);
    }
    let existing = match check_live_tag(ctx, tag_id, AttrKey::TagName(tag_id)) {
        TagLookup::Live(tag) => tag,
        TagLookup::Absorbed(kind) => return AdjudicationOutcome::SemanticReconciliation { kind, effect: None },
        TagLookup::NotFound => return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(tag_id) }),
    };
    let (upsert_tags, collided) = match build_split_upserts(ctx, tag_id, existing.parent_id, name, |n| {
        let mut updated = existing.clone();
        updated.name = n;
        updated.updated_at = bump_updated_at(ctx.env.occurred_at, existing.created_at, existing.updated_at);
        updated
    }) {
        Ok(res) => res,
        Err(reason) => return AdjudicationOutcome::HardRejection(reason),
    };
    let effect = tag_effect(upsert_tags, vec![(AttrKey::TagName(tag_id), ctx.env.hlc)]);
    if collided {
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(effect) }
    } else {
        AdjudicationOutcome::OrthogonalMerge(effect)
    }
}

pub(super) fn apply_recolor_tag(ctx: TagCtx<'_>, tag_id: TagId, color: &TagColor) -> AdjudicationOutcome {
    let existing = match check_live_tag(ctx, tag_id, AttrKey::TagColor(tag_id)) {
        TagLookup::Live(tag) => tag,
        TagLookup::Absorbed(kind) => return AdjudicationOutcome::SemanticReconciliation { kind, effect: None },
        TagLookup::NotFound => return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(tag_id) }),
    };
    let mut updated = existing.clone();
    updated.color = color.clone();
    updated.updated_at = bump_updated_at(ctx.env.occurred_at, existing.created_at, existing.updated_at);
    AdjudicationOutcome::OrthogonalMerge(tag_effect(vec![updated], vec![(AttrKey::TagColor(tag_id), ctx.env.hlc)]))
}
