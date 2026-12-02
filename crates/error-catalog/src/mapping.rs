use shiro_core::{
    application::library::{
        book::{
            errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
            file::errors::BookFileApplicationError,
        },
        errors::LibraryApplicationError,
        tag::errors::TagApplicationError,
    },
    domain::library::{
        book::errors::BookmarkDomainError,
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
            BookApplicationError::InvalidSubtitle => Self::BookInvalidSubtitle,
            BookApplicationError::InvalidAuthor => Self::BookInvalidAuthor,
            BookApplicationError::InvalidPublisher => Self::BookInvalidPublisher,
            BookApplicationError::InvalidPublishedDate => Self::BookInvalidPublishedDate,
            BookApplicationError::InvalidLanguage => Self::BookInvalidLanguage,
            BookApplicationError::InvalidDescription => Self::BookInvalidDescription,
            BookApplicationError::InvalidIdentifier => Self::BookInvalidIdentifier,
            BookApplicationError::SubtitleUnchanged => Self::BookSubtitleUnchanged,
            BookApplicationError::AuthorsUnchanged => Self::BookAuthorsUnchanged,
            BookApplicationError::PublisherUnchanged => Self::BookPublisherUnchanged,
            BookApplicationError::PublishedDateUnchanged => Self::BookPublishedDateUnchanged,
            BookApplicationError::LanguageUnchanged => Self::BookLanguageUnchanged,
            BookApplicationError::DescriptionUnchanged => Self::BookDescriptionUnchanged,
            BookApplicationError::IdentifierUnchanged => Self::BookIdentifierUnchanged,
            BookApplicationError::InvalidReadingUnitOffset => Self::BookInvalidReadingUnitOffset,
            BookApplicationError::InvalidBookProgression => Self::BookInvalidProgression,
            BookApplicationError::InvalidEpubResourcePath => Self::BookInvalidEpubResourcePath,
            BookApplicationError::InvalidEpubFragment => Self::BookInvalidEpubFragment,
            BookApplicationError::InvalidEpubCfi => Self::BookInvalidEpubCfi,
            BookApplicationError::InvalidPdfDestination => Self::BookInvalidPdfDestination,
            BookApplicationError::InvalidNormalizedRect => Self::BookInvalidNormalizedRect,
            BookApplicationError::InvalidPdfSelection => Self::BookInvalidPdfSelection,
            BookApplicationError::ConflictingSectionFilter => Self::BookConflictingSectionFilter,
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
            tag::errors::TagApplicationError,
        },
        domain::library::{
            book::errors::BookmarkDomainError,
            span::errors::BookSpanDomainError,
            tag::errors::TagDomainError,
        },
    };

    use crate::ErrorCode;

    #[test]
    fn maps_library_application_errors_to_expected_catalog_codes() {
        let storage_err = || std::io::Error::other("disk failure").into();

        let book_cases = [
            (BookApplicationError::InvalidId, ErrorCode::BookInvalidId),
            (BookApplicationError::MissingTitle, ErrorCode::BookMissingTitle),
            (
                BookApplicationError::InvalidTitleFormat,
                ErrorCode::BookInvalidTitleFormat,
            ),
            (BookApplicationError::NotFound, ErrorCode::BookNotFound),
            (
                BookApplicationError::TitleConflict,
                ErrorCode::BookTitleConflict,
            ),
            (
                BookApplicationError::TitleUnchanged,
                ErrorCode::BookTitleUnchanged,
            ),
            (
                BookApplicationError::AlreadyArchived,
                ErrorCode::BookAlreadyArchived,
            ),
            (
                BookApplicationError::NotArchived,
                ErrorCode::BookNotArchived,
            ),
            (
                BookApplicationError::InvalidSubtitle,
                ErrorCode::BookInvalidSubtitle,
            ),
            (
                BookApplicationError::InvalidAuthor,
                ErrorCode::BookInvalidAuthor,
            ),
            (
                BookApplicationError::InvalidPublisher,
                ErrorCode::BookInvalidPublisher,
            ),
            (
                BookApplicationError::InvalidPublishedDate,
                ErrorCode::BookInvalidPublishedDate,
            ),
            (
                BookApplicationError::InvalidLanguage,
                ErrorCode::BookInvalidLanguage,
            ),
            (
                BookApplicationError::InvalidDescription,
                ErrorCode::BookInvalidDescription,
            ),
            (
                BookApplicationError::InvalidIdentifier,
                ErrorCode::BookInvalidIdentifier,
            ),
            (
                BookApplicationError::SubtitleUnchanged,
                ErrorCode::BookSubtitleUnchanged,
            ),
            (
                BookApplicationError::AuthorsUnchanged,
                ErrorCode::BookAuthorsUnchanged,
            ),
            (
                BookApplicationError::PublisherUnchanged,
                ErrorCode::BookPublisherUnchanged,
            ),
            (
                BookApplicationError::PublishedDateUnchanged,
                ErrorCode::BookPublishedDateUnchanged,
            ),
            (
                BookApplicationError::LanguageUnchanged,
                ErrorCode::BookLanguageUnchanged,
            ),
            (
                BookApplicationError::DescriptionUnchanged,
                ErrorCode::BookDescriptionUnchanged,
            ),
            (
                BookApplicationError::IdentifierUnchanged,
                ErrorCode::BookIdentifierUnchanged,
            ),
            (
                BookApplicationError::InvalidReadingUnitOffset,
                ErrorCode::BookInvalidReadingUnitOffset,
            ),
            (
                BookApplicationError::InvalidBookProgression,
                ErrorCode::BookInvalidProgression,
            ),
            (
                BookApplicationError::InvalidEpubResourcePath,
                ErrorCode::BookInvalidEpubResourcePath,
            ),
            (
                BookApplicationError::InvalidEpubFragment,
                ErrorCode::BookInvalidEpubFragment,
            ),
            (
                BookApplicationError::InvalidEpubCfi,
                ErrorCode::BookInvalidEpubCfi,
            ),
            (
                BookApplicationError::InvalidPdfDestination,
                ErrorCode::BookInvalidPdfDestination,
            ),
            (
                BookApplicationError::InvalidNormalizedRect,
                ErrorCode::BookInvalidNormalizedRect,
            ),
            (
                BookApplicationError::InvalidPdfSelection,
                ErrorCode::BookInvalidPdfSelection,
            ),
            (
                BookApplicationError::ConflictingSectionFilter,
                ErrorCode::BookConflictingSectionFilter,
            ),
            (
                BookApplicationError::LocatorFormatMismatch,
                ErrorCode::BookLocatorFormatMismatch,
            ),
            (
                BookApplicationError::Storage(storage_err()),
                ErrorCode::CommonInternalServerError,
            ),
        ];
        for (err, expected) in book_cases {
            assert_eq!(ErrorCode::from(&LibraryApplicationError::Book(err)), expected);
        }

        let book_file_cases = [
            (
                BookFileApplicationError::InvalidHashFormat,
                ErrorCode::BookFileInvalidHashFormat,
            ),
            (
                BookFileApplicationError::HashMismatch,
                ErrorCode::BookFileHashMismatch,
            ),
            (BookFileApplicationError::NotFound, ErrorCode::BookFileNotFound),
            (
                BookFileApplicationError::AlreadyExists,
                ErrorCode::BookFileAlreadyExists,
            ),
            (
                BookFileApplicationError::UploadConflict,
                ErrorCode::BookFileImportConflict,
            ),
            (
                BookFileApplicationError::UploadTimeout,
                ErrorCode::BookFileImportTimeout,
            ),
            (
                BookFileApplicationError::SizeMismatch,
                ErrorCode::BookFileSizeMismatch,
            ),
            (
                BookFileApplicationError::RangeNotSatisfiable { file_size: 1024 },
                ErrorCode::BookFileRangeNotSatisfiable,
            ),
            (
                BookFileApplicationError::Unsupported,
                ErrorCode::BookFileUnsupported,
            ),
            (
                BookFileApplicationError::Storage(storage_err()),
                ErrorCode::CommonInternalServerError,
            ),
        ];
        for (err, expected) in book_file_cases {
            assert_eq!(
                ErrorCode::from(&LibraryApplicationError::BookFile(err)),
                expected
            );
        }

        let tag_cases = [
            (
                TagApplicationError::Domain(TagDomainError::InvalidId),
                ErrorCode::TagInvalidId,
            ),
            (
                TagApplicationError::Domain(TagDomainError::MissingName),
                ErrorCode::TagMissingName,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidNameFormat),
                ErrorCode::TagInvalidNameFormat,
            ),
            (
                TagApplicationError::Domain(TagDomainError::NameUnchanged),
                ErrorCode::TagNameUnchanged,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidColor),
                ErrorCode::TagInvalidColor,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ColorUnchanged),
                ErrorCode::TagColorUnchanged,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidValueRegex),
                ErrorCode::TagInvalidValueRegex,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ValueRegexNotAllowed),
                ErrorCode::TagValueRegexNotAllowed,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ValueRequired),
                ErrorCode::TagValueRequired,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ValueNotAllowed),
                ErrorCode::TagValueNotAllowed,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ValueRegexMismatch),
                ErrorCode::TagValueRegexMismatch,
            ),
            (
                TagApplicationError::Domain(TagDomainError::AlreadyArchived),
                ErrorCode::TagAlreadyArchived,
            ),
            (
                TagApplicationError::Domain(TagDomainError::NotArchived),
                ErrorCode::TagNotArchived,
            ),
            (
                TagApplicationError::Domain(TagDomainError::NotFound),
                ErrorCode::TagNotFound,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ParentNotFound),
                ErrorCode::TagParentNotFound,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidMove),
                ErrorCode::TagInvalidMove,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidTree),
                ErrorCode::CommonInternalServerError,
            ),
            (
                TagApplicationError::ParentNotFound,
                ErrorCode::TagParentNotFound,
            ),
            (
                TagApplicationError::SiblingNameConflict,
                ErrorCode::TagSiblingNameConflict,
            ),
            (
                TagApplicationError::Storage(storage_err()),
                ErrorCode::CommonInternalServerError,
            ),
        ];
        for (err, expected) in tag_cases {
            assert_eq!(ErrorCode::from(&LibraryApplicationError::Tag(err)), expected);
        }

        let bookmark_cases = [
            (
                BookmarkApplicationError::Domain(BookmarkDomainError::InvalidId),
                ErrorCode::BookmarkInvalidId,
            ),
            (
                BookmarkApplicationError::Domain(BookmarkDomainError::InvalidLabel),
                ErrorCode::BookmarkInvalidLabel,
            ),
            (
                BookmarkApplicationError::Domain(BookmarkDomainError::LabelUnchanged),
                ErrorCode::BookmarkLabelUnchanged,
            ),
            (
                BookmarkApplicationError::NotFound,
                ErrorCode::BookmarkNotFound,
            ),
            (
                BookmarkApplicationError::AlreadyExists,
                ErrorCode::BookmarkAlreadyExists,
            ),
            (
                BookmarkApplicationError::Storage(storage_err()),
                ErrorCode::CommonInternalServerError,
            ),
        ];
        for (err, expected) in bookmark_cases {
            assert_eq!(
                ErrorCode::from(&LibraryApplicationError::Bookmark(err)),
                expected
            );
        }

        let highlight_cases = [
            (
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidId),
                ErrorCode::HighlightInvalidId,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidQuote),
                ErrorCode::HighlightInvalidQuote,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidColorFormat),
                ErrorCode::HighlightInvalidColorFormat,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::ColorTooTransparent),
                ErrorCode::HighlightColorTooTransparent,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidStyle),
                ErrorCode::HighlightInvalidStyle,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::MissingColorForStyle),
                ErrorCode::HighlightMissingColor,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::AppearanceUnchanged),
                ErrorCode::HighlightAppearanceUnchanged,
            ),
            (
                HighlightApplicationError::NotFound,
                ErrorCode::HighlightNotFound,
            ),
            (
                HighlightApplicationError::Storage(storage_err()),
                ErrorCode::CommonInternalServerError,
            ),
        ];
        for (err, expected) in highlight_cases {
            assert_eq!(
                ErrorCode::from(&LibraryApplicationError::Highlight(err)),
                expected
            );
        }

    }
}
