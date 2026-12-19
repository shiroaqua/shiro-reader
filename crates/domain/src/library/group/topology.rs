//! Flat in-memory topology tree for groups (`L1: domain::library::group::topology`).
//!
//! Uses flat `BTreeMap` node storage and parent-to-children adjacency lists instead of
//! pointer trees.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::value_objects::GroupId;

/// Minimal group topology node for cycle checks and effective-archive computation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupTopoNode {
    pub id: GroupId,
    pub parent_id: Option<GroupId>,
    pub archived: bool,
}

/// Flat in-memory group topology tree backed by `BTreeMap` and parent adjacency lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlatGroupTree {
    nodes: BTreeMap<GroupId, GroupTopoNode>,
    children: HashMap<Option<GroupId>, Vec<GroupId>>,
}

impl FlatGroupTree {
    pub fn from_nodes(nodes: impl IntoIterator<Item = GroupTopoNode>) -> Self {
        let mut node_map = BTreeMap::new();
        for node in nodes {
            node_map.insert(node.id, node);
        }
        let mut children: HashMap<Option<GroupId>, Vec<GroupId>> = HashMap::new();
        for node in node_map.values() {
            children.entry(node.parent_id).or_default().push(node.id);
        }
        Self {
            nodes: node_map,
            children,
        }
    }

    pub fn get(&self, id: GroupId) -> Option<&GroupTopoNode> {
        self.nodes.get(&id)
    }

    pub fn children_of(&self, parent: Option<GroupId>) -> &[GroupId] {
        self.children.get(&parent).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn is_effective_archived(
        &self,
        start_group: Option<GroupId>,
        book_archived: bool,
    ) -> bool {
        if book_archived {
            return true;
        }
        let mut visited = HashSet::new();
        let mut cursor = start_group;
        while let Some(id) = cursor {
            if !visited.insert(id) {
                break;
            }
            let Some(node) = self.nodes.get(&id) else {
                break;
            };
            if node.archived {
                return true;
            }
            cursor = node.parent_id;
        }
        false
    }

    pub fn would_create_cycle(&self, group_id: GroupId, new_parent: Option<GroupId>) -> bool {
        let mut visited = HashSet::new();
        let mut cursor = new_parent;
        while let Some(current) = cursor {
            if current == group_id {
                return true;
            }
            if !visited.insert(current) {
                break;
            }
            let Some(node) = self.nodes.get(&current) else {
                break;
            };
            cursor = node.parent_id;
        }
        false
    }

    pub fn ancestors_with_guard(&self, start: Option<GroupId>) -> Vec<GroupId> {
        let mut ancestors = Vec::new();
        let mut visited = HashSet::new();
        let mut cursor = start;
        while let Some(id) = cursor {
            if !visited.insert(id) {
                break;
            }
            let Some(node) = self.nodes.get(&id) else {
                break;
            };
            ancestors.push(id);
            cursor = node.parent_id;
        }
        ancestors
    }
}
