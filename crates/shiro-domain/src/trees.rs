//! Flat in-memory topology trees for groups and tags (`L1: shiro-domain::trees`).
//!
//! Uses flat `BTreeMap` node storage and parent-to-children adjacency lists instead of
//! pointer trees (`VETO-6.1`, `VETO-6.5`).

use std::collections::{BTreeMap, HashMap};

use crate::{GroupId, TagId};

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
        let _ = nodes;
        todo!()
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
        let _ = (start_group, book_archived);
        todo!()
    }

    pub fn would_create_cycle(&self, group_id: GroupId, new_parent: Option<GroupId>) -> bool {
        let _ = (group_id, new_parent);
        todo!()
    }

    pub fn ancestors_with_guard(&self, start: Option<GroupId>) -> Vec<GroupId> {
        let _ = start;
        todo!()
    }
}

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
        let _ = nodes;
        todo!()
    }

    pub fn get(&self, id: TagId) -> Option<&TagTopoNode> {
        self.nodes.get(&id)
    }

    pub fn children_of(&self, parent: Option<TagId>) -> &[TagId] {
        self.children.get(&parent).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn would_create_cycle(&self, tag_id: TagId, new_parent: Option<TagId>) -> bool {
        let _ = (tag_id, new_parent);
        todo!()
    }

    pub fn ancestors_with_guard(&self, start: Option<TagId>) -> Vec<TagId> {
        let _ = start;
        todo!()
    }
}
