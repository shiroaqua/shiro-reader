use blake3::Hash;
use entity_derive::Entity;
use jiff::Timestamp;

use crate::domain::library::{
    book::{
        errors::{BookDomainError, BookMetadataDomainError, BookmarkDomainError},
        locator::{BookProgression, BookmarkLocator},
        value_objects::{
            BookAuthor, BookDescription, BookHash, BookId, BookIdentifier, BookLanguage,
            BookPublishedDate, BookPublisher, BookStatus, BookSubtitle, BookSyncState, BookTitle,
            BookType, BookmarkId, BookmarkLabel,
        },
    },
    group::value_objects::GroupId,
};

#[derive(Debug, Clone, PartialEq, Eq, Entity)]
pub struct Book {
    #[key]
    id: BookId,
    title: BookTitle,
    hash: BookHash,
    book_type: BookType,
    file_size: u64,
    sync_state: BookSyncState,
    group_id: Option<GroupId>,
    created_at: Timestamp,
    updated_at: Timestamp,
    archived_at: Option<Timestamp>,
    archived_root_group_id: Option<GroupId>,
}

impl Book {
    pub fn new(
        id: BookId,
        title: BookTitle,
        hash: BookHash,
        book_type: BookType,
        file_size: u64,
        sync_state: BookSyncState,
        group_id: Option<GroupId>,
    ) -> Self {
        let created_at = Timestamp::now();
        Self {
            id,
            title,
            hash,
            book_type,
            file_size,
            sync_state,
            group_id,
            created_at,
            updated_at: created_at,
            archived_at: None,
            archived_root_group_id: None,
        }
    }

    pub fn new_local(
        id: BookId,
        title: BookTitle,
        hash: BookHash,
        book_type: BookType,
        file_size: u64,
    ) -> Self {
        Self::new(
            id,
            title,
            hash,
            book_type,
            file_size,
            BookSyncState::LocalOnly,
            None,
        )
    }

    pub fn new_cloud_synced(
        id: BookId,
        title: BookTitle,
        hash: BookHash,
        book_type: BookType,
        file_size: u64,
    ) -> Self {
        Self::new(
            id,
            title,
            hash,
            book_type,
            file_size,
            BookSyncState::CloudSynced,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub const fn reconstruct(
        id: BookId,
        title: BookTitle,
        hash: BookHash,
        book_type: BookType,
        file_size: u64,
        sync_state: BookSyncState,
        group_id: Option<GroupId>,
        created_at: Timestamp,
        updated_at: Timestamp,
        archived_at: Option<Timestamp>,
        archived_root_group_id: Option<GroupId>,
    ) -> Self {
        Self {
            id,
            title,
            hash,
            book_type,
            file_size,
            sync_state,
            group_id,
            created_at,
            updated_at,
            archived_at,
            archived_root_group_id,
        }
    }

    pub fn id(&self) -> &BookId {
        &self.id
    }

    pub fn title(&self) -> &BookTitle {
        &self.title
    }

    pub fn hash(&self) -> &Hash {
        self.hash.as_hash()
    }

    pub fn book_hash(&self) -> &BookHash {
        &self.hash
    }

    pub const fn book_type(&self) -> BookType {
        self.book_type
    }

    pub const fn file_size(&self) -> u64 {
        self.file_size
    }

    pub const fn sync_state(&self) -> BookSyncState {
        self.sync_state
    }

    pub fn group_id(&self) -> Option<&GroupId> {
        self.group_id.as_ref()
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn archived_at(&self) -> Option<Timestamp> {
        self.archived_at
    }

    pub fn archived_root_group_id(&self) -> Option<&GroupId> {
        self.archived_root_group_id.as_ref()
    }

    pub fn status(&self) -> BookStatus {
        match self.archived_at {
            Some(archived_at) => BookStatus::Archived { archived_at },
            None => BookStatus::Active,
        }
    }

    pub fn mark_cloud_synced(&mut self) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookDomainError::AlreadyArchived);
        }
        if self.sync_state == BookSyncState::CloudSynced {
            return Ok(BookChange::new(self, BookFields::empty()));
        }
        self.sync_state = BookSyncState::CloudSynced;
        self.updated_at = Timestamp::now();
        Ok(BookChange::new(
            self,
            BookFields::SYNC_STATE | BookFields::UPDATED_AT,
        ))
    }

    pub fn mark_local_only(&mut self) -> BookChange<'_> {
        if self.sync_state == BookSyncState::LocalOnly {
            return BookChange::new(self, BookFields::empty());
        }
        self.sync_state = BookSyncState::LocalOnly;
        self.updated_at = Timestamp::now();
        BookChange::new(self, BookFields::SYNC_STATE | BookFields::UPDATED_AT)
    }

    pub fn move_to_group(&mut self, group_id: Option<GroupId>) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookDomainError::AlreadyArchived);
        }
        if self.group_id == group_id {
            return Ok(BookChange::new(self, BookFields::empty()));
        }
        self.group_id = group_id;
        self.updated_at = Timestamp::now();
        Ok(BookChange::new(
            self,
            BookFields::GROUP_ID | BookFields::UPDATED_AT,
        ))
    }

    /// Updates `group_id` for an independently archived book when its parent group is dissolved or purged.
    pub fn reparent_while_archived(
        &mut self,
        group_id: Option<GroupId>,
    ) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() == BookStatus::Active {
            return Err(BookDomainError::NotArchived);
        }
        if self.archived_root_group_id.is_some() {
            return Err(BookDomainError::ArchivedWithGroup);
        }
        if self.group_id == group_id {
            return Ok(BookChange::new(self, BookFields::empty()));
        }
        self.group_id = group_id;
        self.updated_at = Timestamp::now();
        Ok(BookChange::new(
            self,
            BookFields::GROUP_ID | BookFields::UPDATED_AT,
        ))
    }

    pub fn archive(&mut self) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookDomainError::AlreadyArchived);
        }
        let now = Timestamp::now();
        self.archived_at = Some(now);
        self.archived_root_group_id = None;
        self.updated_at = now;
        Ok(BookChange::new(
            self,
            BookFields::ARCHIVED_AT | BookFields::ARCHIVED_ROOT_GROUP_ID | BookFields::UPDATED_AT,
        ))
    }

    pub fn archive_with_group(
        &mut self,
        root_group_id: GroupId,
        now: Timestamp,
    ) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookDomainError::AlreadyArchived);
        }
        self.archived_at = Some(now);
        self.archived_root_group_id = Some(root_group_id);
        self.updated_at = now;
        Ok(BookChange::new(
            self,
            BookFields::ARCHIVED_AT | BookFields::ARCHIVED_ROOT_GROUP_ID | BookFields::UPDATED_AT,
        ))
    }

    pub fn restore(
        &mut self,
        title: BookTitle,
        group_id: Option<GroupId>,
    ) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() == BookStatus::Active {
            return Err(BookDomainError::NotArchived);
        }
        if self.archived_root_group_id.is_some() {
            return Err(BookDomainError::ArchivedWithGroup);
        }
        let mut fields = BookFields::ARCHIVED_AT | BookFields::UPDATED_AT;
        if self.title != title {
            self.title = title;
            fields |= BookFields::TITLE;
        }
        if self.group_id != group_id {
            self.group_id = group_id;
            fields |= BookFields::GROUP_ID;
        }
        self.archived_at = None;
        self.archived_root_group_id = None;
        self.updated_at = Timestamp::now();
        Ok(BookChange::new(self, fields))
    }

    pub fn restore_with_group(
        &mut self,
        expected_root_group_id: &GroupId,
        now: Timestamp,
    ) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() == BookStatus::Active {
            return Err(BookDomainError::NotArchived);
        }
        if self.archived_root_group_id.as_ref() != Some(expected_root_group_id) {
            return Err(BookDomainError::NotArchived);
        }
        self.archived_at = None;
        self.archived_root_group_id = None;
        self.updated_at = now;
        Ok(BookChange::new(
            self,
            BookFields::ARCHIVED_AT | BookFields::ARCHIVED_ROOT_GROUP_ID | BookFields::UPDATED_AT,
        ))
    }

    pub fn rename(&mut self, new_title: BookTitle) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookDomainError::AlreadyArchived);
        }
        if self.title == new_title {
            return Err(BookDomainError::TitleUnchanged);
        }

        self.title = new_title;
        self.updated_at = Timestamp::now();
        Ok(BookChange::new(
            self,
            BookFields::TITLE | BookFields::UPDATED_AT,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Entity)]
pub struct BookMetadata {
    #[key]
    book_id: BookId,
    subtitle: Option<BookSubtitle>,
    authors: Vec<BookAuthor>,
    publisher: Option<BookPublisher>,
    published_date: Option<BookPublishedDate>,
    language: Option<BookLanguage>,
    description: Option<BookDescription>,
    identifier: Option<BookIdentifier>,
    page_count: Option<u32>,
    created_at: Timestamp,
    updated_at: Timestamp,
    archived_at: Option<Timestamp>,
}

impl BookMetadata {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        book_id: BookId,
        subtitle: Option<BookSubtitle>,
        authors: Vec<BookAuthor>,
        publisher: Option<BookPublisher>,
        published_date: Option<BookPublishedDate>,
        language: Option<BookLanguage>,
        description: Option<BookDescription>,
        identifier: Option<BookIdentifier>,
        page_count: Option<u32>,
    ) -> Self {
        let created_at = Timestamp::now();
        Self {
            book_id,
            subtitle,
            authors,
            publisher,
            published_date,
            language,
            description,
            identifier,
            page_count,
            created_at,
            updated_at: created_at,
            archived_at: None,
        }
    }

    pub fn empty(book_id: BookId) -> Self {
        Self::new(
            book_id,
            None,
            Vec::new(),
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub const fn reconstruct(
        book_id: BookId,
        subtitle: Option<BookSubtitle>,
        authors: Vec<BookAuthor>,
        publisher: Option<BookPublisher>,
        published_date: Option<BookPublishedDate>,
        language: Option<BookLanguage>,
        description: Option<BookDescription>,
        identifier: Option<BookIdentifier>,
        page_count: Option<u32>,
        created_at: Timestamp,
        updated_at: Timestamp,
        archived_at: Option<Timestamp>,
    ) -> Self {
        Self {
            book_id,
            subtitle,
            authors,
            publisher,
            published_date,
            language,
            description,
            identifier,
            page_count,
            created_at,
            updated_at,
            archived_at,
        }
    }

    pub fn book_id(&self) -> &BookId {
        &self.book_id
    }

    pub fn subtitle(&self) -> Option<&BookSubtitle> {
        self.subtitle.as_ref()
    }

    pub fn authors(&self) -> &[BookAuthor] {
        &self.authors
    }

    pub fn publisher(&self) -> Option<&BookPublisher> {
        self.publisher.as_ref()
    }

    pub fn published_date(&self) -> Option<BookPublishedDate> {
        self.published_date
    }

    pub fn language(&self) -> Option<&BookLanguage> {
        self.language.as_ref()
    }

    pub fn description(&self) -> Option<&BookDescription> {
        self.description.as_ref()
    }

    pub fn identifier(&self) -> Option<&BookIdentifier> {
        self.identifier.as_ref()
    }

    pub const fn page_count(&self) -> Option<u32> {
        self.page_count
    }

    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn archived_at(&self) -> Option<Timestamp> {
        self.archived_at
    }

    pub fn status(&self) -> BookStatus {
        match self.archived_at {
            Some(archived_at) => BookStatus::Archived { archived_at },
            None => BookStatus::Active,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn edit(
        &mut self,
        subtitle: Option<BookSubtitle>,
        authors: Vec<BookAuthor>,
        publisher: Option<BookPublisher>,
        published_date: Option<BookPublishedDate>,
        language: Option<BookLanguage>,
        description: Option<BookDescription>,
        identifier: Option<BookIdentifier>,
    ) -> Result<Option<BookMetadataChange<'_>>, BookMetadataDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookMetadataDomainError::AlreadyArchived);
        }
        if !authors.is_empty() {
            BookAuthor::validate_list(&authors)?;
        }

        let mut fields = BookMetadataFields::empty();
        if self.subtitle != subtitle {
            fields |= BookMetadataFields::SUBTITLE;
        }
        if self.authors != authors {
            fields |= BookMetadataFields::AUTHORS;
        }
        if self.publisher != publisher {
            fields |= BookMetadataFields::PUBLISHER;
        }
        if self.published_date != published_date {
            fields |= BookMetadataFields::PUBLISHED_DATE;
        }
        if self.language != language {
            fields |= BookMetadataFields::LANGUAGE;
        }
        if self.description != description {
            fields |= BookMetadataFields::DESCRIPTION;
        }
        if self.identifier != identifier {
            fields |= BookMetadataFields::IDENTIFIER;
        }
        if fields.is_empty() {
            return Ok(None);
        }

        self.subtitle = subtitle;
        self.authors = authors;
        self.publisher = publisher;
        self.published_date = published_date;
        self.language = language;
        self.description = description;
        self.identifier = identifier;
        self.updated_at = Timestamp::now();
        fields |= BookMetadataFields::UPDATED_AT;
        Ok(Some(BookMetadataChange::new(self, fields)))
    }

    pub fn archive(&mut self) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookMetadataDomainError::AlreadyArchived);
        }
        let now = Timestamp::now();
        self.archived_at = Some(now);
        self.updated_at = now;
        Ok(BookMetadataChange::new(
            self,
            BookMetadataFields::ARCHIVED_AT | BookMetadataFields::UPDATED_AT,
        ))
    }

    pub fn restore(&mut self) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        if self.status() == BookStatus::Active {
            return Err(BookMetadataDomainError::NotArchived);
        }
        self.archived_at = None;
        self.updated_at = Timestamp::now();
        Ok(BookMetadataChange::new(
            self,
            BookMetadataFields::ARCHIVED_AT | BookMetadataFields::UPDATED_AT,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Entity)]
pub struct Bookmark {
    #[key]
    id: BookmarkId,
    book_id: BookId,
    locator: BookmarkLocator,
    progression: Option<BookProgression>,
    label: Option<BookmarkLabel>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl Bookmark {
    pub fn new(
        id: BookmarkId,
        book_id: BookId,
        locator: BookmarkLocator,
        progression: Option<BookProgression>,
        label: Option<BookmarkLabel>,
    ) -> Result<Self, BookDomainError> {
        locator.validate()?;
        let now = Timestamp::now();
        Ok(Self {
            id,
            book_id,
            locator,
            progression,
            label,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn reconstruct(
        id: BookmarkId,
        book_id: BookId,
        locator: BookmarkLocator,
        progression: Option<BookProgression>,
        label: Option<BookmarkLabel>,
        created_at: Timestamp,
        updated_at: Timestamp,
    ) -> Result<Self, BookDomainError> {
        locator.validate()?;
        Ok(Self {
            id,
            book_id,
            locator,
            progression,
            label,
            created_at,
            updated_at,
        })
    }

    pub fn id(&self) -> &BookmarkId {
        &self.id
    }

    pub fn book_id(&self) -> &BookId {
        &self.book_id
    }

    pub fn locator(&self) -> &BookmarkLocator {
        &self.locator
    }

    pub const fn progression(&self) -> Option<BookProgression> {
        self.progression
    }

    pub fn label(&self) -> Option<&BookmarkLabel> {
        self.label.as_ref()
    }

    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub const fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn set_label(
        &mut self,
        label: Option<BookmarkLabel>,
    ) -> Result<BookmarkChange<'_>, BookmarkDomainError> {
        if self.label == label {
            return Err(BookmarkDomainError::LabelUnchanged);
        }
        self.label = label;
        self.updated_at = Timestamp::now();
        Ok(BookmarkChange::new(
            self,
            BookmarkFields::LABEL | BookmarkFields::UPDATED_AT,
        ))
    }

    pub fn change_label(
        &mut self,
        label: BookmarkLabel,
    ) -> Result<BookmarkChange<'_>, BookmarkDomainError> {
        self.set_label(Some(label))
    }

    pub fn clear_label(&mut self) -> Result<BookmarkChange<'_>, BookmarkDomainError> {
        self.set_label(None)
    }
}

