use std::collections::{BTreeMap, BTreeSet};

use shiro_domain::{EntityRef, GroupId, GroupSnapshot};
use shiro_protocol::{AttrKey, CommandEnvelope, Hlc, RichGroupTombstone};

use super::group_resurrect::{discover_group_resurrection_chain, place_group_with_split};
use super::name_split::bump_updated_at;
use crate::{
    AdjudicationOutcome, AttrHlcMap, DomainSliceSnapshot, HlcDelta, ReconciliationKind,
    RejectionReason, SliceMutation, StateTransitionEffect, TombstoneDelta, TombstoneSet,
};

fn build_move_effect(
    upserted_groups: BTreeMap<GroupId, GroupSnapshot>,
    gid: GroupId,
    parent_hlc: Hlc,
    removed_rich_groups: Vec<GroupId>,
) -> StateTransitionEffect {
    StateTransitionEffect {
        slice_delta: Some(SliceMutation {
            upsert_groups: upserted_groups.into_values().collect(),
            ..SliceMutation::default()
        }),
        hlc_delta: HlcDelta {
            upserted: vec![(AttrKey::GroupParent(gid), parent_hlc)],
            cleared_scopes: Vec::new(),
        },
        tombstone_delta: TombstoneDelta { upserted: Vec::new(), removed_rich_groups },
    }
}

/// Rule D-11(2): Deterministic visited-guarded ancestor walk in the live or virtual union graph.
/// Returns all existing cycle edge source nodes `[start, ..., u_m]` (excluding `target`) if
/// adding `target -> start` closes a directed cycle.
fn find_cycle_path(
    start: GroupId,
    target: GroupId,
    live: &BTreeMap<GroupId, GroupSnapshot>,
    tombs: Option<&BTreeMap<GroupId, RichGroupTombstone>>,
) -> Option<Vec<GroupId>> {
    let mut visited = BTreeSet::new();
    let mut path = Vec::new();
    let mut cursor = Some(start);
    while let Some(u) = cursor {
        if u == target {
            return Some(path);
        }
        if !visited.insert(u) {
            return None;
        }
        let next_parent = if let Some(group) = live.get(&u) {
            group.parent_id
        } else {
            tombs.and_then(|map| map.get(&u))?.last_parent_id
        };
        path.push(u);
        cursor = next_parent;
    }
    None
}

fn find_post_discovery_cycle_path(
    start: GroupId,
    target: GroupId,
    live: &BTreeMap<GroupId, GroupSnapshot>,
    tombs: &BTreeMap<GroupId, RichGroupTombstone>,
    chain_top_down: &[GroupId],
    top_parent: Option<GroupId>,
) -> Option<Vec<GroupId>> {
    let chain_set: BTreeSet<GroupId> = chain_top_down.iter().copied().collect();
    let chain_top = chain_top_down.first().copied();
    let mut visited = BTreeSet::new();
    let mut path = Vec::new();
    let mut cursor = Some(start);
    while let Some(u) = cursor {
        if u == target {
            return Some(path);
        }
        if !visited.insert(u) {
            return None;
        }
        let next_parent = if chain_top == Some(u) {
            top_parent
        } else if let Some(group) = live.get(&u) {
            group.parent_id
        } else if chain_set.contains(&u) {
            tombs.get(&u)?.last_parent_id
        } else {
            return None;
        };
        path.push(u);
        cursor = next_parent;
    }
    None
}

fn find_oldest_edge(path: &[GroupId], attr_hlc: &AttrHlcMap) -> Option<(Hlc, GroupId)> {
    path.iter()
        .copied()
        .map(|u| (attr_hlc.get(AttrKey::GroupParent(u)).unwrap_or(Hlc::ZERO), u))
        .min()
}

fn place_group_at_root(
    snapshot: &DomainSliceSnapshot,
    attr_hlc: &AttrHlcMap,
    env: &CommandEnvelope,
    gid: GroupId,
) -> Option<(StateTransitionEffect, bool)> {
    let mut working_groups = snapshot.groups.clone();
    let mut moving = working_groups.remove(&gid)?;
    moving.parent_id = None;
    moving.updated_at = bump_updated_at(env.occurred_at, moving.created_at, moving.updated_at);
    let name_hlc = attr_hlc.get(AttrKey::GroupName(gid)).unwrap_or(Hlc::ZERO);
    let mut upserted_groups = BTreeMap::new();
    let collided = place_group_with_split(
        moving,
        name_hlc,
        &mut working_groups,
        attr_hlc,
        &mut upserted_groups,
    );
    Some((build_move_effect(upserted_groups, gid, env.hlc, Vec::new()), collided))
}

fn missing_group(gid: GroupId) -> AdjudicationOutcome {
    AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound {
        entity: EntityRef::Group(gid),
    })
}

fn exists_in_live_or_tombstone(
    gid: GroupId,
    snapshot: &DomainSliceSnapshot,
    tombstones: &TombstoneSet,
) -> bool {
    snapshot.groups.contains_key(&gid) || tombstones.rich_groups.contains_key(&gid)
}

/// Rule D-11(2) & Row 8: Adjudicate `MoveGroup` with zero-side-effect preconditions, virtual graph
/// cycle precheck (Branch 1 without zombie resurrection), and simultaneous-detach Branch 2.
pub(super) fn apply_move_group(
    snapshot: &DomainSliceSnapshot,
    attr_hlc: &AttrHlcMap,
    tombstones: &TombstoneSet,
    env: &CommandEnvelope,
    gid: GroupId,
    parent_id: Option<GroupId>,
) -> AdjudicationOutcome {
    // 1. Zero-side-effect State ③ hard preconditions (strictly before tombstone/stale/resurrection)
    if parent_id == Some(gid) {
        return AdjudicationOutcome::HardRejection(RejectionReason::CycleDetected);
    }
    if !exists_in_live_or_tombstone(gid, snapshot, tombstones) {
        return missing_group(gid);
    }
    if let Some(pid) = parent_id
        && !exists_in_live_or_tombstone(pid, snapshot, tombstones)
    {
        return missing_group(pid);
    }

    // 2. Own tombstone & stale/equal ParentRef HLC absorption (State ②, zero effect)
    if tombstones.rich_groups.contains_key(&gid) {
        return AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::DeleteWinsAbsorbed,
            effect: None,
        };
    }
    if attr_hlc.get(AttrKey::GroupParent(gid)).is_some_and(|cur| env.hlc <= cur) {
        return AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::StaleHlcAbsorbed,
            effect: None,
        };
    }

    // 3. Fast path for moving to root (`parent_id == None`)
    let Some(pid) = parent_id else {
        let Some((effect, collided)) = place_group_at_root(snapshot, attr_hlc, env, gid) else {
            return missing_group(gid);
        };
        return if collided {
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::NameSplit,
                effect: Some(effect),
            }
        } else {
            AdjudicationOutcome::OrthogonalMerge(effect)
        };
    };

    // 4a. Virtual graph cycle precheck (strictly before Rule G-8(2) tombstone resurrection)
    if let Some(virtual_path) =
        find_cycle_path(pid, gid, &snapshot.groups, Some(&tombstones.rich_groups))
        && let Some((u_min_hlc, u_min)) = find_oldest_edge(&virtual_path, attr_hlc)
        && (env.hlc, gid) < (u_min_hlc, u_min)
    {
        // Branch 1: incoming edge is oldest; promote gid to root without resurrecting parent chain
        let Some((effect, _collided)) = place_group_at_root(snapshot, attr_hlc, env, gid) else {
            return missing_group(gid);
        };
        return AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(effect),
        };
    }

    // 4b. Non-Branch-1: discover target parent tombstone chain first without premature placement,
    // then detach gid (and u_min if cyclic) strictly before placing resurrected & moved groups.
    let (chain_top_down, top_parent) =
        discover_group_resurrection_chain(pid, &snapshot.groups, &tombstones.rich_groups);
    let mut working_groups = snapshot.groups.clone();
    let mut removed_rich = Vec::new();
    let mut upserted_groups = BTreeMap::new();

    if let Some(live_path) = find_post_discovery_cycle_path(
        pid,
        gid,
        &snapshot.groups,
        &tombstones.rich_groups,
        &chain_top_down,
        top_parent,
    ) && let Some((_, u_min)) = find_oldest_edge(&live_path, attr_hlc)
    {
        // Branch 2: detach gid (and live u_min, if already live) BEFORE resurrecting chain_top_down
        // so vacated slots and resurrected u_min never cause ghost collisions or bystander splits.
        let Some(mut gid_snap) = working_groups.remove(&gid) else {
            return missing_group(gid);
        };
        let live_u_min_snap = working_groups.remove(&u_min);
        let mut u_min_placed = false;

        for (idx, x) in chain_top_down.into_iter().enumerate() {
            let Some(tomb) = tombstones.rich_groups.get(&x) else { continue };
            let restored_parent = if x == u_min {
                u_min_placed = true;
                None
            } else if idx == 0 {
                top_parent
            } else {
                tomb.last_parent_id
            };
            let restored = GroupSnapshot {
                id: x,
                parent_id: restored_parent,
                name: tomb.last_name.clone(),
                archive_state: tomb.last_archive_state,
                created_at: tomb.last_created_at,
                updated_at: tomb.last_updated_at,
            };
            let name_hlc = attr_hlc.get(AttrKey::GroupName(x)).unwrap_or(Hlc::ZERO);
            place_group_with_split(
                restored,
                name_hlc,
                &mut working_groups,
                attr_hlc,
                &mut upserted_groups,
            );
            removed_rich.push(x);
        }

        if let Some(mut u_min_snap) = live_u_min_snap {
            u_min_snap.parent_id = None;
            let u_min_name_hlc = attr_hlc.get(AttrKey::GroupName(u_min)).unwrap_or(Hlc::ZERO);
            place_group_with_split(
                u_min_snap,
                u_min_name_hlc,
                &mut working_groups,
                attr_hlc,
                &mut upserted_groups,
            );
            u_min_placed = true;
        }
        if !u_min_placed {
            return missing_group(u_min);
        }

        gid_snap.parent_id = Some(pid);
        gid_snap.updated_at =
            bump_updated_at(env.occurred_at, gid_snap.created_at, gid_snap.updated_at);
        let gid_name_hlc = attr_hlc.get(AttrKey::GroupName(gid)).unwrap_or(Hlc::ZERO);
        place_group_with_split(
            gid_snap,
            gid_name_hlc,
            &mut working_groups,
            attr_hlc,
            &mut upserted_groups,
        );

        let effect = build_move_effect(upserted_groups, gid, env.hlc, removed_rich);
        return AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(effect),
        };
    }

    // Acyclic move into Some(pid): detach gid from its old parent BEFORE resurrecting chain_top_down
    let Some(mut gid_snap) = working_groups.remove(&gid) else {
        return missing_group(gid);
    };
    let resurrected = !chain_top_down.is_empty();
    for (idx, x) in chain_top_down.into_iter().enumerate() {
        let Some(tomb) = tombstones.rich_groups.get(&x) else { continue };
        let restored = GroupSnapshot {
            id: x,
            parent_id: if idx == 0 { top_parent } else { tomb.last_parent_id },
            name: tomb.last_name.clone(),
            archive_state: tomb.last_archive_state,
            created_at: tomb.last_created_at,
            updated_at: tomb.last_updated_at,
        };
        let name_hlc = attr_hlc.get(AttrKey::GroupName(x)).unwrap_or(Hlc::ZERO);
        place_group_with_split(
            restored,
            name_hlc,
            &mut working_groups,
            attr_hlc,
            &mut upserted_groups,
        );
        removed_rich.push(x);
    }

    gid_snap.parent_id = Some(pid);
    gid_snap.updated_at =
        bump_updated_at(env.occurred_at, gid_snap.created_at, gid_snap.updated_at);
    let gid_name_hlc = attr_hlc.get(AttrKey::GroupName(gid)).unwrap_or(Hlc::ZERO);
    let collided = place_group_with_split(
        gid_snap,
        gid_name_hlc,
        &mut working_groups,
        attr_hlc,
        &mut upserted_groups,
    );
    let effect = build_move_effect(upserted_groups, gid, env.hlc, removed_rich);

    if resurrected {
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::GroupResurrection,
            effect: Some(effect),
        }
    } else if collided {
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::NameSplit,
            effect: Some(effect),
        }
    } else {
        AdjudicationOutcome::OrthogonalMerge(effect)
    }
}
