//! Structured domain validation and parsing errors mapped to `shiro-error-catalog`.

use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("name cannot start with reserved prefix")]
    ReservedNamePrefix,
    #[error("invalid identifier format: {0}")]
    InvalidId(String),
    #[error("invalid content or chain hash format")]
    InvalidHashFormat,
    #[error("file size exceeds SQLite signed 64-bit integer limit: {0}")]
    FileSizeOutOfRange(u64),
    #[error("unsupported book type byte: {0:#04x}")]
    UnsupportedBookTypeByte(u8),
    #[error("unsupported book type label: {0}")]
    UnsupportedBookTypeLabel(String),
    #[error("invalid book title")]
    InvalidBookTitle,
    #[error("invalid group name")]
    InvalidGroupName,
    #[error("invalid tag name")]
    InvalidTagName,
    #[error("invalid tag color")]
    InvalidTagColor,
    #[error("invalid tag value regex: {0}")]
    InvalidTagRegex(String),
    #[error("tag value violates immutable tag value rule")]
    TagRuleViolation,
    #[error("invalid tag value")]
    InvalidTagValue,
    #[error("invalid book metadata field {field}")]
    InvalidBookMetadata { field: &'static str },
    #[error("invalid locator: {kind}")]
    InvalidLocator { kind: &'static str },
    #[error("invalid annotation field: {kind}")]
    InvalidAnnotation { kind: &'static str },
    #[error("invalid identity value: {kind}")]
    InvalidIdentity { kind: &'static str },
    #[error("collection must not be empty")]
    EmptyCollection,
}

impl CatalogMappedError for DomainError {
    fn error_code(&self) -> ErrorCode {
        match self {
            Self::ReservedNamePrefix => ErrorCode::ReservedNamePrefix,
            Self::InvalidId(_) => ErrorCode::BookInvalidId,
            Self::InvalidHashFormat => ErrorCode::BookFileInvalidHashFormat,
            Self::FileSizeOutOfRange(_) => ErrorCode::BookFileSizeMismatch,
            Self::UnsupportedBookTypeByte(_) => ErrorCode::BookFileUnsupported,
            Self::UnsupportedBookTypeLabel(_) => ErrorCode::BookFileUnsupported,
            Self::InvalidBookTitle => ErrorCode::BookInvalidTitleFormat,
            Self::InvalidGroupName => ErrorCode::GroupInvalidNameFormat,
            Self::InvalidTagName => ErrorCode::TagInvalidNameFormat,
            Self::InvalidTagColor => ErrorCode::TagInvalidColor,
            Self::InvalidTagRegex(_) => ErrorCode::TagInvalidValueRegex,
            Self::TagRuleViolation => ErrorCode::TagRuleViolation,
            Self::InvalidTagValue => ErrorCode::TagValueRegexMismatch,
            Self::InvalidBookMetadata { field } => map_metadata_error_code(field),
            Self::InvalidLocator { kind } => map_locator_error_code(kind),
            Self::InvalidAnnotation { kind } => map_annotation_error_code(kind),
            Self::InvalidIdentity { .. } => ErrorCode::ConfigInvalid,
            Self::EmptyCollection => ErrorCode::ConfigInvalid,
        }
    }
}

fn map_metadata_error_code(field: &str) -> ErrorCode {
    match field {
        "subtitle" => ErrorCode::BookInvalidSubtitle,
        "author" | "authors" => ErrorCode::BookInvalidAuthor,
        "publisher" => ErrorCode::BookInvalidPublisher,
        "published_date" => ErrorCode::BookInvalidPublishedDate,
        "language" => ErrorCode::BookInvalidLanguage,
        "description" => ErrorCode::BookInvalidDescription,
        "identifier" => ErrorCode::BookInvalidIdentifier,
        _ => ErrorCode::BookInvalidDescription,
    }
}

fn map_locator_error_code(kind: &str) -> ErrorCode {
    match kind {
        "reading_unit_offset" => ErrorCode::BookInvalidReadingUnitOffset,
        "progression" | "book_progression" => ErrorCode::BookInvalidProgression,
        "epub_resource_path" | "resource_path" => ErrorCode::BookInvalidEpubResourcePath,
        "epub_fragment" | "fragment" => ErrorCode::BookInvalidEpubFragment,
        "epub_cfi" | "epub_point_cfi" | "epub_range_cfi" | "cfi" => ErrorCode::BookInvalidEpubCfi,
        "pdf_destination" | "pdf_page" => ErrorCode::BookInvalidPdfDestination,
        "normalized_rect" | "rect" => ErrorCode::BookInvalidNormalizedRect,
        "pdf_selection" | "selection" => ErrorCode::BookInvalidPdfSelection,
        _ => ErrorCode::BookLocatorFormatMismatch,
    }
}

fn map_annotation_error_code(kind: &str) -> ErrorCode {
    match kind {
        "bookmark_label" | "label" => ErrorCode::BookmarkInvalidLabel,
        "span_quote" | "quote" => ErrorCode::HighlightInvalidQuote,
        "highlight_color" | "color" | "color_format" => ErrorCode::HighlightInvalidColorFormat,
        "highlight_color_alpha" | "color_too_transparent" | "opacity" => {
            ErrorCode::HighlightColorTooTransparent
        }
        "missing_color" => ErrorCode::HighlightMissingColor,
        _ => ErrorCode::HighlightInvalidStyle,
    }
}

#[cfg(test)]
mod tests {
    use shiro_error_catalog::{CatalogMappedError, ErrorCode};

    use super::DomainError;

    #[test]
    fn error_code_maps_all_domain_error_variants() {
        let cases = [
            (DomainError::ReservedNamePrefix, ErrorCode::ReservedNamePrefix),
            (DomainError::InvalidId("x".to_owned()), ErrorCode::BookInvalidId),
            (DomainError::InvalidHashFormat, ErrorCode::BookFileInvalidHashFormat),
            (DomainError::FileSizeOutOfRange(u64::MAX), ErrorCode::BookFileSizeMismatch),
            (DomainError::UnsupportedBookTypeByte(9), ErrorCode::BookFileUnsupported),
            (DomainError::UnsupportedBookTypeLabel("MOBI".to_owned()), ErrorCode::BookFileUnsupported),
            (DomainError::InvalidBookTitle, ErrorCode::BookInvalidTitleFormat),
            (DomainError::InvalidGroupName, ErrorCode::GroupInvalidNameFormat),
            (DomainError::InvalidTagName, ErrorCode::TagInvalidNameFormat),
            (DomainError::InvalidTagColor, ErrorCode::TagInvalidColor),
            (DomainError::InvalidTagRegex("[".to_owned()), ErrorCode::TagInvalidValueRegex),
            (DomainError::TagRuleViolation, ErrorCode::TagRuleViolation),
            (DomainError::InvalidTagValue, ErrorCode::TagValueRegexMismatch),
            (DomainError::InvalidBookMetadata { field: "published_date" }, ErrorCode::BookInvalidPublishedDate),
            (DomainError::InvalidLocator { kind: "reading_unit_offset" }, ErrorCode::BookInvalidReadingUnitOffset),
            (DomainError::InvalidAnnotation { kind: "bookmark_label" }, ErrorCode::BookmarkInvalidLabel),
            (DomainError::InvalidIdentity { kind: "username" }, ErrorCode::ConfigInvalid),
            (DomainError::EmptyCollection, ErrorCode::ConfigInvalid),
        ];
        assert_eq!(DomainError::ReservedNamePrefix.error_code().code(), 4001);
        assert_eq!(DomainError::TagRuleViolation.error_code().code(), 4008);
        for (err, expected) in cases {
            assert_eq!(err.error_code(), expected);
        }
    }
}
