use entity_derive::Entity;
use jiff::Timestamp;

use super::{
    errors::GroupDomainError,
    value_objects::{GroupId, GroupName, GroupStatus},
};

#[derive(Debug, Clone, PartialEq, Eq, Entity)]
pub struct BookGroup {
    #[key]
    id: GroupId,
    name: GroupName,
    parent_id: Option<GroupId>,
    created_at: Timestamp,
    updated_at: Timestamp,
    archived_at: Option<Timestamp>,
    archived_root_group_id: Option<GroupId>,
}

impl BookGroup {
    pub fn new(
        id: GroupId,
        name: GroupName,
        parent_id: Option<GroupId>,
    ) -> Result<Self, GroupDomainError> {
        if parent_id.as_ref() == Some(&id) {
            return Err(GroupDomainError::InvalidMove);
        }
        let created_at = Timestamp::now();
        Ok(Self {
            id,
            name,
            parent_id,
            created_at,
            updated_at: created_at,
            archived_at: None,
            archived_root_group_id: None,
        })
    }

    pub fn reconstruct(
        id: GroupId,
        name: GroupName,
        parent_id: Option<GroupId>,
        created_at: Timestamp,
        updated_at: Timestamp,
        archived_at: Option<Timestamp>,
        archived_root_group_id: Option<GroupId>,
    ) -> Result<Self, GroupDomainError> {
        if parent_id.as_ref() == Some(&id)
            || (archived_at.is_none() && archived_root_group_id.is_some())
            || archived_root_group_id.as_ref() == Some(&id)
        {
            return Err(GroupDomainError::InvalidTree);
        }
        Ok(Self {
            id,
            name,
            parent_id,
            created_at,
            updated_at,
            archived_at,
            archived_root_group_id,
        })
    }

    pub fn id(&self) -> &GroupId {
        &self.id
    }

    pub fn name(&self) -> &GroupName {
        &self.name
    }

    pub fn parent_id(&self) -> Option<&GroupId> {
        self.parent_id.as_ref()
    }

    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub const fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub const fn archived_at(&self) -> Option<Timestamp> {
        self.archived_at
    }

    pub fn archived_root_group_id(&self) -> Option<&GroupId> {
        self.archived_root_group_id.as_ref()
    }

    pub fn status(&self) -> GroupStatus {
        match self.archived_at {
            Some(archived_at) => GroupStatus::Archived {
                archived_at,
                archived_root_group_id: self.archived_root_group_id.clone(),
            },
            None => GroupStatus::Active,
        }
    }

    pub fn rename(&mut self, name: GroupName) -> Result<BookGroupChange<'_>, GroupDomainError> {
        if !self.status().is_active() {
            return Err(GroupDomainError::AlreadyArchived);
        }
        if self.name == name {
            return Err(GroupDomainError::NameUnchanged);
        }
        self.name = name;
        self.updated_at = Timestamp::now();
        Ok(BookGroupChange::new(
            self,
            BookGroupFields::NAME | BookGroupFields::UPDATED_AT,
        ))
    }

    pub fn change_parent(
        &mut self,
        parent_id: Option<GroupId>,
    ) -> Result<BookGroupChange<'_>, GroupDomainError> {
        if !self.status().is_active() {
            return Err(GroupDomainError::AlreadyArchived);
        }
        if self.parent_id == parent_id || parent_id.as_ref() == Some(&self.id) {
            return Err(GroupDomainError::InvalidMove);
        }
        self.parent_id = parent_id;
        self.updated_at = Timestamp::now();
        Ok(BookGroupChange::new(
            self,
            BookGroupFields::PARENT_ID | BookGroupFields::UPDATED_AT,
        ))
    }

    /// Updates `parent_id` for an independently archived group when its parent group is dissolved or purged.
    pub fn reparent_while_archived(
        &mut self,
        parent_id: Option<GroupId>,
    ) -> Result<BookGroupChange<'_>, GroupDomainError> {
        if self.archived_at.is_none() {
            return Err(GroupDomainError::NotArchived);
        }
        if self.archived_root_group_id.is_some() {
            return Err(GroupDomainError::ArchivedWithParent);
        }
        if parent_id.as_ref() == Some(&self.id) {
            return Err(GroupDomainError::InvalidMove);
        }
        if self.parent_id == parent_id {
            return Ok(BookGroupChange::new(self, BookGroupFields::empty()));
        }
        self.parent_id = parent_id;
        self.updated_at = Timestamp::now();
        Ok(BookGroupChange::new(
            self,
            BookGroupFields::PARENT_ID | BookGroupFields::UPDATED_AT,
        ))
    }

    pub fn archive(
        &mut self,
        now: Timestamp,
        archived_root_group_id: Option<GroupId>,
    ) -> Result<BookGroupChange<'_>, GroupDomainError> {
        if !self.status().is_active() {
            return Err(GroupDomainError::AlreadyArchived);
        }
        if archived_root_group_id.as_ref() == Some(&self.id) {
            return Err(GroupDomainError::InvalidTree);
        }
        self.archived_at = Some(now);
        self.archived_root_group_id = archived_root_group_id;
        self.updated_at = now;
        Ok(BookGroupChange::new(
            self,
            BookGroupFields::ARCHIVED_AT
                | BookGroupFields::ARCHIVED_ROOT_GROUP_ID
                | BookGroupFields::UPDATED_AT,
        ))
    }

    pub fn restore(
        &mut self,
        name: GroupName,
        parent_id: Option<GroupId>,
        now: Timestamp,
    ) -> Result<BookGroupChange<'_>, GroupDomainError> {
        if self.archived_at.is_none() {
            return Err(GroupDomainError::NotArchived);
        }
        if self.archived_root_group_id.is_some() {
            return Err(GroupDomainError::ArchivedWithParent);
        }
        if parent_id.as_ref() == Some(&self.id) {
            return Err(GroupDomainError::InvalidMove);
        }
        let mut fields = BookGroupFields::ARCHIVED_AT
            | BookGroupFields::ARCHIVED_ROOT_GROUP_ID
            | BookGroupFields::UPDATED_AT;
        if self.name != name {
            self.name = name;
            fields |= BookGroupFields::NAME;
        }
        if self.parent_id != parent_id {
            self.parent_id = parent_id;
            fields |= BookGroupFields::PARENT_ID;
        }
        self.archived_at = None;
        self.archived_root_group_id = None;
        self.updated_at = now;
        Ok(BookGroupChange::new(self, fields))
    }

    pub fn restore_with_root(
        &mut self,
        expected_root_id: &GroupId,
        now: Timestamp,
    ) -> Result<BookGroupChange<'_>, GroupDomainError> {
        if self.archived_at.is_none() {
            return Err(GroupDomainError::NotArchived);
        }
        if self.archived_root_group_id.as_ref() != Some(expected_root_id) {
            return Err(GroupDomainError::InvalidTree);
        }
        self.archived_at = None;
        self.archived_root_group_id = None;
        self.updated_at = now;
        Ok(BookGroupChange::new(
            self,
            BookGroupFields::ARCHIVED_AT
                | BookGroupFields::ARCHIVED_ROOT_GROUP_ID
                | BookGroupFields::UPDATED_AT,
        ))
    }
}
