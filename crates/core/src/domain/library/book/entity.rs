use blake3::Hash;
use entity_derive::Entity;
use jiff::Timestamp;

use crate::domain::library::book::{
    errors::{BookDomainError, BookMetadataDomainError, BookmarkDomainError},
    locator::{BookProgression, BookmarkLocator},
    value_objects::{
        BookAuthor, BookDescription, BookHash, BookId, BookIdentifier, BookLanguage,
        BookPublishedDate, BookPublisher, BookStatus, BookSubtitle, BookTitle, BookmarkId,
        BookmarkLabel,
    },
};

#[derive(Debug, Clone, PartialEq, Eq, Entity)]
pub struct Book {
    #[key]
    id: BookId,
    title: BookTitle,
    hash: BookHash,
    created_at: Timestamp,
    updated_at: Timestamp,
    archived_at: Option<Timestamp>,
}

impl Book {
    pub fn new(id: BookId, title: BookTitle, hash: BookHash) -> Self {
        let created_at = Timestamp::now();
        Self {
            id,
            title,
            hash,
            created_at,
            updated_at: created_at,
            archived_at: None,
        }
    }

    pub const fn reconstruct(
        id: BookId,
        title: BookTitle,
        hash: BookHash,
        created_at: Timestamp,
        updated_at: Timestamp,
        archived_at: Option<Timestamp>,
    ) -> Self {
        Self {
            id,
            title,
            hash,
            created_at,
            updated_at,
            archived_at,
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

    pub fn archive(&mut self) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookDomainError::AlreadyArchived);
        }
        let now = Timestamp::now();
        self.archived_at = Some(now);
        self.updated_at = now;
        Ok(BookChange::new(
            self,
            BookFields::ARCHIVED_AT | BookFields::UPDATED_AT,
        ))
    }

    pub fn restore(&mut self, title: BookTitle) -> Result<BookChange<'_>, BookDomainError> {
        if self.status() == BookStatus::Active {
            return Err(BookDomainError::NotArchived);
        }
        let mut fields = BookFields::ARCHIVED_AT | BookFields::UPDATED_AT;
        if self.title != title {
            self.title = title;
            fields |= BookFields::TITLE;
        }
        self.archived_at = None;
        self.updated_at = Timestamp::now();
        Ok(BookChange::new(self, fields))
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
            created_at,
            updated_at: created_at,
            archived_at: None,
        }
    }

    pub fn empty(book_id: BookId) -> Self {
        Self::new(book_id, None, Vec::new(), None, None, None, None, None)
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

    fn update_optional_field<T: PartialEq>(
        &mut self,
        slot: impl FnOnce(&mut Self) -> &mut Option<T>,
        value: Option<T>,
        field: BookMetadataFields,
        unchanged: BookMetadataDomainError,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookMetadataDomainError::AlreadyArchived);
        }
        let target = slot(self);
        if *target == value {
            return Err(unchanged);
        }
        *target = value;
        self.updated_at = Timestamp::now();
        Ok(BookMetadataChange::new(
            self,
            field | BookMetadataFields::UPDATED_AT,
        ))
    }

    pub fn change_subtitle(
        &mut self,
        subtitle: BookSubtitle,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.subtitle,
            Some(subtitle),
            BookMetadataFields::SUBTITLE,
            BookMetadataDomainError::SubtitleUnchanged,
        )
    }

    pub fn clear_subtitle(&mut self) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.subtitle,
            None,
            BookMetadataFields::SUBTITLE,
            BookMetadataDomainError::SubtitleUnchanged,
        )
    }

    pub fn change_authors(
        &mut self,
        authors: Vec<BookAuthor>,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookMetadataDomainError::AlreadyArchived);
        }
        BookAuthor::validate_list(&authors)?;
        if self.authors == authors {
            return Err(BookMetadataDomainError::AuthorsUnchanged);
        }
        self.authors = authors;
        self.updated_at = Timestamp::now();
        Ok(BookMetadataChange::new(
            self,
            BookMetadataFields::AUTHORS | BookMetadataFields::UPDATED_AT,
        ))
    }

    pub fn clear_authors(&mut self) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        if self.status() != BookStatus::Active {
            return Err(BookMetadataDomainError::AlreadyArchived);
        }
        if self.authors.is_empty() {
            return Err(BookMetadataDomainError::AuthorsUnchanged);
        }
        self.authors.clear();
        self.updated_at = Timestamp::now();
        Ok(BookMetadataChange::new(
            self,
            BookMetadataFields::AUTHORS | BookMetadataFields::UPDATED_AT,
        ))
    }

    pub fn change_publisher(
        &mut self,
        publisher: BookPublisher,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.publisher,
            Some(publisher),
            BookMetadataFields::PUBLISHER,
            BookMetadataDomainError::PublisherUnchanged,
        )
    }

    pub fn clear_publisher(&mut self) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.publisher,
            None,
            BookMetadataFields::PUBLISHER,
            BookMetadataDomainError::PublisherUnchanged,
        )
    }

    pub fn change_published_date(
        &mut self,
        published_date: BookPublishedDate,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.published_date,
            Some(published_date),
            BookMetadataFields::PUBLISHED_DATE,
            BookMetadataDomainError::PublishedDateUnchanged,
        )
    }

    pub fn clear_published_date(
        &mut self,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.published_date,
            None,
            BookMetadataFields::PUBLISHED_DATE,
            BookMetadataDomainError::PublishedDateUnchanged,
        )
    }

    pub fn change_language(
        &mut self,
        language: BookLanguage,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.language,
            Some(language),
            BookMetadataFields::LANGUAGE,
            BookMetadataDomainError::LanguageUnchanged,
        )
    }

    pub fn clear_language(&mut self) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.language,
            None,
            BookMetadataFields::LANGUAGE,
            BookMetadataDomainError::LanguageUnchanged,
        )
    }

    pub fn change_description(
        &mut self,
        description: BookDescription,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.description,
            Some(description),
            BookMetadataFields::DESCRIPTION,
            BookMetadataDomainError::DescriptionUnchanged,
        )
    }

    pub fn clear_description(&mut self) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.description,
            None,
            BookMetadataFields::DESCRIPTION,
            BookMetadataDomainError::DescriptionUnchanged,
        )
    }

    pub fn change_identifier(
        &mut self,
        identifier: BookIdentifier,
    ) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.identifier,
            Some(identifier),
            BookMetadataFields::IDENTIFIER,
            BookMetadataDomainError::IdentifierUnchanged,
        )
    }

    pub fn clear_identifier(&mut self) -> Result<BookMetadataChange<'_>, BookMetadataDomainError> {
        self.update_optional_field(
            |s| &mut s.identifier,
            None,
            BookMetadataFields::IDENTIFIER,
            BookMetadataDomainError::IdentifierUnchanged,
        )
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
        book_id: BookId,
        locator: BookmarkLocator,
        progression: Option<BookProgression>,
        label: Option<BookmarkLabel>,
    ) -> Result<Self, BookDomainError> {
        locator.validate()?;
        let now = Timestamp::now();
        Ok(Self {
            id: BookmarkId::new(),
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

