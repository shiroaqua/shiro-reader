use std::{collections::HashSet, future::Future, io, pin::Pin};

use blake3::Hash;
use bytes::Bytes;
use futures_util::Stream;
use crate::domain::library::{
    book::{
        entity::{Book, BookChange, BookMetadata, BookMetadataChange, Bookmark, BookmarkChange},
        locator::SectionKey,
        navigation::BookNavigation,
        value_objects::{
            BookAuthor, BookDescription, BookId, BookIdentifier, BookLanguage, BookPublishedDate,
            BookPublisher, BookSubtitle, BookType, BookmarkId,
        },
    },
    group::{
        entity::{BookGroup, BookGroupChange},
        value_objects::{GroupId, GroupStatus},
    },
    span::{
        entity::{BookSpan, BookSpanChange},
        value_objects::BookSpanId,
    },
    tag::{
        entity::{BookTag, BookTagChange, TagDefinition, TagDefinitionChange},
        value_objects::TagId,
    },
};
use tokio::io::AsyncRead;

pub type CoverByteStream = Pin<Box<dyn Stream<Item = io::Result<Bytes>> + Send + 'static>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryInvalidation {
    BookAdded {
        book_id: BookId,
        has_tags: bool,
    },
    BookRenamed {
        book_id: BookId,
    },
    BookMetadataEdited {
        book_id: BookId,
    },
    BookSyncStateChanged {
        book_id: BookId,
    },
    BooksArchived {
        book_ids: Vec<BookId>,
    },
    BookRestored {
        book_id: BookId,
    },
    ArchivedBooksPurged {
        book_ids: Vec<BookId>,
    },
    BooksGroupChanged {
        book_ids: Vec<BookId>,
    },
    BookBookmarksChanged {
        book_id: BookId,
    },
    BookHighlightsChanged {
        book_id: BookId,
    },
    GroupTreeChanged,
    GroupDissolved {
        moved_book_ids: Vec<BookId>,
        archived_items_affected: bool,
    },
    GroupArchived {
        book_ids: Vec<BookId>,
    },
    GroupRestored {
        book_ids: Vec<BookId>,
    },
    ArchivedGroupsPurged {
        group_ids: Vec<GroupId>,
        book_ids: Vec<BookId>,
    },
    TagTreeChanged,
    TagUndefined,
    BookTagBindingsChanged {
        book_id: BookId,
    },
    BookFileStored {
        file_hash: Hash,
    },
}

pub trait InvalidationSink: Send + Sync {
    fn invalidate(&self, invalidation: LibraryInvalidation);
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct NoopInvalidationSink;

impl InvalidationSink for NoopInvalidationSink {
    #[inline]
    fn invalidate(&self, _invalidation: LibraryInvalidation) {}
}

#[derive(Debug, thiserror::Error)]
pub enum BookRepositoryError {
    #[error("book not found")]
    NotFound,

    #[error("group not found")]
    GroupNotFound,

    #[error("book title conflict")]
    TitleConflict,

    #[error("bookmark not found")]
    BookmarkNotFound,

    #[error("bookmark already exists at this location")]
    BookmarkAlreadyExists,

    #[error("book span not found")]
    SpanNotFound,

    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BookWriteGuard {
    pub file_hash: Hash,
    pub book_type: BookType,
    pub page_count: Option<u32>,
    pub is_archived: bool,
}

pub trait BookRepository: Clone + Send + Sync + 'static {
    type Tx<'a>: BookTransaction + Send + 'a
    where
        Self: 'a;

    fn begin_transaction(
        &mut self,
    ) -> impl Future<Output = Result<Self::Tx<'_>, BookRepositoryError>> + Send;
}

pub trait BookTransaction: Send {
    fn create_book(
        &mut self,
        book: Book,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn create_metadata(
        &mut self,
        metadata: BookMetadata,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn find_book_write_guard(
        &mut self,
        id: &BookId,
    ) -> impl Future<Output = Result<BookWriteGuard, BookRepositoryError>> + Send;

    fn find_by_id(
        &mut self,
        id: &BookId,
    ) -> impl Future<Output = Result<Book, BookRepositoryError>> + Send;

    fn find_by_ids(
        &mut self,
        ids: &[BookId],
    ) -> impl Future<Output = Result<Vec<Book>, BookRepositoryError>> + Send;

    fn find_metadata_by_book_id(
        &mut self,
        book_id: &BookId,
    ) -> impl Future<Output = Result<BookMetadata, BookRepositoryError>> + Send;

    fn find_metadata_by_book_ids(
        &mut self,
        book_ids: &[BookId],
    ) -> impl Future<Output = Result<Vec<BookMetadata>, BookRepositoryError>> + Send;

    fn list_active_titles_in_group(
        &mut self,
        group_id: Option<&GroupId>,
    ) -> impl Future<Output = Result<HashSet<String>, BookRepositoryError>> + Send;

    fn group_status(
        &mut self,
        id: &GroupId,
    ) -> impl Future<Output = Result<Option<GroupStatus>, BookRepositoryError>> + Send;

    fn apply_book_change(
        &mut self,
        change: BookChange<'_>,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn apply_metadata_change(
        &mut self,
        change: BookMetadataChange<'_>,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn delete_books(
        &mut self,
        books: Vec<Book>,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn list_tag_bindings(
        &mut self,
        book_ids: &[BookId],
    ) -> impl Future<Output = Result<Vec<BookTag>, BookRepositoryError>> + Send;

    fn apply_tag_binding_change(
        &mut self,
        change: BookTagChange<'_>,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn find_bookmark_by_id(
        &mut self,
        id: &BookmarkId,
    ) -> impl Future<Output = Result<Bookmark, BookRepositoryError>> + Send;

    fn list_bookmarks_by_book_and_section(
        &mut self,
        book_id: &BookId,
        section: &SectionKey,
    ) -> impl Future<Output = Result<Vec<Bookmark>, BookRepositoryError>> + Send;

    fn create_bookmark(
        &mut self,
        bookmark: Bookmark,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn apply_bookmark_change(
        &mut self,
        change: BookmarkChange<'_>,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn delete_bookmark(
        &mut self,
        id: &BookmarkId,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn find_span_by_id(
        &mut self,
        id: &BookSpanId,
    ) -> impl Future<Output = Result<BookSpan, BookRepositoryError>> + Send;

    fn list_spans_by_book_and_section(
        &mut self,
        book_id: &BookId,
        section: &SectionKey,
    ) -> impl Future<Output = Result<Vec<BookSpan>, BookRepositoryError>> + Send;

    fn create_span(
        &mut self,
        span: BookSpan,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn apply_span_change(
        &mut self,
        change: BookSpanChange<'_>,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn delete_span(
        &mut self,
        id: &BookSpanId,
    ) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;

    fn commit(self) -> impl Future<Output = Result<(), BookRepositoryError>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum GroupRepositoryError {
    #[error("group not found")]
    NotFound,

    #[error("parent group not found")]
    ParentNotFound,

    #[error("a sibling group with this name already exists")]
    SiblingNameConflict,

    #[error("book title conflict")]
    BookTitleConflict,

    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}

pub trait GroupRepository: Clone + Send + Sync + 'static {
    type Tx<'a>: GroupTransaction + Send + 'a
    where
        Self: 'a;

    fn begin_transaction(
        &mut self,
    ) -> impl Future<Output = Result<Self::Tx<'_>, GroupRepositoryError>> + Send;
}

pub trait GroupTransaction: Send {
    fn create_group(
        &mut self,
        group: BookGroup,
    ) -> impl Future<Output = Result<(), GroupRepositoryError>> + Send;

    fn find_group_by_id(
        &mut self,
        id: &GroupId,
    ) -> impl Future<Output = Result<BookGroup, GroupRepositoryError>> + Send;

    fn find_groups_by_ids(
        &mut self,
        ids: &[GroupId],
    ) -> impl Future<Output = Result<Vec<BookGroup>, GroupRepositoryError>> + Send;

    fn group_status(
        &mut self,
        id: &GroupId,
    ) -> impl Future<Output = Result<Option<GroupStatus>, GroupRepositoryError>> + Send;

    fn list_active_groups(
        &mut self,
    ) -> impl Future<Output = Result<Vec<BookGroup>, GroupRepositoryError>> + Send;

    fn list_active_group_names_under(
        &mut self,
        parent_id: Option<&GroupId>,
    ) -> impl Future<Output = Result<HashSet<String>, GroupRepositoryError>> + Send;

    fn list_independent_archived_child_groups(
        &mut self,
        parent_ids: &[GroupId],
    ) -> impl Future<Output = Result<Vec<BookGroup>, GroupRepositoryError>> + Send;

    fn list_groups_archived_under_roots(
        &mut self,
        root_ids: &[GroupId],
    ) -> impl Future<Output = Result<Vec<BookGroup>, GroupRepositoryError>> + Send;

    fn apply_group_change(
        &mut self,
        change: BookGroupChange<'_>,
    ) -> impl Future<Output = Result<(), GroupRepositoryError>> + Send;

    fn delete_groups(
        &mut self,
        groups: Vec<BookGroup>,
    ) -> impl Future<Output = Result<(), GroupRepositoryError>> + Send;

    fn list_active_books_in_groups(
        &mut self,
        group_ids: &[GroupId],
    ) -> impl Future<Output = Result<Vec<Book>, GroupRepositoryError>> + Send;

    fn list_independent_archived_books_in_groups(
        &mut self,
        group_ids: &[GroupId],
    ) -> impl Future<Output = Result<Vec<Book>, GroupRepositoryError>> + Send;

    fn list_books_archived_under_roots(
        &mut self,
        root_ids: &[GroupId],
    ) -> impl Future<Output = Result<Vec<Book>, GroupRepositoryError>> + Send;

    fn list_active_titles_in_group(
        &mut self,
        group_id: Option<&GroupId>,
    ) -> impl Future<Output = Result<HashSet<String>, GroupRepositoryError>> + Send;

    fn apply_book_change(
        &mut self,
        change: BookChange<'_>,
    ) -> impl Future<Output = Result<(), GroupRepositoryError>> + Send;

    fn delete_books(
        &mut self,
        books: Vec<Book>,
    ) -> impl Future<Output = Result<(), GroupRepositoryError>> + Send;

    fn find_metadata_by_book_ids(
        &mut self,
        book_ids: &[BookId],
    ) -> impl Future<Output = Result<Vec<BookMetadata>, GroupRepositoryError>> + Send;

    fn apply_metadata_change(
        &mut self,
        change: BookMetadataChange<'_>,
    ) -> impl Future<Output = Result<(), GroupRepositoryError>> + Send;

    fn list_tag_bindings(
        &mut self,
        book_ids: &[BookId],
    ) -> impl Future<Output = Result<Vec<BookTag>, GroupRepositoryError>> + Send;

    fn apply_tag_binding_change(
        &mut self,
        change: BookTagChange<'_>,
    ) -> impl Future<Output = Result<(), GroupRepositoryError>> + Send;

    fn commit(self) -> impl Future<Output = Result<(), GroupRepositoryError>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum TagRepositoryError {
    #[error("tag not found")]
    NotFound,

    #[error("parent tag not found")]
    ParentNotFound,

    #[error("a sibling tag with this name already exists")]
    SiblingNameConflict,

    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}

pub trait TagRepository: Clone + Send + Sync + 'static {
    type Tx<'a>: TagTransaction + Send + 'a
    where
        Self: 'a;

    fn create(
        &self,
        definition: TagDefinition,
    ) -> impl Future<Output = Result<(), TagRepositoryError>> + Send;

    fn begin_transaction(
        &mut self,
    ) -> impl Future<Output = Result<Self::Tx<'_>, TagRepositoryError>> + Send;
}

pub trait TagTransaction: Send {
    fn find_definition_by_id(
        &mut self,
        id: &TagId,
    ) -> impl Future<Output = Result<TagDefinition, TagRepositoryError>> + Send;

    fn definition_exists(
        &mut self,
        id: &TagId,
    ) -> impl Future<Output = Result<bool, TagRepositoryError>> + Send;

    fn list_definitions(
        &mut self,
    ) -> impl Future<Output = Result<Vec<TagDefinition>, TagRepositoryError>> + Send;

    fn apply_definition_change(
        &mut self,
        change: TagDefinitionChange<'_>,
    ) -> impl Future<Output = Result<(), TagRepositoryError>> + Send;

    fn delete_definitions(
        &mut self,
        definitions: Vec<TagDefinition>,
    ) -> impl Future<Output = Result<(), TagRepositoryError>> + Send;

    fn active_book_exists(
        &mut self,
        book_id: &BookId,
    ) -> impl Future<Output = Result<bool, TagRepositoryError>> + Send;

    fn find_binding(
        &mut self,
        book_id: &BookId,
        tag_id: &TagId,
    ) -> impl Future<Output = Result<Option<BookTag>, TagRepositoryError>> + Send;

    fn create_binding(
        &mut self,
        binding: BookTag,
    ) -> impl Future<Output = Result<(), TagRepositoryError>> + Send;

    fn apply_binding_change(
        &mut self,
        change: BookTagChange<'_>,
    ) -> impl Future<Output = Result<(), TagRepositoryError>> + Send;

    fn delete_binding(
        &mut self,
        binding: BookTag,
    ) -> impl Future<Output = Result<(), TagRepositoryError>> + Send;

    fn commit(self) -> impl Future<Output = Result<(), TagRepositoryError>> + Send;
}

/// Metadata for a stored book file.
pub trait BookFileMetadata: Clone + Send + Sync + 'static {
    fn book_type(&self) -> BookType;

    fn file_size(&self) -> u64;

    fn page_count(&self) -> impl Future<Output = Option<u32>> + Send;

    fn subtitle(&self) -> impl Future<Output = Option<BookSubtitle>> + Send;

    fn authors(&self) -> impl Future<Output = Vec<BookAuthor>> + Send;

    fn publisher(&self) -> impl Future<Output = Option<BookPublisher>> + Send;

    fn published_date(&self) -> impl Future<Output = Option<BookPublishedDate>> + Send;

    fn language(&self) -> impl Future<Output = Option<BookLanguage>> + Send;

    fn description(&self) -> impl Future<Output = Option<BookDescription>> + Send;

    fn identifier(&self) -> impl Future<Output = Option<BookIdentifier>> + Send;
}

#[derive(Debug)]
pub struct OpenedBookFile<R> {
    pub reader: R,
    pub total_size: u64,
    pub offset: u64,
    pub length: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum BookFileStorageError {
    #[error("book file not found")]
    NotFound,

    #[error("book file already exists")]
    AlreadyExists,

    #[error("byte range (offset={offset}, len={len:?}) out of bounds for file size {file_size}")]
    RangeOutOfBounds {
        offset: u64,
        len: Option<u64>,
        file_size: u64,
    },

    #[error("book file hash mismatch")]
    HashMismatch,

    #[error("unsupported book file format or container version")]
    Unsupported,

    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Append-only content-addressed book file storage.
///
/// Validated and persisted book files are never deleted.
pub trait BookFileStore: Send + Sync + 'static {
    type Reader: AsyncRead + Unpin + Send + 'static;
    type Metadata: BookFileMetadata;

    fn contains(&self, hash: &Hash) -> bool;

    fn get_metadata(&self, hash: &Hash) -> Option<Self::Metadata>;

    fn get_book_type(&self, hash: &Hash) -> Option<BookType>;

    fn import<R>(
        &self,
        hash: &Hash,
        reader: R,
    ) -> impl Future<Output = Result<(), BookFileStorageError>> + Send
    where
        R: AsyncRead + Unpin + Send;

    /// Opens a sequential bounded stream over `[offset .. offset + length)` for streaming transfer.
    fn open_range(
        &self,
        hash: &Hash,
        offset: u64,
        length: Option<u64>,
    ) -> impl Future<Output = Result<OpenedBookFile<Self::Reader>, BookFileStorageError>> + Send;

    /// Reads an exact byte slice `[offset .. offset + len)` for random-access archive parsing.
    fn read_exact_at(
        &self,
        hash: &Hash,
        offset: u64,
        len: usize,
    ) -> impl Future<Output = Result<Bytes, BookFileStorageError>> + Send;

    fn open(
        &self,
        hash: &Hash,
    ) -> impl Future<Output = Result<Self::Reader, BookFileStorageError>> + Send {
        async move { self.open_range(hash, 0, None).await.map(|opened| opened.reader) }
    }

    fn open_cover(
        &self,
        hash: Hash,
    ) -> impl Future<Output = Result<(CoverByteStream, String), BookFileStorageError>> + Send;

    /// Extracts the unified navigation index (TOC and linear units) from a stored book file.
    ///
    /// Returns an empty [`BookNavigation`] if extraction fails for any reason.
    fn extract_navigation(
        &self,
        hash: &Hash,
    ) -> impl Future<Output = BookNavigation> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_invalidation_sink_is_zero_sized() {
        assert_eq!(std::mem::size_of::<NoopInvalidationSink>(), 0);
    }
}
