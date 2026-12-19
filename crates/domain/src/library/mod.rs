//! Library core domain (`L1: domain::library`).

pub mod annotation;
pub mod book;
pub mod group;
pub mod lifecycle;
pub mod tag;

pub use annotation::{
    AnnotationId, BookSpanSnapshot, BookmarkId, BookmarkLabel, BookmarkSnapshot,
    HighlightAppearance, HighlightColor, HighlightStyle, SpanId, SpanQuote,
};
pub use book::{
    BookAuthor, BookDescription, BookId, BookIdentifier, BookLanguage, BookMetadataSnapshot,
    BookPublishedDate, BookPublisher, BookSnapshot, BookSubtitle, BookTitle, BookType, FileSize,
    MAX_BOOK_AUTHORS, PageCount,
};
pub use group::{FlatGroupTree, GroupId, GroupName, GroupSnapshot, GroupTopoNode};
pub use lifecycle::ArchiveState;
pub use tag::{
    BookTagSnapshot, CompiledTagRegex, FlatTagTree, TagColor, TagId, TagName, TagSnapshot,
    TagTopoNode, TagValue, TagValueRule,
};

use crate::DomainError;

/// Tier P-2 (`附录 C.2`): Non-empty reserved temporary sentinel prefix.
/// Legal `BookTitle`, `GroupName`, and `TagName` MUST NOT start with this prefix.
pub const RESERVED_TEMP_NAME_PREFIX: &str = "__shiro_tmp_";

pub(super) fn validate_domain_name(
    raw: &str,
    reject_path_seps: bool,
    invalid_err: DomainError,
) -> Result<(), DomainError> {
    if raw.trim().starts_with(RESERVED_TEMP_NAME_PREFIX) {
        return Err(DomainError::ReservedNamePrefix);
    }
    if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
        return Err(invalid_err);
    }
    if reject_path_seps && raw.contains(['/', '\\']) {
        return Err(invalid_err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{BookId, BookmarkId, GroupId, SpanId, TagId};
    use crate::DomainError;

    #[test]
    fn domain_entity_ids_parse_and_reject_invalid() -> Result<(), DomainError> {
        let sample = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0042);
        let raw = sample.to_string();
        for id in [
            BookId::parse(&raw)?.into_inner(),
            GroupId::parse(&raw)?.into_inner(),
            TagId::parse(&raw)?.into_inner(),
            BookmarkId::parse(&raw)?.into_inner(),
            SpanId::parse(&raw)?.into_inner(),
        ] {
            assert_eq!(id, sample);
        }
        assert_eq!(Uuid::from(BookId::from(sample)), sample);
        assert_eq!(BookId::new().into_inner().get_version_num(), 7);
        assert_eq!(BookId::parse("bad"), Err(DomainError::InvalidId("bad".to_owned())));
        Ok(())
    }
}
