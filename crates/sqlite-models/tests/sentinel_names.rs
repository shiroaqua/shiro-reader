//! Contract tests for `sqlite_models::temp_sentinel_name` and `RESERVED_TEMP_NAME_PREFIX` rejection.

use domain::{
    BookId, BookTitle, BookmarkId, DomainError, GroupId, GroupName, RESERVED_TEMP_NAME_PREFIX,
    SpanId, TagId, TagName,
};
use sqlite_models::temp_sentinel_name;
use sync_kernel::EntityRef;
use uuid::Uuid;

#[test]
fn temp_sentinel_names_match_reserved_prefix_are_unique_and_rejected_by_domain_names() {
    let bid = BookId::from(Uuid::from_u128(1));
    let bid_other = BookId::from(Uuid::from_u128(11));
    let gid = GroupId::from(Uuid::from_u128(2));
    let tid = TagId::from(Uuid::from_u128(3));
    let bmid = BookmarkId::from(Uuid::from_u128(4));
    let spid = SpanId::from(Uuid::from_u128(5));

    let book_sentinel = temp_sentinel_name(EntityRef::Book(bid));
    let book_other_sentinel = temp_sentinel_name(EntityRef::Book(bid_other));
    let group_sentinel = temp_sentinel_name(EntityRef::Group(gid));
    let tag_sentinel = temp_sentinel_name(EntityRef::Tag(tid));
    let bookmark_sentinel = temp_sentinel_name(EntityRef::Bookmark(bmid));
    let span_sentinel = temp_sentinel_name(EntityRef::Span(spid));

    assert_eq!(book_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", bid.into_inner()));
    assert_eq!(book_other_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", bid_other.into_inner()));
    assert_eq!(group_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", gid.into_inner()));
    assert_eq!(tag_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", tid.into_inner()));
    assert_eq!(bookmark_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", bmid.into_inner()));
    assert_eq!(span_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", spid.into_inner()));
    assert_ne!(book_sentinel, book_other_sentinel);
    assert_ne!(book_sentinel, group_sentinel);
    assert_ne!(group_sentinel, tag_sentinel);
    assert_ne!(bookmark_sentinel, span_sentinel);

    for sentinel in [
        book_sentinel,
        book_other_sentinel,
        group_sentinel,
        tag_sentinel,
        bookmark_sentinel,
        span_sentinel,
    ] {
        assert!(sentinel.starts_with(RESERVED_TEMP_NAME_PREFIX));
        assert_eq!(BookTitle::parse(sentinel.clone()), Err(DomainError::ReservedNamePrefix));
        assert_eq!(GroupName::parse(sentinel.clone()), Err(DomainError::ReservedNamePrefix));
        assert_eq!(TagName::parse(sentinel.clone()), Err(DomainError::ReservedNamePrefix));

        let json = serde_json::to_string(&sentinel).expect("serialize sentinel string");
        assert!(serde_json::from_str::<BookTitle>(&json).is_err());
        assert!(serde_json::from_str::<GroupName>(&json).is_err());
        assert!(serde_json::from_str::<TagName>(&json).is_err());
    }
}
