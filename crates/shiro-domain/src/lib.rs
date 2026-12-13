//! Pure business domain core for ShiroReader (`L1: shiro-domain`).
//!
//! Strictly zero I/O, zero asynchronous runtime, zero system clock, zero HLC, and zero ORM coupling.

pub mod annotation;
pub mod collections;
pub mod constants;
pub mod error;
pub mod identity;
pub mod ids;
pub mod locator;
pub mod metadata;
pub mod names;
pub mod primitives;
pub mod snapshots;
pub mod tag;
pub mod trees;

pub use annotation::{
    BookmarkLabel, HighlightAppearance, HighlightColor, HighlightStyle, SpanQuote,
};
pub use collections::{NonEmptySet, NonEmptyVec};
pub use constants::RESERVED_TEMP_NAME_PREFIX;
pub use error::DomainError;
pub use identity::{DeviceAlias, DeviceModel, UserName};
pub use ids::{
    AnnotationId, BookId, BookmarkId, CommandId, DeviceId, EntityRef, GroupId, RecordId, ServerId,
    SessionId, SpanId, TagId, UserId, temp_sentinel_name,
};
pub use locator::{
    BookProgression, BookmarkLocator, EpubFragment, EpubPointCfi, EpubPointTarget, EpubRangeCfi,
    EpubResourcePath, HighlightLocator, NavigationLocator, NormalizedRect, PdfDestination,
    PdfPageRects, PdfSelectionTarget, ReadingUnitOffset, SectionKey,
};
pub use metadata::{
    BookAuthor, BookAuthorsView, BookDescription, BookIdentifier, BookLanguage, BookPublishedDate,
    BookPublisher, BookSubtitle, MAX_BOOK_AUTHORS,
};
pub use names::{BookTitle, CanonicalStem, GroupName, TagName};
pub use primitives::{
    ArchiveState, BookType, ChainHash, ContentHash, FileSize, PageCount, Timestamp,
};
pub use snapshots::{
    BookMetadataSnapshot, BookSnapshot, BookSpanSnapshot, BookTagSnapshot, BookmarkSnapshot,
    GroupSnapshot, TagSnapshot,
};
pub use tag::{CompiledTagRegex, TagColor, TagValue, TagValueRule};
pub use trees::{FlatGroupTree, FlatTagTree, GroupTopoNode, TagTopoNode};
