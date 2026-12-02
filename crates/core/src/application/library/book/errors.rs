use crate::domain::library::{
    book::errors::BookmarkDomainError,
    span::errors::BookSpanDomainError,
};

#[derive(Debug, thiserror::Error)]
pub enum BookApplicationError {
    #[error("invalid book id")]
    InvalidId,

    #[error("missing book title")]
    MissingTitle,

    #[error("invalid book title format")]
    InvalidTitleFormat,

    #[error("book not found")]
    NotFound,

    #[error("book title conflict")]
    TitleConflict,

    #[error("unchanged book title")]
    TitleUnchanged,

    #[error("book is already archived")]
    AlreadyArchived,

    #[error("book is not archived")]
    NotArchived,

    #[error("invalid book subtitle")]
    InvalidSubtitle,

    #[error("invalid book author")]
    InvalidAuthor,

    #[error("invalid book publisher")]
    InvalidPublisher,

    #[error("invalid book published date")]
    InvalidPublishedDate,

    #[error("invalid book language")]
    InvalidLanguage,

    #[error("invalid book description")]
    InvalidDescription,

    #[error("invalid book identifier")]
    InvalidIdentifier,

    #[error("unchanged book subtitle")]
    SubtitleUnchanged,

    #[error("unchanged book authors")]
    AuthorsUnchanged,

    #[error("unchanged book publisher")]
    PublisherUnchanged,

    #[error("unchanged book published date")]
    PublishedDateUnchanged,

    #[error("unchanged book language")]
    LanguageUnchanged,

    #[error("unchanged book description")]
    DescriptionUnchanged,

    #[error("unchanged book identifier")]
    IdentifierUnchanged,

    #[error("reading unit offset must be finite and within [0.0, 1.0]")]
    InvalidReadingUnitOffset,

    #[error("book progression must be finite and within [0.0, 1.0]")]
    InvalidBookProgression,

    #[error("invalid epub resource path")]
    InvalidEpubResourcePath,

    #[error("invalid epub fragment")]
    InvalidEpubFragment,

    #[error("invalid epub cfi")]
    InvalidEpubCfi,

    #[error("invalid pdf destination coordinate")]
    InvalidPdfDestination,

    #[error("normalized rectangle coordinates must be finite within [0.0, 1.0] with positive dimensions")]
    InvalidNormalizedRect,

    #[error("invalid pdf selection target")]
    InvalidPdfSelection,

    #[error("href and page_index filters are mutually exclusive")]
    ConflictingSectionFilter,

    #[error("locator format does not match book type")]
    LocatorFormatMismatch,

    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum BookmarkApplicationError {
    #[error(transparent)]
    Domain(#[from] BookmarkDomainError),

    #[error("bookmark not found")]
    NotFound,

    #[error("bookmark already exists at this location")]
    AlreadyExists,

    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum HighlightApplicationError {
    #[error(transparent)]
    Domain(#[from] BookSpanDomainError),

    #[error("highlight not found")]
    NotFound,

    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}
