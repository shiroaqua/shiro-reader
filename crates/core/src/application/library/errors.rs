use thiserror::Error;

use crate::{
    application::library::{
        book::{
            errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
            file::errors::BookFileApplicationError,
        },
        group::errors::GroupApplicationError,
        ports::{BookFileStorageError, BookRepositoryError, GroupRepositoryError, TagRepositoryError},
        tag::errors::TagApplicationError,
    },
    domain::library::{
        book::errors::{BookDomainError, BookMetadataDomainError, BookmarkDomainError},
        group::errors::GroupDomainError,
        span::errors::BookSpanDomainError,
        tag::errors::TagDomainError,
    },
};

#[derive(Debug, Error)]
pub enum LibraryApplicationError {
    #[error("Book error: {0}")]
    Book(#[from] BookApplicationError),

    #[error("Book file error: {0}")]
    BookFile(#[from] BookFileApplicationError),

    #[error("Group error: {0}")]
    Group(#[from] GroupApplicationError),

    #[error("Tag error: {0}")]
    Tag(#[from] TagApplicationError),

    #[error("Bookmark error: {0}")]
    Bookmark(#[from] BookmarkApplicationError),

    #[error("Highlight error: {0}")]
    Highlight(#[from] HighlightApplicationError),
}

impl From<BookDomainError> for BookApplicationError {
    fn from(value: BookDomainError) -> Self {
        match value {
            BookDomainError::InvalidId => Self::InvalidId,
            BookDomainError::MissingTitle => Self::MissingTitle,
            BookDomainError::InvalidTitleFormat => Self::InvalidTitleFormat,
            BookDomainError::TitleUnchanged => Self::TitleUnchanged,
            BookDomainError::AlreadyArchived => Self::AlreadyArchived,
            BookDomainError::NotArchived => Self::NotArchived,
            BookDomainError::ArchivedWithGroup => Self::ArchivedWithGroup,
            BookDomainError::InvalidReadingUnitOffset => Self::InvalidReadingUnitOffset,
            BookDomainError::InvalidBookProgression => Self::InvalidBookProgression,
            BookDomainError::InvalidEpubResourcePath => Self::InvalidEpubResourcePath,
            BookDomainError::InvalidEpubFragment => Self::InvalidEpubFragment,
            BookDomainError::InvalidEpubCfi => Self::InvalidEpubCfi,
            BookDomainError::InvalidPdfDestination => Self::InvalidPdfDestination,
            BookDomainError::InvalidNormalizedRect => Self::InvalidNormalizedRect,
            BookDomainError::InvalidPdfSelection => Self::InvalidPdfSelection,
            BookDomainError::ReadingUnitOutOfBounds { .. }
            | BookDomainError::TooManyReadingUnits
            | BookDomainError::TooManyTocEntries
            | BookDomainError::TocMaxDepthExceeded => Self::Storage(value.into()),
        }
    }
}

impl From<BookMetadataDomainError> for BookApplicationError {
    fn from(value: BookMetadataDomainError) -> Self {
        match value {
            BookMetadataDomainError::AlreadyArchived => Self::AlreadyArchived,
            BookMetadataDomainError::NotArchived => Self::NotArchived,
            BookMetadataDomainError::InvalidSubtitle => Self::InvalidSubtitle,
            BookMetadataDomainError::InvalidAuthor => Self::InvalidAuthor,
            BookMetadataDomainError::InvalidPublisher => Self::InvalidPublisher,
            BookMetadataDomainError::InvalidPublishedDate => Self::InvalidPublishedDate,
            BookMetadataDomainError::InvalidLanguage => Self::InvalidLanguage,
            BookMetadataDomainError::InvalidDescription => Self::InvalidDescription,
            BookMetadataDomainError::InvalidIdentifier => Self::InvalidIdentifier,
        }
    }
}

impl From<BookFileStorageError> for LibraryApplicationError {
    fn from(value: BookFileStorageError) -> Self {
        match value {
            BookFileStorageError::NotFound => BookFileApplicationError::NotFound,
            BookFileStorageError::AlreadyExists => BookFileApplicationError::AlreadyExists,
            BookFileStorageError::RangeOutOfBounds { file_size, .. } => {
                BookFileApplicationError::RangeNotSatisfiable { file_size }
            }
            BookFileStorageError::HashMismatch => BookFileApplicationError::HashMismatch,
            BookFileStorageError::Unsupported => BookFileApplicationError::Unsupported,
            BookFileStorageError::Io(err) => BookFileApplicationError::Storage(err.into()),
        }
        .into()
    }
}

impl From<BookDomainError> for LibraryApplicationError {
    fn from(err: BookDomainError) -> Self {
        Self::Book(err.into())
    }
}

impl From<BookMetadataDomainError> for LibraryApplicationError {
    fn from(err: BookMetadataDomainError) -> Self {
        Self::Book(err.into())
    }
}

impl From<BookRepositoryError> for LibraryApplicationError {
    fn from(error: BookRepositoryError) -> Self {
        match error {
            BookRepositoryError::NotFound => Self::Book(BookApplicationError::NotFound),
            BookRepositoryError::GroupNotFound => {
                Self::Group(GroupApplicationError::Domain(GroupDomainError::NotFound))
            }
            BookRepositoryError::TitleConflict => Self::Book(BookApplicationError::TitleConflict),
            BookRepositoryError::BookmarkNotFound => {
                Self::Bookmark(BookmarkApplicationError::NotFound)
            }
            BookRepositoryError::BookmarkAlreadyExists => {
                Self::Bookmark(BookmarkApplicationError::AlreadyExists)
            }
            BookRepositoryError::SpanNotFound => {
                Self::Highlight(HighlightApplicationError::NotFound)
            }
            BookRepositoryError::Storage(error) => Self::Book(BookApplicationError::Storage(error)),
        }
    }
}

impl From<GroupDomainError> for LibraryApplicationError {
    fn from(error: GroupDomainError) -> Self {
        Self::Group(error.into())
    }
}

impl From<GroupRepositoryError> for LibraryApplicationError {
    fn from(error: GroupRepositoryError) -> Self {
        match error {
            GroupRepositoryError::NotFound => {
                Self::Group(GroupApplicationError::Domain(GroupDomainError::NotFound))
            }
            GroupRepositoryError::ParentNotFound => Self::Group(GroupApplicationError::ParentNotFound),
            GroupRepositoryError::SiblingNameConflict => {
                Self::Group(GroupApplicationError::SiblingNameConflict)
            }
            GroupRepositoryError::BookTitleConflict => {
                Self::Book(BookApplicationError::TitleConflict)
            }
            GroupRepositoryError::Storage(error) => Self::Group(GroupApplicationError::Storage(error)),
        }
    }
}

impl From<TagDomainError> for LibraryApplicationError {
    fn from(error: TagDomainError) -> Self {
        Self::Tag(error.into())
    }
}

impl From<TagRepositoryError> for TagApplicationError {
    fn from(value: TagRepositoryError) -> Self {
        match value {
            TagRepositoryError::NotFound => Self::Domain(TagDomainError::NotFound),
            TagRepositoryError::ParentNotFound => Self::ParentNotFound,
            TagRepositoryError::SiblingNameConflict => Self::SiblingNameConflict,
            TagRepositoryError::Storage(error) => Self::Storage(error),
        }
    }
}

impl From<TagRepositoryError> for LibraryApplicationError {
    fn from(error: TagRepositoryError) -> Self {
        Self::Tag(error.into())
    }
}

impl From<BookmarkDomainError> for LibraryApplicationError {
    fn from(error: BookmarkDomainError) -> Self {
        Self::Bookmark(error.into())
    }
}

impl From<BookSpanDomainError> for LibraryApplicationError {
    fn from(error: BookSpanDomainError) -> Self {
        Self::Highlight(error.into())
    }
}
