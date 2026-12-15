use std::collections::BTreeMap;

use shiro_domain::{ArchiveState, EntityRef, GroupId, GroupName, GroupSnapshot};
use shiro_protocol::{AttrKey, CommandEnvelope, Hlc, RichGroupTombstone, Tombstone};

use super::group_resurrect::{place_group_with_split, resurrect_group_chain};
use super::name_split::{bump_updated_at, has_reserved_prefix};
use crate::{
    AdjudicationOutcome, AttrHlcMap, DomainSliceSnapshot, HlcDelta, ReconciliationKind,
    RejectionReason, SliceMutation, StateTransitionEffect, TombstoneDelta, TombstoneSet,
};

#[derive(Clone, Copy)]
pub(super) struct GroupCtx<'a> {
    pub(super) snapshot: &'a DomainSliceSnapshot,
    pub(super) attr_hlc: &'a AttrHlcMap,
    pub(super) tombstones: &'a TombstoneSet,
    pub(super) env: &'a CommandEnvelope,
}

fn absorbed(kind: ReconciliationKind, effect: Option<StateTransitionEffect>) -> AdjudicationOutcome {
    AdjudicationOutcome::SemanticReconciliation { kind, effect }
}

fn not_found(group_id: GroupId) -> AdjudicationOutcome {
    AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(group_id) })
}

fn already_exists(group_id: GroupId) -> AdjudicationOutcome {
    AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Group(group_id) })
}

fn upsert_effect(
    upsert_groups: Vec<GroupSnapshot>,
    hlc_upserted: Vec<(AttrKey, Hlc)>,
    removed_rich_groups: Vec<GroupId>,
) -> StateTransitionEffect {
    StateTransitionEffect {
        slice_delta: Some(SliceMutation { upsert_groups, ..SliceMutation::default() }),
        hlc_delta: HlcDelta { upserted: hlc_upserted, cleared_scopes: Vec::new() },
        tombstone_delta: TombstoneDelta { upserted: Vec::new(), removed_rich_groups },
    }
}

fn tombstone_effect(
    slice_delta: Option<SliceMutation>,
    hlc_upserted: Vec<(AttrKey, Hlc)>,
    tomb: RichGroupTombstone,
) -> StateTransitionEffect {
    StateTransitionEffect {
        slice_delta,
        hlc_delta: HlcDelta { upserted: hlc_upserted, cleared_scopes: Vec::new() },
        tombstone_delta: TombstoneDelta { upserted: vec![Tombstone::RichGroup(tomb)], removed_rich_groups: Vec::new() },
    }
}

pub(super) fn apply_create_group(
    ctx: GroupCtx<'_>,
    group_id: GroupId,
    name: &GroupName,
    parent_id: Option<GroupId>,
) -> AdjudicationOutcome {
    if has_reserved_prefix(name.as_str()) {
        return AdjudicationOutcome::HardRejection(RejectionReason::ReservedNamePrefix);
    }
    if let Some(pid) = parent_id
        && !ctx.snapshot.groups.contains_key(&pid)
        && !ctx.tombstones.rich_groups.contains_key(&pid)
    {
        return not_found(pid);
    }
    if ctx.tombstones.rich_groups.contains_key(&group_id) {
        return already_exists(group_id);
    }
    if ctx.snapshot.groups.contains_key(&group_id) {
        return if ctx.attr_hlc.get(AttrKey::GroupCreate(group_id)) == Some(ctx.env.hlc) {
            absorbed(ReconciliationKind::IdempotentNoop, None)
        } else {
            already_exists(group_id)
        };
    }

    let (mut working, mut upserted, mut removed_rich) = (ctx.snapshot.groups.clone(), BTreeMap::new(), Vec::new());
    let resurrected = parent_id.is_some_and(|pid| {
        resurrect_group_chain(pid, &mut working, ctx.attr_hlc, &ctx.tombstones.rich_groups, &mut removed_rich, &mut upserted)
    });
    let created = GroupSnapshot {
        id: group_id,
        parent_id,
        name: name.clone(),
        archive_state: ArchiveState::Active,
        created_at: ctx.env.occurred_at,
        updated_at: ctx.env.occurred_at,
    };
    let collided = place_group_with_split(created, ctx.env.hlc, &mut working, ctx.attr_hlc, &mut upserted);
    let effect = upsert_effect(
        upserted.into_values().collect(),
        vec![
            (AttrKey::GroupCreate(group_id), ctx.env.hlc),
            (AttrKey::GroupName(group_id), ctx.env.hlc),
            (AttrKey::GroupParent(group_id), ctx.env.hlc),
            (AttrKey::GroupArchive(group_id), ctx.env.hlc),
        ],
        removed_rich,
    );
    if resurrected { absorbed(ReconciliationKind::GroupResurrection, Some(effect)) }
    else if collided { absorbed(ReconciliationKind::NameSplit, Some(effect)) }
    else { AdjudicationOutcome::OrthogonalMerge(effect) }
}

pub(super) fn apply_rename_group(ctx: GroupCtx<'_>, group_id: GroupId, name: &GroupName) -> AdjudicationOutcome {
    if has_reserved_prefix(name.as_str()) {
        return AdjudicationOutcome::HardRejection(RejectionReason::ReservedNamePrefix);
    }
    if ctx.tombstones.rich_groups.contains_key(&group_id) {
        return absorbed(ReconciliationKind::DeleteWinsAbsorbed, None);
    }
    let Some(existing) = ctx.snapshot.groups.get(&group_id) else { return not_found(group_id) };
    if ctx.attr_hlc.get(AttrKey::GroupName(group_id)).is_some_and(|cur| ctx.env.hlc <= cur) {
        return absorbed(ReconciliationKind::StaleHlcAbsorbed, None);
    }
    let (mut working, mut upserted) = (ctx.snapshot.groups.clone(), BTreeMap::new());
    let mut updated = existing.clone();
    updated.name = name.clone();
    updated.updated_at = bump_updated_at(ctx.env.occurred_at, existing.created_at, existing.updated_at);
    let collided = place_group_with_split(updated, ctx.env.hlc, &mut working, ctx.attr_hlc, &mut upserted);
    let effect = upsert_effect(
        upserted.into_values().collect(),
        vec![(AttrKey::GroupName(group_id), ctx.env.hlc)],
        Vec::new(),
    );
    if collided { absorbed(ReconciliationKind::NameSplit, Some(effect)) }
    else { AdjudicationOutcome::OrthogonalMerge(effect) }
}

pub(super) fn apply_archive_group(ctx: GroupCtx<'_>, group_id: GroupId, archived: bool) -> AdjudicationOutcome {
    if ctx.tombstones.rich_groups.contains_key(&group_id) {
        return absorbed(ReconciliationKind::DeleteWinsAbsorbed, None);
    }
    let Some(existing) = ctx.snapshot.groups.get(&group_id) else { return not_found(group_id) };
    if ctx.attr_hlc.get(AttrKey::GroupArchive(group_id)).is_some_and(|cur| ctx.env.hlc <= cur) {
        return absorbed(ReconciliationKind::StaleHlcAbsorbed, None);
    }
    let mut updated = existing.clone();
    updated.archive_state = if archived {
        ArchiveState::Archived { archived_at: ctx.env.occurred_at.max(existing.created_at) }
    } else {
        ArchiveState::Active
    };
    updated.updated_at = bump_updated_at(ctx.env.occurred_at, existing.created_at, existing.updated_at);
    AdjudicationOutcome::OrthogonalMerge(upsert_effect(
        vec![updated],
        vec![(AttrKey::GroupArchive(group_id), ctx.env.hlc)],
        Vec::new(),
    ))
}

pub(super) fn apply_delete_group(ctx: GroupCtx<'_>, group_id: GroupId) -> AdjudicationOutcome {
    let unarchive_wins = ctx.attr_hlc.get(AttrKey::GroupArchive(group_id)).is_none_or(|cur| ctx.env.hlc > cur);
    let archive_hlc = if unarchive_wins { vec![(AttrKey::GroupArchive(group_id), ctx.env.hlc)] } else { Vec::new() };

    if let Some(tomb) = ctx.tombstones.rich_groups.get(&group_id) {
        let new_deleted_hlc = tomb.deleted_hlc.max(ctx.env.hlc);
        if new_deleted_hlc <= tomb.deleted_hlc && !unarchive_wins {
            return absorbed(ReconciliationKind::DuplicateGroupDeleteAbsorbed, None);
        }
        let mut new_tomb = tomb.clone();
        new_tomb.deleted_hlc = new_deleted_hlc;
        if unarchive_wins { new_tomb.last_archive_state = ArchiveState::Active; }
        return absorbed(
            ReconciliationKind::DuplicateGroupDeleteAbsorbed,
            Some(tombstone_effect(None, archive_hlc, new_tomb)),
        );
    }

    let Some(existing) = ctx.snapshot.groups.get(&group_id) else { return not_found(group_id) };
    let has_child = ctx.snapshot.groups.values().any(|c| c.parent_id == Some(group_id));
    let has_book = ctx.snapshot.book_directory.values().any(|(gid, _)| *gid == Some(group_id))
        || ctx.snapshot.books.values().any(|b| b.group_id == Some(group_id));
    if has_child || has_book {
        if !unarchive_wins {
            return absorbed(ReconciliationKind::NonEmptyGroupDeleteAbsorbed, None);
        }
        let mut updated = existing.clone();
        updated.archive_state = ArchiveState::Active;
        return absorbed(
            ReconciliationKind::NonEmptyGroupDeleteAbsorbed,
            Some(upsert_effect(vec![updated], archive_hlc, Vec::new())),
        );
    }

    let tomb = RichGroupTombstone {
        group_id,
        deleted_hlc: ctx.env.hlc,
        last_name: existing.name.clone(),
        last_parent_id: existing.parent_id,
        last_created_at: existing.created_at,
        last_updated_at: existing.updated_at,
        last_archive_state: if unarchive_wins { ArchiveState::Active } else { existing.archive_state },
    };
    let slice = SliceMutation { delete_groups: vec![group_id], ..SliceMutation::default() };
    AdjudicationOutcome::OrthogonalMerge(tombstone_effect(Some(slice), archive_hlc, tomb))
}
