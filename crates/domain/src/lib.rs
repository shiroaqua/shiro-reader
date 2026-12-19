//! Pure business domain core for ShiroReader (`L1: domain`).
//!
//! Strictly zero I/O, zero asynchronous runtime, zero HLC, and zero ORM coupling.

pub mod error;
pub mod library;
mod macros;
pub mod primitives;
pub mod reading;

pub use error::DomainError;
pub use library::{
    AnnotationId, ArchiveState, BookAuthor, BookDescription, BookId, BookIdentifier, BookLanguage,
    BookMetadataSnapshot, BookPublishedDate, BookPublisher, BookSnapshot, BookSpanSnapshot,
    BookSubtitle, BookTagSnapshot, BookTitle, BookType, BookmarkId, BookmarkLabel,
    BookmarkSnapshot, CompiledTagRegex, FileSize, FlatGroupTree, FlatTagTree, GroupId, GroupName,
    GroupSnapshot, GroupTopoNode, HighlightAppearance, HighlightColor, HighlightStyle,
    MAX_BOOK_AUTHORS, PageCount, RESERVED_TEMP_NAME_PREFIX, SpanId, SpanQuote, TagColor, TagId,
    TagName, TagSnapshot, TagTopoNode, TagValue, TagValueRule,
};
pub use primitives::{ContentHash, Timestamp};
pub use reading::{
    BookProgression, BookmarkLocator, EpubFragment, EpubPointCfi, EpubPointTarget, EpubRangeCfi,
    EpubResourcePath, HighlightLocator, NavigationLocator, NormalizedRect, PdfDestination,
    PdfPageRects, PdfSelectionTarget, ReadingUnitOffset, SectionKey,
};
