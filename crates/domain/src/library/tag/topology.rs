//! Flat in-memory topology tree for tags (`L1: domain::library::tag::topology`).
//!
//! Uses flat `BTreeMap` node storage and parent-to-children adjacency lists instead of
//! pointer trees.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::value_objects::TagId;

/// Minimal tag topology node for cycle checks and ancestor chain traversal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagTopoNode {
    pub id: TagId,
    pub parent_id: Option<TagId>,
}

/// Flat in-memory tag topology tree backed by `BTreeMap` and parent adjacency lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlatTagTree {
    nodes: BTreeMap<TagId, TagTopoNode>,
    children: HashMap<Option<TagId>, Vec<TagId>>,
}

impl FlatTagTree {
    pub fn from_nodes(nodes: impl IntoIterator<Item = TagTopoNode>) -> Self {
        let mut node_map = BTreeMap::new();
        for node in nodes {
            node_map.insert(node.id, node);
        }
        let mut children: HashMap<Option<TagId>, Vec<TagId>> = HashMap::new();
        for node in node_map.values() {
            children.entry(node.parent_id).or_default().push(node.id);
        }
        Self {
            nodes: node_map,
            children,
        }
    }

    pub fn get(&self, id: TagId) -> Option<&TagTopoNode> {
        self.nodes.get(&id)
    }

    pub fn children_of(&self, parent: Option<TagId>) -> &[TagId] {
        self.children.get(&parent).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn would_create_cycle(&self, tag_id: TagId, new_parent: Option<TagId>) -> bool {
        let mut visited = HashSet::new();
        let mut cursor = new_parent;
        while let Some(current) = cursor {
            if current == tag_id {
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

    pub fn ancestors_with_guard(&self, start: Option<TagId>) -> Vec<TagId> {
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
