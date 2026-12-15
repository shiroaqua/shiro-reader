use std::collections::{BTreeMap, BTreeSet};

use shiro_domain::{GroupId, GroupName, GroupSnapshot};
use shiro_protocol::{AttrKey, Hlc, RichGroupTombstone};

use super::name_split::resolve_name_collision;
use crate::AttrHlcMap;

fn to_group_name(raw: String, fallback: GroupName) -> GroupName {
    match GroupName::parse(raw) { Ok(name) => name, Err(_) => fallback }
}

/// Rule G-7(2): Place a group with deterministic cascading name split, preserving bystanders.
pub(super) fn place_group_with_split(
    mut group: GroupSnapshot,
    name_hlc: Hlc,
    working_groups: &mut BTreeMap<GroupId, GroupSnapshot>,
    attr_hlc: &AttrHlcMap,
    upserted_groups: &mut BTreeMap<GroupId, GroupSnapshot>,
) -> bool {
    let siblings: Vec<(GroupId, Hlc, String)> = working_groups
        .values()
        .filter(|s| s.parent_id == group.parent_id && s.id != group.id)
        .map(|s| (s.id, attr_hlc.get(AttrKey::GroupName(s.id)).unwrap_or(Hlc::ZERO), s.name.as_str().to_owned()))
        .collect();
    let split = resolve_name_collision(group.id, name_hlc, group.name.as_str(), &siblings);
    group.name = to_group_name(split.target_name, group.name);
    working_groups.insert(group.id, group.clone());
    upserted_groups.insert(group.id, group);
    for (bumped_id, bumped_name) in split.bumped {
        if let Some(existing) = working_groups.get_mut(&bumped_id) {
            existing.name = to_group_name(bumped_name, existing.name.clone());
            upserted_groups.insert(bumped_id, existing.clone());
        }
    }
    split.collided
}

/// Rule G-8(2): Discover a `RichGroupTombstone` resurrection chain top-down with cycle guard
/// without mutating `live_groups` or performing sibling name placement.
/// Returns `(chain_top_down, top_parent)`.
pub(super) fn discover_group_resurrection_chain(
    target_gid: GroupId,
    live_groups: &BTreeMap<GroupId, GroupSnapshot>,
    rich_tombstones: &BTreeMap<GroupId, RichGroupTombstone>,
) -> (Vec<GroupId>, Option<GroupId>) {
    if live_groups.contains_key(&target_gid) || !rich_tombstones.contains_key(&target_gid) {
        return (Vec::new(), None);
    }
    let (mut chain, mut visited, mut cursor, mut top_parent) =
        (Vec::new(), BTreeSet::new(), Some(target_gid), None);
    while let Some(gid) = cursor {
        if live_groups.contains_key(&gid) {
            top_parent = Some(gid);
            break;
        }
        if !visited.insert(gid) {
            top_parent = None;
            break;
        }
        let Some(tomb) = rich_tombstones.get(&gid) else {
            top_parent = None;
            break;
        };
        chain.push(gid);
        cursor = tomb.last_parent_id;
    }
    chain.reverse();
    (chain, top_parent)
}

/// Rule G-8(2): Recursively resurrect a `RichGroupTombstone` chain top-down with cycle guard.
pub(super) fn resurrect_group_chain(
    target_gid: GroupId,
    working_groups: &mut BTreeMap<GroupId, GroupSnapshot>,
    attr_hlc: &AttrHlcMap,
    rich_tombstones: &BTreeMap<GroupId, RichGroupTombstone>,
    removed_rich: &mut Vec<GroupId>,
    upserted_groups: &mut BTreeMap<GroupId, GroupSnapshot>,
) -> bool {
    let (chain_top_down, top_parent) =
        discover_group_resurrection_chain(target_gid, working_groups, rich_tombstones);
    if chain_top_down.is_empty() {
        return false;
    }
    for (idx, gid) in chain_top_down.into_iter().enumerate() {
        let Some(tomb) = rich_tombstones.get(&gid) else { continue };
        let restored = GroupSnapshot {
            id: gid,
            parent_id: if idx == 0 { top_parent } else { tomb.last_parent_id },
            name: tomb.last_name.clone(),
            archive_state: tomb.last_archive_state,
            created_at: tomb.last_created_at,
            updated_at: tomb.last_updated_at,
        };
        let name_hlc = attr_hlc.get(AttrKey::GroupName(gid)).unwrap_or(Hlc::ZERO);
        place_group_with_split(restored, name_hlc, working_groups, attr_hlc, upserted_groups);
        removed_rich.push(gid);
    }
    true
}
