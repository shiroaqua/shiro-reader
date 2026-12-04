use std::collections::{HashMap, VecDeque};

use super::{
    entity::BookGroup,
    errors::GroupDomainError,
    value_objects::{GroupId, GroupName},
};

#[derive(Debug)]
pub struct GroupTree {
    groups: Vec<BookGroup>,
    by_id: HashMap<GroupId, usize>,
    children: HashMap<Option<GroupId>, Vec<usize>>,
}

impl GroupTree {
    pub fn new(groups: Vec<BookGroup>) -> Result<Self, GroupDomainError> {
        let mut by_id = HashMap::new();
        let mut children: HashMap<Option<GroupId>, Vec<usize>> = HashMap::new();
        for (index, group) in groups.iter().enumerate() {
            if !group.status().is_active() {
                return Err(GroupDomainError::InvalidTree);
            }
            if by_id.insert(group.id().clone(), index).is_some() {
                return Err(GroupDomainError::InvalidTree);
            }
            children
                .entry(group.parent_id().cloned())
                .or_default()
                .push(index);
        }
        if groups
            .iter()
            .filter_map(BookGroup::parent_id)
            .any(|id| !by_id.contains_key(id))
        {
            return Err(GroupDomainError::InvalidTree);
        }

        let mut pending = children.get(&None).cloned().unwrap_or_default();
        let mut visited = 0;
        while let Some(index) = pending.pop() {
            visited += 1;
            if let Some(indices) = children.get(&Some(groups[index].id().clone())) {
                pending.extend(indices);
            }
        }
        if visited != groups.len() {
            return Err(GroupDomainError::InvalidTree);
        }

        Ok(Self {
            groups,
            by_id,
            children,
        })
    }

    pub fn children_of(&self, parent_id: Option<&GroupId>) -> impl Iterator<Item = &BookGroup> {
        self.children
            .get(&parent_id.cloned())
            .into_iter()
            .flatten()
            .map(|index| &self.groups[*index])
    }

    pub fn group(&self, id: &GroupId) -> Option<&BookGroup> {
        self.by_id.get(id).map(|index| &self.groups[*index])
    }

    pub fn group_mut(&mut self, id: &GroupId) -> Option<&mut BookGroup> {
        self.by_id.get(id).map(|index| &mut self.groups[*index])
    }

    pub fn take_groups(self, ids: &[GroupId]) -> Result<Vec<BookGroup>, GroupDomainError> {
        let mut groups: Vec<Option<BookGroup>> = self.groups.into_iter().map(Some).collect();
        ids.iter()
            .map(|id| {
                let index = *self.by_id.get(id).ok_or(GroupDomainError::NotFound)?;
                groups[index].take().ok_or(GroupDomainError::NotFound)
            })
            .collect()
    }

    pub fn has_sibling_name(
        &self,
        parent_id: Option<&GroupId>,
        name: &GroupName,
        except_id: Option<&GroupId>,
    ) -> bool {
        self.children_of(parent_id)
            .any(|group| Some(group.id()) != except_id && group.name() == name)
    }

    pub fn plan_move(
        &self,
        id: &GroupId,
        parent_id: Option<&GroupId>,
    ) -> Result<GroupParentChange, GroupDomainError> {
        let source_index = *self.by_id.get(id).ok_or(GroupDomainError::NotFound)?;
        let parent_index = parent_id
            .map(|parent_id| {
                self.by_id
                    .get(parent_id)
                    .copied()
                    .ok_or(GroupDomainError::ParentNotFound)
            })
            .transpose()?;

        let group = &self.groups[source_index];
        if group.parent_id() == parent_id {
            return Err(GroupDomainError::InvalidMove);
        }

        let mut ancestor = parent_index;
        while let Some(index) = ancestor {
            if index == source_index {
                return Err(GroupDomainError::InvalidMove);
            }
            ancestor = self.groups[index]
                .parent_id()
                .and_then(|id| self.by_id.get(id).copied());
        }

        Ok(GroupParentChange {
            id: id.clone(),
            parent_id: parent_id.cloned(),
        })
    }

    pub fn plan_dissolve(&self, id: &GroupId) -> Result<GroupDissolvePlan, GroupDomainError> {
        let index = *self.by_id.get(id).ok_or(GroupDomainError::NotFound)?;
        let target_parent_id = self.groups[index].parent_id().cloned();
        let promoted_children = self
            .children_of(Some(id))
            .map(|child| GroupParentChange {
                id: child.id().clone(),
                parent_id: target_parent_id.clone(),
            })
            .collect();
        Ok(GroupDissolvePlan {
            removed_id: id.clone(),
            target_parent_id,
            promoted_children,
        })
    }

    /// Collects `root_id` followed by all of its active descendants.
    pub fn collect_subtree_ids(&self, root_id: &GroupId) -> Result<Vec<GroupId>, GroupDomainError> {
        let root_index = *self.by_id.get(root_id).ok_or(GroupDomainError::NotFound)?;
        let mut queue = VecDeque::from([root_index]);
        let mut subtree_ids = Vec::new();
        while let Some(index) = queue.pop_front() {
            let group_id = self.groups[index].id().clone();
            if let Some(child_indices) = self.children.get(&Some(group_id.clone())) {
                queue.extend(child_indices.iter().copied());
            }
            subtree_ids.push(group_id);
        }
        Ok(subtree_ids)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupParentChange {
    id: GroupId,
    parent_id: Option<GroupId>,
}

impl GroupParentChange {
    pub fn id(&self) -> &GroupId {
        &self.id
    }

    pub fn parent_id(&self) -> Option<&GroupId> {
        self.parent_id.as_ref()
    }

    pub fn into_parts(self) -> (GroupId, Option<GroupId>) {
        (self.id, self.parent_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupDissolvePlan {
    removed_id: GroupId,
    target_parent_id: Option<GroupId>,
    promoted_children: Vec<GroupParentChange>,
}

impl GroupDissolvePlan {
    pub fn removed_id(&self) -> &GroupId {
        &self.removed_id
    }

    pub fn target_parent_id(&self) -> Option<&GroupId> {
        self.target_parent_id.as_ref()
    }

    pub fn promoted_children(&self) -> &[GroupParentChange] {
        &self.promoted_children
    }

    pub fn into_parts(self) -> (GroupId, Option<GroupId>, Vec<GroupParentChange>) {
        (
            self.removed_id,
            self.target_parent_id,
            self.promoted_children,
        )
    }
}
