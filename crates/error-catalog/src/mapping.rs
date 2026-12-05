use shiro_core::{
    application::library::{
        book::{
            errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
            file::errors::BookFileApplicationError,
        },
        errors::LibraryApplicationError,
        group::errors::GroupApplicationError,
        tag::errors::TagApplicationError,
    },
    domain::library::{
        book::errors::BookmarkDomainError,
        group::errors::GroupDomainError,
        span::errors::BookSpanDomainError,
        tag::errors::TagDomainError,
    },
};

use crate::ErrorCode;

impl From<&LibraryApplicationError> for ErrorCode {
    fn from(value: &LibraryApplicationError) -> Self {
        match value {
            LibraryApplicationError::Book(err) => Self::from(err),
            LibraryApplicationError::BookFile(err) => Self::from(err),
            LibraryApplicationError::Group(err) => Self::from(err),
            LibraryApplicationError::Tag(err) => Self::from(err),
            LibraryApplicationError::Bookmark(err) => Self::from(err),
            LibraryApplicationError::Highlight(err) => Self::from(err),
        }
    }
}

impl From<&BookApplicationError> for ErrorCode {
    fn from(value: &BookApplicationError) -> Self {
        match value {
            BookApplicationError::InvalidId => Self::BookInvalidId,
            BookApplicationError::MissingTitle => Self::BookMissingTitle,
            BookApplicationError::InvalidTitleFormat => Self::BookInvalidTitleFormat,
            BookApplicationError::NotFound => Self::BookNotFound,
            BookApplicationError::TitleConflict => Self::BookTitleConflict,
            BookApplicationError::TitleUnchanged => Self::BookTitleUnchanged,
            BookApplicationError::AlreadyArchived => Self::BookAlreadyArchived,
            BookApplicationError::NotArchived => Self::BookNotArchived,
            BookApplicationError::ArchivedWithGroup => Self::BookArchivedWithGroup,
            BookApplicationError::InvalidSubtitle => Self::BookInvalidSubtitle,
            BookApplicationError::InvalidAuthor => Self::BookInvalidAuthor,
            BookApplicationError::InvalidPublisher => Self::BookInvalidPublisher,
            BookApplicationError::InvalidPublishedDate => Self::BookInvalidPublishedDate,
            BookApplicationError::InvalidLanguage => Self::BookInvalidLanguage,
            BookApplicationError::InvalidDescription => Self::BookInvalidDescription,
            BookApplicationError::InvalidIdentifier => Self::BookInvalidIdentifier,
            BookApplicationError::InvalidReadingUnitOffset => Self::BookInvalidReadingUnitOffset,
            BookApplicationError::InvalidBookProgression => Self::BookInvalidProgression,
            BookApplicationError::InvalidEpubResourcePath => Self::BookInvalidEpubResourcePath,
            BookApplicationError::InvalidEpubFragment => Self::BookInvalidEpubFragment,
            BookApplicationError::InvalidEpubCfi => Self::BookInvalidEpubCfi,
            BookApplicationError::InvalidPdfDestination => Self::BookInvalidPdfDestination,
            BookApplicationError::InvalidNormalizedRect => Self::BookInvalidNormalizedRect,
            BookApplicationError::InvalidPdfSelection => Self::BookInvalidPdfSelection,
            BookApplicationError::LocatorFormatMismatch => Self::BookLocatorFormatMismatch,
            BookApplicationError::Storage(_) => Self::CommonInternalServerError,
        }
    }
}

impl From<&BookFileApplicationError> for ErrorCode {
    fn from(value: &BookFileApplicationError) -> Self {
        match value {
            BookFileApplicationError::InvalidHashFormat => Self::BookFileInvalidHashFormat,
            BookFileApplicationError::HashMismatch => Self::BookFileHashMismatch,
            BookFileApplicationError::NotFound => Self::BookFileNotFound,
            BookFileApplicationError::NotDownloaded => Self::BookFileNotDownloaded,
            BookFileApplicationError::AlreadyExists => Self::BookFileAlreadyExists,
            BookFileApplicationError::UploadConflict => Self::BookFileImportConflict,
            BookFileApplicationError::UploadTimeout => Self::BookFileImportTimeout,
            BookFileApplicationError::SizeMismatch => Self::BookFileSizeMismatch,
            BookFileApplicationError::RangeNotSatisfiable { .. } => Self::BookFileRangeNotSatisfiable,
            BookFileApplicationError::Unsupported => Self::BookFileUnsupported,
            BookFileApplicationError::Storage(_) => Self::CommonInternalServerError,
        }
    }
}

impl From<&GroupApplicationError> for ErrorCode {
    fn from(value: &GroupApplicationError) -> Self {
        match value {
            GroupApplicationError::Domain(err) => match err {
                GroupDomainError::InvalidId => Self::GroupInvalidId,
                GroupDomainError::MissingName => Self::GroupMissingName,
                GroupDomainError::InvalidNameFormat => Self::GroupInvalidNameFormat,
                GroupDomainError::NameUnchanged => Self::GroupNameUnchanged,
                GroupDomainError::NotFound => Self::GroupNotFound,
                GroupDomainError::ParentNotFound => Self::GroupParentNotFound,
                GroupDomainError::InvalidMove => Self::GroupInvalidMove,
                GroupDomainError::InvalidTree => Self::CommonInternalServerError,
                GroupDomainError::AlreadyArchived => Self::GroupAlreadyArchived,
                GroupDomainError::NotArchived => Self::GroupNotArchived,
                GroupDomainError::ArchivedWithParent => Self::GroupArchivedWithParent,
            },
            GroupApplicationError::ParentNotFound => Self::GroupParentNotFound,
            GroupApplicationError::SiblingNameConflict => Self::GroupSiblingNameConflict,
            GroupApplicationError::Storage(_) => Self::CommonInternalServerError,
        }
    }
}

impl From<&TagApplicationError> for ErrorCode {
    fn from(value: &TagApplicationError) -> Self {
        match value {
            TagApplicationError::Domain(err) => match err {
                TagDomainError::InvalidId => Self::TagInvalidId,
                TagDomainError::MissingName => Self::TagMissingName,
                TagDomainError::InvalidNameFormat => Self::TagInvalidNameFormat,
                TagDomainError::NameUnchanged => Self::TagNameUnchanged,
                TagDomainError::InvalidColor => Self::TagInvalidColor,
                TagDomainError::ColorUnchanged => Self::TagColorUnchanged,
                TagDomainError::InvalidValueRegex => Self::TagInvalidValueRegex,
                TagDomainError::ValueRegexNotAllowed => Self::TagValueRegexNotAllowed,
                TagDomainError::ValueRequired => Self::TagValueRequired,
                TagDomainError::ValueNotAllowed => Self::TagValueNotAllowed,
                TagDomainError::ValueRegexMismatch => Self::TagValueRegexMismatch,
                TagDomainError::AlreadyArchived => Self::TagAlreadyArchived,
                TagDomainError::NotArchived => Self::TagNotArchived,
                TagDomainError::NotFound => Self::TagNotFound,
                TagDomainError::ParentNotFound => Self::TagParentNotFound,
                TagDomainError::InvalidMove => Self::TagInvalidMove,
                TagDomainError::InvalidTree => Self::CommonInternalServerError,
            },
            TagApplicationError::ParentNotFound => Self::TagParentNotFound,
            TagApplicationError::SiblingNameConflict => Self::TagSiblingNameConflict,
            TagApplicationError::Storage(_) => Self::CommonInternalServerError,
        }
    }
}

impl From<&BookmarkApplicationError> for ErrorCode {
    fn from(value: &BookmarkApplicationError) -> Self {
        match value {
            BookmarkApplicationError::Domain(err) => match err {
                BookmarkDomainError::InvalidId => Self::BookmarkInvalidId,
                BookmarkDomainError::InvalidLabel => Self::BookmarkInvalidLabel,
                BookmarkDomainError::LabelUnchanged => Self::BookmarkLabelUnchanged,
            },
            BookmarkApplicationError::NotFound => Self::BookmarkNotFound,
            BookmarkApplicationError::AlreadyExists => Self::BookmarkAlreadyExists,
            BookmarkApplicationError::Storage(_) => Self::CommonInternalServerError,
        }
    }
}

impl From<&HighlightApplicationError> for ErrorCode {
    fn from(value: &HighlightApplicationError) -> Self {
        match value {
            HighlightApplicationError::Domain(err) => match err {
                BookSpanDomainError::InvalidId => Self::HighlightInvalidId,
                BookSpanDomainError::InvalidQuote => Self::HighlightInvalidQuote,
                BookSpanDomainError::InvalidColorFormat => Self::HighlightInvalidColorFormat,
                BookSpanDomainError::ColorTooTransparent => Self::HighlightColorTooTransparent,
                BookSpanDomainError::InvalidStyle => Self::HighlightInvalidStyle,
                BookSpanDomainError::MissingColorForStyle => Self::HighlightMissingColor,
                BookSpanDomainError::AppearanceUnchanged => Self::HighlightAppearanceUnchanged,
            },
            HighlightApplicationError::NotFound => Self::HighlightNotFound,
            HighlightApplicationError::AlreadyExists => Self::HighlightAlreadyExists,
            HighlightApplicationError::Storage(_) => Self::CommonInternalServerError,
        }
    }
}

#[cfg(test)]
mod tests {
    use shiro_core::{
        application::library::{
            book::{
                errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
                file::errors::BookFileApplicationError,
            },
            errors::LibraryApplicationError,
            group::errors::GroupApplicationError,
            tag::errors::TagApplicationError,
        },
        domain::library::{
            book::errors::BookmarkDomainError,
            group::errors::GroupDomainError,
            span::errors::BookSpanDomainError,
            tag::errors::TagDomainError,
        },
    };

    use crate::ErrorCode;

    #[test]
    fn maps_representative_subdomain_errors_to_catalog_codes() {
        let storage_err = || std::io::Error::other("disk failure").into();

        let cases = [
            (
                LibraryApplicationError::Book(BookApplicationError::TitleConflict),
                ErrorCode::BookTitleConflict,
            ),
            (
                LibraryApplicationError::Book(BookApplicationError::TitleUnchanged),
                ErrorCode::BookTitleUnchanged,
            ),
            (
                LibraryApplicationError::Book(BookApplicationError::LocatorFormatMismatch),
                ErrorCode::BookLocatorFormatMismatch,
            ),
            (
                LibraryApplicationError::Book(BookApplicationError::ArchivedWithGroup),
                ErrorCode::BookArchivedWithGroup,
            ),
            (
                LibraryApplicationError::Book(BookApplicationError::Storage(storage_err())),
                ErrorCode::CommonInternalServerError,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::InvalidId,
                )),
                ErrorCode::GroupInvalidId,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::MissingName,
                )),
                ErrorCode::GroupMissingName,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::InvalidNameFormat,
                )),
                ErrorCode::GroupInvalidNameFormat,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::NameUnchanged,
                )),
                ErrorCode::GroupNameUnchanged,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::NotFound,
                )),
                ErrorCode::GroupNotFound,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::ParentNotFound,
                )),
                ErrorCode::GroupParentNotFound,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::InvalidMove,
                )),
                ErrorCode::GroupInvalidMove,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::InvalidTree,
                )),
                ErrorCode::CommonInternalServerError,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::AlreadyArchived,
                )),
                ErrorCode::GroupAlreadyArchived,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::NotArchived,
                )),
                ErrorCode::GroupNotArchived,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Domain(
                    GroupDomainError::ArchivedWithParent,
                )),
                ErrorCode::GroupArchivedWithParent,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::ParentNotFound),
                ErrorCode::GroupParentNotFound,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::SiblingNameConflict),
                ErrorCode::GroupSiblingNameConflict,
            ),
            (
                LibraryApplicationError::Group(GroupApplicationError::Storage(storage_err())),
                ErrorCode::CommonInternalServerError,
            ),
            (
                LibraryApplicationError::BookFile(BookFileApplicationError::NotDownloaded),
                ErrorCode::BookFileNotDownloaded,
            ),
            (
                LibraryApplicationError::BookFile(BookFileApplicationError::NotFound),
                ErrorCode::BookFileNotFound,
            ),
            (
                LibraryApplicationError::BookFile(BookFileApplicationError::RangeNotSatisfiable {
                    file_size: 1024,
                }),
                ErrorCode::BookFileRangeNotSatisfiable,
            ),
            (
                LibraryApplicationError::BookFile(BookFileApplicationError::Storage(storage_err())),
                ErrorCode::CommonInternalServerError,
            ),
            (
                LibraryApplicationError::Tag(TagApplicationError::Domain(
                    TagDomainError::ValueRegexMismatch,
                )),
                ErrorCode::TagValueRegexMismatch,
            ),
            (
                LibraryApplicationError::Tag(TagApplicationError::Domain(
                    TagDomainError::InvalidTree,
                )),
                ErrorCode::CommonInternalServerError,
            ),
            (
                LibraryApplicationError::Tag(TagApplicationError::SiblingNameConflict),
                ErrorCode::TagSiblingNameConflict,
            ),
            (
                LibraryApplicationError::Tag(TagApplicationError::Storage(storage_err())),
                ErrorCode::CommonInternalServerError,
            ),
            (
                LibraryApplicationError::Bookmark(BookmarkApplicationError::Domain(
                    BookmarkDomainError::LabelUnchanged,
                )),
                ErrorCode::BookmarkLabelUnchanged,
            ),
            (
                LibraryApplicationError::Bookmark(BookmarkApplicationError::AlreadyExists),
                ErrorCode::BookmarkAlreadyExists,
            ),
            (
                LibraryApplicationError::Highlight(HighlightApplicationError::Domain(
                    BookSpanDomainError::AppearanceUnchanged,
                )),
                ErrorCode::HighlightAppearanceUnchanged,
            ),
            (
                LibraryApplicationError::Highlight(HighlightApplicationError::NotFound),
                ErrorCode::HighlightNotFound,
            ),
            (
                LibraryApplicationError::Highlight(HighlightApplicationError::AlreadyExists),
                ErrorCode::HighlightAlreadyExists,
            ),
        ];

        for (err, expected) in cases {
            assert_eq!(ErrorCode::from(&err), expected);
        }
    }
}
