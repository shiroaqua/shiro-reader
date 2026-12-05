use std::{
    collections::{HashMap, HashSet},
    io::{self, Cursor, ErrorKind},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use blake3::Hash;
use bytes::Bytes;
use futures_util::StreamExt;
use uuid::Uuid;
use shiro_core::{
    application::library::{
        book::{
            commands::BookCommand,
            dto::{
                ArchivedBookDto, ArchivedItemDto, BookDetailDto, BookFileDescriptor,
                BookMetadataOutput, BookNavigationOutput, BookSummaryDto, BookSyncState,
                BookmarkLocatorDto, EpubNavTargetDto, EpubPointTargetDto, EpubRangeTargetDto,
                HighlightAppearanceDto, HighlightLocatorDto, HighlightStyleDto,
                NavigationLocatorDto, NormalizedRectDto, PdfDestDto, PdfPageRectsDto,
                PdfSelectionTargetDto,
            },
            errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
            file::{
                errors::BookFileApplicationError,
                service::{BookFileService, UploadTimeoutPolicy},
            },
            queries::{
                GetBookCoverQuery, GetBookFileDescriptorQuery, GetBookNavigationQuery,
                OpenBookFileRangeQuery,
            },
            service::{BookCommandService, BookQueryService},
        },
        context::LibraryContext,
        errors::LibraryApplicationError,
        group::dto::{
            ArchivedGroupDto, ArchivedGroupPreviewBookDto, GroupOutput, GroupTreeNodeOutput,
        },
        ports::{
            BookFileMetadata, BookFileStorageError, BookFileStore, BookRepository,
            BookRepositoryError, BookTransaction, BookWriteGuard, CoverByteStream,
            GroupRepository, GroupRepositoryError, GroupTransaction, InvalidationSink,
            LibraryInvalidation, OpenedBookFile, TagRepository, TagRepositoryError, TagTransaction,
        },
        tag::{
            commands::TagCommand,
            dto::{BookTagIndexEntryDto, BookTagOutput},
            errors::TagApplicationError,
            service::{TagCommandService, TagQueryService},
        },
    },
    domain::library::{
        book::{
            entity::{
                Book, BookChange, BookMetadata, BookMetadataChange, Bookmark, BookmarkChange,
                BookmarkFields,
            },
            errors::{BookDomainError, BookmarkDomainError},
            locator::{
                BookAnchor, EpubAnchor, EpubFragment, EpubNavTarget, EpubPointTarget, EpubRangeCfi,
                EpubResourcePath, HighlightLocator, NavigationLocator, ReadingUnitOffset, SectionKey,
            },
            navigation::{BookNavigation, ReadingUnitDraft, TocEntryDraft},
            value_objects::{
                BookAuthor, BookDescription, BookType, BookHash, BookId, BookIdentifier,
                BookLanguage, BookPublishedDate, BookPublisher, BookStatus, BookSubtitle, BookTitle,
                BookmarkId, TocEntryFlags,
            },
        },
        group::{
            entity::{BookGroup, BookGroupChange},
            value_objects::{GroupId, GroupStatus},
        },
        span::{
            entity::{BookSpan, BookSpanChange, BookSpanFields},
            errors::BookSpanDomainError,
            value_objects::{BookSpanId, SpanQuote},
        },
        tag::{
            entity::{BookTag, BookTagChange, TagDefinition, TagDefinitionChange},
            errors::TagDomainError,
            value_objects::{TagColor, TagId, TagName, TagUndefineStrategy, TagValueRule},
        },
    },
    infrastructure::db::{
        models::{
            BookBookmarkRecord, BookGroupRecord, BookMetadataRecord, BookRecord, BookSpanRecord,
            BookSpanSectionRecord, BookTagRecord, TagDefinitionRecord,
        },
        scalars::{
            DbBookAuthors, DbBookSyncState, DbBookType, DbBookmarkLocator, DbFileSize,
            DbHighlightLocator, DbPageCount, DbTagValueRule, DbTimestamp,
        },
    },
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, ReadBuf},
    sync::oneshot,
};

fn empty_metadata_edit(id: impl Into<String>) -> BookCommand {
    BookCommand::EditMetadata {
        id: id.into(),
        subtitle: String::new(),
        authors: Vec::new(),
        publisher: String::new(),
        published_date: String::new(),
        language: String::new(),
        description: String::new(),
        identifier: String::new(),
    }
}

struct SaveGate {
    entered: Mutex<Option<oneshot::Sender<()>>>,
    release: tokio::sync::Mutex<Option<oneshot::Receiver<()>>>,
}

#[derive(Clone)]
struct MockBookFileMetadata {
    book_type: BookType,
    file_size: u64,
    page_count: Option<u32>,
    subtitle: Option<BookSubtitle>,
    authors: Vec<BookAuthor>,
    publisher: Option<BookPublisher>,
    published_date: Option<BookPublishedDate>,
    language: Option<BookLanguage>,
    description: Option<BookDescription>,
    identifier: Option<BookIdentifier>,
}

impl MockBookFileMetadata {
    fn new(book_type: BookType, file_size: u64) -> Self {
        Self {
            book_type,
            file_size,
            page_count: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        }
    }
}

impl BookFileMetadata for MockBookFileMetadata {
    fn book_type(&self) -> BookType {
        self.book_type
    }

    fn file_size(&self) -> u64 {
        self.file_size
    }

    async fn page_count(&self) -> Option<u32> {
        self.page_count
    }

    async fn subtitle(&self) -> Option<BookSubtitle> {
        self.subtitle.clone()
    }

    async fn authors(&self) -> Vec<BookAuthor> {
        self.authors.clone()
    }

    async fn publisher(&self) -> Option<BookPublisher> {
        self.publisher.clone()
    }

    async fn published_date(&self) -> Option<BookPublishedDate> {
        self.published_date
    }

    async fn language(&self) -> Option<BookLanguage> {
        self.language.clone()
    }

    async fn description(&self) -> Option<BookDescription> {
        self.description.clone()
    }

    async fn identifier(&self) -> Option<BookIdentifier> {
        self.identifier.clone()
    }
}

#[derive(Default)]
struct MockBookFileStore {
    files: Mutex<HashMap<Hash, (MockBookFileMetadata, Bytes)>>,
    covers: Mutex<HashMap<Hash, (Bytes, String)>>,
    navigations: Mutex<HashMap<Hash, BookNavigation>>,
    save_error: Mutex<Option<BookFileStorageError>>,
    open_error: Mutex<Option<BookFileStorageError>>,
    gate: Mutex<Option<Arc<SaveGate>>>,
    after_first_read_gate: Mutex<Option<Arc<SaveGate>>>,
    post_read_gate: Mutex<Option<Arc<SaveGate>>>,
}

impl MockBookFileStore {
    fn set_save_error(&self, err: BookFileStorageError) {
        *self.save_error.lock().unwrap() = Some(err);
    }

    fn set_open_error(&self, err: BookFileStorageError) {
        *self.open_error.lock().unwrap() = Some(err);
    }

    fn set_cover(&self, hash: Hash, data: Bytes, mime: impl Into<String>) {
        self.covers.lock().unwrap().insert(hash, (data, mime.into()));
    }

    fn set_navigation(&self, hash: Hash, navigation: BookNavigation) {
        self.navigations.lock().unwrap().insert(hash, navigation);
    }

    fn set_file_metadata(&self, hash: Hash, metadata: MockBookFileMetadata) {
        if let Some((existing, _)) = self.files.lock().unwrap().get_mut(&hash) {
            *existing = metadata;
        }
    }

    fn insert_existing(&self, hash: Hash, book_type: Option<BookType>) {
        if let Some(book_type) = book_type {
            self.files
                .lock()
                .unwrap()
                .insert(hash, (MockBookFileMetadata::new(book_type, 0), Bytes::new()));
        }
    }

    fn insert_book_file(&self, hash: Hash, book_type: BookType, data: Bytes) {
        self.insert_book_file_with_pages(hash, book_type, data, None);
    }

    fn insert_book_file_with_pages(
        &self,
        hash: Hash,
        book_type: BookType,
        data: Bytes,
        page_count: Option<u32>,
    ) {
        let mut meta = MockBookFileMetadata::new(book_type, data.len() as u64);
        meta.page_count = page_count;
        self.files.lock().unwrap().insert(hash, (meta, data));
    }

    fn set_gate(&self, gate: Arc<SaveGate>) {
        *self.gate.lock().unwrap() = Some(gate);
    }

    fn set_after_first_read_gate(&self, gate: Arc<SaveGate>) {
        *self.after_first_read_gate.lock().unwrap() = Some(gate);
    }

    fn set_post_read_gate(&self, gate: Arc<SaveGate>) {
        *self.post_read_gate.lock().unwrap() = Some(gate);
    }
}

impl BookFileStore for MockBookFileStore {
    type Reader = Cursor<Bytes>;
    type Metadata = MockBookFileMetadata;

    fn contains(&self, hash: &Hash) -> bool {
        self.files.lock().unwrap().contains_key(hash)
    }

    fn get_metadata(&self, key: &Hash) -> Option<Self::Metadata> {
        self.files
            .lock()
            .unwrap()
            .get(key)
            .map(|(meta, _)| meta.clone())
    }

    fn get_book_type(&self, key: &Hash) -> Option<BookType> {
        self.files
            .lock()
            .unwrap()
            .get(key)
            .map(|(meta, _)| meta.book_type)
    }

    async fn import<R>(&self, hash: &Hash, mut reader: R) -> Result<(), BookFileStorageError>
    where
        R: AsyncRead + Unpin + Send,
    {
        let gate = self.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            if let Some(tx) = gate.entered.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = gate.release.lock().await.take() {
                let _ = rx.await;
            }
        }

        if let Some(err) = self.save_error.lock().unwrap().take() {
            return Err(err);
        }

        let mut buf = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            let after_first = self.after_first_read_gate.lock().unwrap().take();
            if let Some(gate) = after_first {
                if let Some(tx) = gate.entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = gate.release.lock().await.take() {
                    let _ = rx.await;
                }
            }
        }

        let post_gate = self.post_read_gate.lock().unwrap().take();
        if let Some(gate) = post_gate {
            if let Some(tx) = gate.entered.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = gate.release.lock().await.take() {
                let _ = rx.await;
            }
        }

        let data = Bytes::from(buf);
        self.files.lock().unwrap().insert(
            *hash,
            (
                MockBookFileMetadata::new(BookType::EPUB, data.len() as u64),
                data,
            ),
        );
        Ok(())
    }

    async fn open_range(
        &self,
        hash: &Hash,
        offset: u64,
        length: Option<u64>,
    ) -> Result<OpenedBookFile<Self::Reader>, BookFileStorageError> {
        if let Some(err) = self.open_error.lock().unwrap().take() {
            return Err(err);
        }
        let Some((meta, data)) = self.files.lock().unwrap().get(hash).cloned() else {
            return Err(BookFileStorageError::NotFound);
        };
        let file_size = meta.file_size;
        let is_empty_req =
            length == Some(0) || (file_size == 0 && offset == 0 && length.is_none());
        let in_bounds = if is_empty_req {
            offset <= file_size
        } else {
            offset < file_size
        };
        if !in_bounds {
            return Err(BookFileStorageError::RangeOutOfBounds {
                offset,
                len: length,
                file_size,
            });
        }
        let remaining = file_size - offset;
        let actual_len = length.map_or(remaining, |n| n.min(remaining));
        let start = usize::try_from(offset).unwrap();
        let end = start + usize::try_from(actual_len).unwrap();
        Ok(OpenedBookFile {
            reader: Cursor::new(data.slice(start..end)),
            total_size: file_size,
            offset,
            length: actual_len,
        })
    }

    async fn read_exact_at(
        &self,
        hash: &Hash,
        offset: u64,
        len: usize,
    ) -> Result<Bytes, BookFileStorageError> {
        if let Some(err) = self.open_error.lock().unwrap().take() {
            return Err(err);
        }
        let Some((meta, data)) = self.files.lock().unwrap().get(hash).cloned() else {
            return Err(BookFileStorageError::NotFound);
        };
        let file_size = meta.file_size;
        if len == 0 {
            return if offset <= file_size {
                Ok(Bytes::new())
            } else {
                Err(BookFileStorageError::RangeOutOfBounds {
                    offset,
                    len: Some(0),
                    file_size,
                })
            };
        }
        let len_u64 = u64::try_from(len).map_err(|_| BookFileStorageError::RangeOutOfBounds {
            offset,
            len: Some(u64::MAX),
            file_size,
        })?;
        let Some(end) = offset.checked_add(len_u64) else {
            return Err(BookFileStorageError::RangeOutOfBounds {
                offset,
                len: Some(len_u64),
                file_size,
            });
        };
        if end > file_size {
            return Err(BookFileStorageError::RangeOutOfBounds {
                offset,
                len: Some(len_u64),
                file_size,
            });
        }
        Ok(data.slice(offset as usize..end as usize))
    }

    async fn open_cover(
        &self,
        hash: Hash,
    ) -> Result<(CoverByteStream, String), BookFileStorageError> {
        let Some((data, mime)) = self.covers.lock().unwrap().get(&hash).cloned() else {
            return Err(BookFileStorageError::NotFound);
        };
        let stream: CoverByteStream = Box::pin(futures_util::stream::once(async move { Ok(data) }));
        Ok((stream, mime))
    }

    async fn extract_navigation(&self, hash: &Hash) -> BookNavigation {
        self.navigations
            .lock()
            .unwrap()
            .get(hash)
            .cloned()
            .unwrap_or_else(BookNavigation::empty)
    }
}

async fn new_test_db() -> toasty::Db {
    let db = toasty::Db::builder()
        .models(toasty::models!(
            BookGroupRecord,
            BookRecord,
            BookMetadataRecord,
            TagDefinitionRecord,
            BookTagRecord,
            BookBookmarkRecord,
            BookSpanRecord,
            BookSpanSectionRecord,
        ))
        .max_pool_size(1)
        .build(toasty_driver_sqlite::Sqlite::in_memory())
        .await
        .expect("build in-memory toasty db");
    db.push_schema().await.expect("push toasty schema");
    db
}

fn to_book_group_record(group: &BookGroup) -> BookGroupRecord {
    let inner = group.clone().into_inner();
    BookGroupRecord {
        id: inner.id.as_uuid(),
        name: inner.name.into_inner(),
        parent_id: inner.parent_id.map(|id| id.as_uuid()),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        archived_at: inner.archived_at.map(DbTimestamp),
        archived_root_group_id: inner.archived_root_group_id.map(|id| id.as_uuid()),
    }
}

fn to_book_record(book: &Book) -> BookRecord {
    let inner = book.clone().into_inner();
    BookRecord {
        id: inner.id.as_uuid(),
        title: inner.title.into_inner(),
        file_hash: inner.hash.as_hash().to_hex().to_string(),
        book_type: DbBookType(inner.book_type),
        file_size: DbFileSize(inner.file_size),
        sync_state: DbBookSyncState(inner.sync_state),
        group_id: inner.group_id.map(|id| id.as_uuid()),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        archived_at: inner.archived_at.map(DbTimestamp),
        archived_root_group_id: inner.archived_root_group_id.map(|id| id.as_uuid()),
    }
}

fn to_metadata_record(metadata: &BookMetadata) -> BookMetadataRecord {
    let inner = metadata.clone().into_inner();
    BookMetadataRecord {
        book_id: inner.book_id.as_uuid(),
        subtitle: inner.subtitle.map(Into::into),
        authors: DbBookAuthors(inner.authors.into_iter().map(Into::into).collect()),
        publisher: inner.publisher.map(Into::into),
        published_date: inner.published_date.map(|date| date.to_string()),
        language: inner.language.map(Into::into),
        description: inner.description.map(Into::into),
        identifier: inner.identifier.map(Into::into),
        page_count: inner.page_count.map(DbPageCount),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        archived_at: inner.archived_at.map(DbTimestamp),
    }
}

fn to_tag_def_record(definition: &TagDefinition) -> TagDefinitionRecord {
    let inner = definition.clone().into_inner();
    let (allows_value, value_regex) = inner.value_rule.into_inner();
    TagDefinitionRecord {
        id: inner.id.as_uuid(),
        name: inner.name.into_inner(),
        parent_id: inner.parent_id.map(|id| id.as_uuid()),
        color: inner.color.into_inner(),
        value_rule: DbTagValueRule(allows_value, value_regex),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}

fn to_book_tag_record(binding: &BookTag) -> BookTagRecord {
    let inner = binding.clone().into_inner();
    BookTagRecord {
        tag_id: inner.tag_id.as_uuid(),
        book_id: inner.book_id.as_uuid(),
        value: inner.value,
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        archived_at: inner.archived_at.map(DbTimestamp),
    }
}

fn to_bookmark_record(bookmark: &Bookmark) -> BookBookmarkRecord {
    let inner = bookmark.clone().into_inner();
    let section_key = inner.locator.section_key().as_key_str().into_owned();
    let unit_index = inner.locator.unit_index();
    BookBookmarkRecord {
        id: inner.id.as_uuid(),
        book_id: inner.book_id.as_uuid(),
        section_key,
        unit_index,
        progression: inner.progression.map(|p| p.value()),
        locator: DbBookmarkLocator((&inner.locator).into()),
        label: inner.label.map(|l| l.into_inner()),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}

fn to_span_records(span: &BookSpan) -> (BookSpanRecord, Vec<BookSpanSectionRecord>) {
    let inner = span.clone().into_inner();
    let section_key = inner.locator.section_key().as_key_str().into_owned();
    let unit_index = inner.locator.unit_index();
    let covered = inner.locator.covered_section_keys();
    let (style, color) = match inner.appearance {
        Some(appearance) => {
            let (style, color) = appearance.into_parts();
            (
                Some(style.as_str().to_owned()),
                color.map(|c| c.into_inner()),
            )
        }
        None => (None, None),
    };
    let span_id = inner.id.as_uuid();
    let book_id = inner.book_id.as_uuid();
    let record = BookSpanRecord {
        id: span_id,
        book_id,
        section_key,
        unit_index,
        progression: inner.progression.map(|p| p.value()),
        locator: DbHighlightLocator((&inner.locator).into()),
        quote: inner.quote.into_inner(),
        style,
        color,
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    };
    let sections = covered
        .into_iter()
        .map(|sk| BookSpanSectionRecord {
            span_id,
            book_id,
            section_key: sk.as_key_str().into_owned(),
        })
        .collect();
    (record, sections)
}

#[allow(clippy::too_many_arguments)]
async fn sync_all_to_db(
    db: &toasty::Db,
    groups: Vec<BookGroup>,
    books: Vec<Book>,
    metadata: Vec<BookMetadata>,
    tag_defs: Vec<TagDefinition>,
    tag_bindings: Vec<BookTag>,
    bookmarks: Vec<Bookmark>,
    spans: Vec<BookSpan>,
) {
    let mut db = db.clone();
    BookSpanSectionRecord::all().delete().exec(&mut db).await.unwrap();
    BookSpanRecord::all().delete().exec(&mut db).await.unwrap();
    BookBookmarkRecord::all().delete().exec(&mut db).await.unwrap();
    BookTagRecord::all().delete().exec(&mut db).await.unwrap();
    BookMetadataRecord::all().delete().exec(&mut db).await.unwrap();
    BookRecord::all().delete().exec(&mut db).await.unwrap();
    BookGroupRecord::all().delete().exec(&mut db).await.unwrap();
    TagDefinitionRecord::all().delete().exec(&mut db).await.unwrap();

    let mut inserted_groups = HashSet::new();
    let mut remaining_groups = groups;
    while !remaining_groups.is_empty() {
        let before = remaining_groups.len();
        let mut deferred = Vec::new();
        for group in remaining_groups {
            if group
                .parent_id()
                .is_none_or(|pid| inserted_groups.contains(pid))
            {
                inserted_groups.insert(group.id().clone());
                to_book_group_record(&group)
                    .into_create()
                    .exec(&mut db)
                    .await
                    .unwrap();
            } else {
                deferred.push(group);
            }
        }
        if deferred.len() == before {
            for group in deferred {
                to_book_group_record(&group)
                    .into_create()
                    .exec(&mut db)
                    .await
                    .unwrap();
            }
            break;
        }
        remaining_groups = deferred;
    }

    let mut inserted_tags = HashSet::new();
    let mut remaining_tags = tag_defs;
    while !remaining_tags.is_empty() {
        let before = remaining_tags.len();
        let mut deferred = Vec::new();
        for def in remaining_tags {
            if def.parent_id().is_none_or(|pid| inserted_tags.contains(pid)) {
                inserted_tags.insert(def.id().clone());
                to_tag_def_record(&def).into_create().exec(&mut db).await.unwrap();
            } else {
                deferred.push(def);
            }
        }
        if deferred.len() == before {
            for def in deferred {
                to_tag_def_record(&def).into_create().exec(&mut db).await.unwrap();
            }
            break;
        }
        remaining_tags = deferred;
    }

    for book in &books {
        to_book_record(book).into_create().exec(&mut db).await.unwrap();
    }
    for meta in &metadata {
        to_metadata_record(meta).into_create().exec(&mut db).await.unwrap();
    }
    for binding in &tag_bindings {
        to_book_tag_record(binding).into_create().exec(&mut db).await.unwrap();
    }
    for bookmark in &bookmarks {
        to_bookmark_record(bookmark).into_create().exec(&mut db).await.unwrap();
    }
    for span in &spans {
        let (record, sections) = to_span_records(span);
        record.into_create().exec(&mut db).await.unwrap();
        for section in sections {
            section.into_create().exec(&mut db).await.unwrap();
        }
    }
}

#[derive(Clone)]
struct MockBookRepository {
    db: toasty::Db,
    groups: Arc<Mutex<Vec<BookGroup>>>,
    books: Arc<Mutex<Vec<Book>>>,
    metadata: Arc<Mutex<HashMap<BookId, BookMetadata>>>,
    occupied_titles: Arc<Mutex<HashSet<String>>>,
    tag_definitions: Arc<Mutex<Vec<TagDefinition>>>,
    tag_bindings: Arc<Mutex<Vec<BookTag>>>,
    bookmarks: Arc<Mutex<Vec<Bookmark>>>,
    spans: Arc<Mutex<Vec<BookSpan>>>,
}

impl MockBookRepository {
    async fn new_empty() -> Self {
        Self::with_books(Vec::new(), HashSet::new()).await
    }

    async fn with_books(books: Vec<Book>, occupied_titles: HashSet<String>) -> Self {
        let db = new_test_db().await;
        let metadata = books
            .iter()
            .map(|book| {
                let mut meta = BookMetadata::empty(book.id().clone());
                if book.status() != BookStatus::Active {
                    let _ = meta.archive();
                }
                (book.id().clone(), meta)
            })
            .collect();
        let repo = Self {
            db,
            groups: Arc::new(Mutex::new(Vec::new())),
            books: Arc::new(Mutex::new(books)),
            metadata: Arc::new(Mutex::new(metadata)),
            occupied_titles: Arc::new(Mutex::new(occupied_titles)),
            tag_definitions: Arc::new(Mutex::new(Vec::new())),
            tag_bindings: Arc::new(Mutex::new(Vec::new())),
            bookmarks: Arc::new(Mutex::new(Vec::new())),
            spans: Arc::new(Mutex::new(Vec::new())),
        };
        repo.sync_db().await;
        repo
    }

    fn db(&self) -> toasty::Db {
        self.db.clone()
    }

    fn group_repo(&self) -> MockGroupRepository {
        MockGroupRepository {
            db: self.db.clone(),
            groups: Arc::clone(&self.groups),
            books: Arc::clone(&self.books),
            metadata: Arc::clone(&self.metadata),
            tag_definitions: Arc::clone(&self.tag_definitions),
            tag_bindings: Arc::clone(&self.tag_bindings),
            bookmarks: Arc::clone(&self.bookmarks),
            spans: Arc::clone(&self.spans),
        }
    }

    fn tag_repo(&self) -> MockTagRepository {
        MockTagRepository {
            db: Some(self.db.clone()),
            groups: Arc::clone(&self.groups),
            definitions: Arc::clone(&self.tag_definitions),
            books: Arc::clone(&self.books),
            metadata: Arc::clone(&self.metadata),
            tag_bindings: Arc::clone(&self.tag_bindings),
            bookmarks: Arc::clone(&self.bookmarks),
            spans: Arc::clone(&self.spans),
        }
    }

    async fn sync_db(&self) {
        let (groups, books, metadata, tag_defs, tag_bindings, bookmarks, spans) = {
            (
                self.groups.lock().unwrap().clone(),
                self.books.lock().unwrap().clone(),
                self.metadata.lock().unwrap().values().cloned().collect(),
                self.tag_definitions.lock().unwrap().clone(),
                self.tag_bindings.lock().unwrap().clone(),
                self.bookmarks.lock().unwrap().clone(),
                self.spans.lock().unwrap().clone(),
            )
        };
        sync_all_to_db(
            &self.db,
            groups,
            books,
            metadata,
            tag_defs,
            tag_bindings,
            bookmarks,
            spans,
        )
        .await;
    }
}

impl BookRepository for MockBookRepository {
    type Tx<'a> = MockBookTransaction;

    async fn begin_transaction(&mut self) -> Result<Self::Tx<'_>, BookRepositoryError> {
        let staged_tag_bindings = self.tag_bindings.lock().unwrap().clone();
        let staged_bookmarks = self.bookmarks.lock().unwrap().clone();
        let staged_spans = self.spans.lock().unwrap().clone();
        Ok(MockBookTransaction {
            db: self.db.clone(),
            groups: Arc::clone(&self.groups),
            books: Arc::clone(&self.books),
            metadata: Arc::clone(&self.metadata),
            occupied_titles: Arc::clone(&self.occupied_titles),
            tag_definitions: Arc::clone(&self.tag_definitions),
            tag_bindings: Arc::clone(&self.tag_bindings),
            bookmarks: Arc::clone(&self.bookmarks),
            spans: Arc::clone(&self.spans),
            pending_books: Vec::new(),
            updated_books: Vec::new(),
            pending_metadata: Vec::new(),
            updated_metadata: Vec::new(),
            deleted_book_ids: Vec::new(),
            staged_tag_bindings,
            staged_bookmarks,
            staged_spans,
        })
    }
}

struct MockBookTransaction {
    db: toasty::Db,
    groups: Arc<Mutex<Vec<BookGroup>>>,
    books: Arc<Mutex<Vec<Book>>>,
    metadata: Arc<Mutex<HashMap<BookId, BookMetadata>>>,
    occupied_titles: Arc<Mutex<HashSet<String>>>,
    tag_definitions: Arc<Mutex<Vec<TagDefinition>>>,
    tag_bindings: Arc<Mutex<Vec<BookTag>>>,
    bookmarks: Arc<Mutex<Vec<Bookmark>>>,
    spans: Arc<Mutex<Vec<BookSpan>>>,
    pending_books: Vec<Book>,
    updated_books: Vec<Book>,
    pending_metadata: Vec<BookMetadata>,
    updated_metadata: Vec<BookMetadata>,
    deleted_book_ids: Vec<BookId>,
    staged_tag_bindings: Vec<BookTag>,
    staged_bookmarks: Vec<Bookmark>,
    staged_spans: Vec<BookSpan>,
}

impl BookTransaction for MockBookTransaction {
    async fn create_book(&mut self, book: Book) -> Result<(), BookRepositoryError> {
        self.pending_books.push(book);
        Ok(())
    }

    async fn create_metadata(
        &mut self,
        metadata: BookMetadata,
    ) -> Result<(), BookRepositoryError> {
        self.pending_metadata.push(metadata);
        Ok(())
    }

    async fn find_book_write_guard(
        &mut self,
        id: &BookId,
    ) -> Result<BookWriteGuard, BookRepositoryError> {
        let book = self
            .books
            .lock()
            .unwrap()
            .iter()
            .find(|book| book.id() == id)
            .cloned()
            .ok_or(BookRepositoryError::NotFound)?;
        let page_count = self
            .metadata
            .lock()
            .unwrap()
            .get(id)
            .and_then(BookMetadata::page_count);
        Ok(BookWriteGuard {
            file_hash: *book.hash(),
            book_type: book.book_type(),
            page_count,
            is_archived: book.status() != BookStatus::Active,
        })
    }

    async fn find_by_id(&mut self, id: &BookId) -> Result<Book, BookRepositoryError> {
        self.books
            .lock()
            .unwrap()
            .iter()
            .find(|book| book.id() == id)
            .cloned()
            .ok_or(BookRepositoryError::NotFound)
    }

    async fn find_by_ids(&mut self, ids: &[BookId]) -> Result<Vec<Book>, BookRepositoryError> {
        let id_set: HashSet<&BookId> = ids.iter().collect();
        Ok(self
            .books
            .lock()
            .unwrap()
            .iter()
            .filter(|book| id_set.contains(book.id()))
            .cloned()
            .collect())
    }

    async fn find_metadata_by_book_id(
        &mut self,
        book_id: &BookId,
    ) -> Result<BookMetadata, BookRepositoryError> {
        self.metadata
            .lock()
            .unwrap()
            .get(book_id)
            .cloned()
            .ok_or(BookRepositoryError::NotFound)
    }

    async fn find_metadata_by_book_ids(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookMetadata>, BookRepositoryError> {
        let metadata = self.metadata.lock().unwrap();
        Ok(book_ids
            .iter()
            .filter_map(|id| metadata.get(id).cloned())
            .collect())
    }

    async fn list_active_titles_in_group(
        &mut self,
        group_id: Option<&GroupId>,
    ) -> Result<HashSet<String>, BookRepositoryError> {
        let mut titles = if group_id.is_none() {
            self.occupied_titles.lock().unwrap().clone()
        } else {
            HashSet::new()
        };
        for book in self.books.lock().unwrap().iter() {
            if book.status() == BookStatus::Active && book.group_id() == group_id {
                titles.insert(book.title().as_str().to_owned());
            }
        }
        Ok(titles)
    }

    async fn group_status(
        &mut self,
        id: &GroupId,
    ) -> Result<Option<GroupStatus>, BookRepositoryError> {
        Ok(self
            .groups
            .lock()
            .unwrap()
            .iter()
            .find(|g| g.id() == id)
            .map(BookGroup::status))
    }

    async fn apply_book_change(&mut self, change: BookChange<'_>) -> Result<(), BookRepositoryError> {
        if !change.fields().is_empty() {
            self.updated_books.push(change.entity().clone());
        }
        Ok(())
    }

    async fn apply_metadata_change(
        &mut self,
        change: BookMetadataChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        if !change.fields().is_empty() {
            self.updated_metadata.push(change.entity().clone());
        }
        Ok(())
    }

    async fn delete_books(&mut self, books: Vec<Book>) -> Result<(), BookRepositoryError> {
        self.deleted_book_ids
            .extend(books.into_iter().map(|book| book.id().clone()));
        Ok(())
    }

    async fn list_tag_bindings(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookTag>, BookRepositoryError> {
        let id_set: HashSet<&BookId> = book_ids.iter().collect();
        Ok(self
            .staged_tag_bindings
            .iter()
            .filter(|binding| id_set.contains(binding.book_id()))
            .cloned()
            .collect())
    }

    async fn apply_tag_binding_change(
        &mut self,
        change: BookTagChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        let entity = change.entity();
        if let Some(slot) = self.staged_tag_bindings.iter_mut().find(|binding| {
            binding.book_id() == entity.book_id() && binding.tag_id() == entity.tag_id()
        }) {
            *slot = entity.clone();
        }
        Ok(())
    }

    async fn find_bookmark_by_id(
        &mut self,
        id: &BookmarkId,
    ) -> Result<Bookmark, BookRepositoryError> {
        self.staged_bookmarks
            .iter()
            .find(|b| b.id() == id)
            .cloned()
            .ok_or(BookRepositoryError::BookmarkNotFound)
    }

    async fn list_bookmarks_by_book_and_section(
        &mut self,
        book_id: &BookId,
        section: &SectionKey,
    ) -> Result<Vec<Bookmark>, BookRepositoryError> {
        Ok(self
            .staged_bookmarks
            .iter()
            .filter(|b| b.book_id() == book_id && &b.locator().section_key() == section)
            .cloned()
            .collect())
    }

    async fn create_bookmark(
        &mut self,
        bookmark: Bookmark,
    ) -> Result<(), BookRepositoryError> {
        if self
            .staged_bookmarks
            .iter()
            .any(|b| b.book_id() == bookmark.book_id() && b.locator() == bookmark.locator())
        {
            return Err(BookRepositoryError::BookmarkAlreadyExists);
        }
        self.staged_bookmarks.push(bookmark);
        Ok(())
    }

    async fn apply_bookmark_change(
        &mut self,
        change: BookmarkChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        let entity = change.entity();
        let fields = change.fields();
        let slot = self
            .staged_bookmarks
            .iter_mut()
            .find(|b| b.id() == entity.id())
            .ok_or(BookRepositoryError::BookmarkNotFound)?;
        let inner = slot.clone().into_inner();
        let label = if fields.contains(BookmarkFields::LABEL) {
            entity.label().cloned()
        } else {
            inner.label
        };
        let updated_at = if fields.contains(BookmarkFields::UPDATED_AT) {
            entity.updated_at()
        } else {
            inner.updated_at
        };
        *slot = Bookmark::reconstruct(
            inner.id,
            inner.book_id,
            inner.locator,
            inner.progression,
            label,
            inner.created_at,
            updated_at,
        )
        .unwrap();
        Ok(())
    }

    async fn delete_bookmark(&mut self, id: &BookmarkId) -> Result<(), BookRepositoryError> {
        self.staged_bookmarks.retain(|b| b.id() != id);
        Ok(())
    }

    async fn find_span_by_id(
        &mut self,
        id: &BookSpanId,
    ) -> Result<BookSpan, BookRepositoryError> {
        self.staged_spans
            .iter()
            .find(|s| s.id() == id)
            .cloned()
            .ok_or(BookRepositoryError::SpanNotFound)
    }

    async fn list_spans_by_book_and_section(
        &mut self,
        book_id: &BookId,
        section: &SectionKey,
    ) -> Result<Vec<BookSpan>, BookRepositoryError> {
        Ok(self
            .staged_spans
            .iter()
            .filter(|s| {
                s.book_id() == book_id && s.locator().covered_section_keys().contains(section)
            })
            .cloned()
            .collect())
    }

    async fn create_span(&mut self, span: BookSpan) -> Result<(), BookRepositoryError> {
        self.staged_spans.push(span);
        Ok(())
    }

    async fn apply_span_change(
        &mut self,
        change: BookSpanChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        let entity = change.entity();
        let fields = change.fields();
        let slot = self
            .staged_spans
            .iter_mut()
            .find(|s| s.id() == entity.id())
            .ok_or(BookRepositoryError::SpanNotFound)?;
        let inner = slot.clone().into_inner();
        let appearance = if fields.contains(BookSpanFields::APPEARANCE) {
            entity.appearance().cloned()
        } else {
            inner.appearance
        };
        let updated_at = if fields.contains(BookSpanFields::UPDATED_AT) {
            entity.updated_at()
        } else {
            inner.updated_at
        };
        *slot = BookSpan::reconstruct(
            inner.id,
            inner.book_id,
            inner.locator,
            inner.progression,
            inner.quote,
            appearance,
            inner.created_at,
            updated_at,
        )
        .unwrap();
        Ok(())
    }

    async fn delete_span(&mut self, id: &BookSpanId) -> Result<(), BookRepositoryError> {
        self.staged_spans.retain(|s| s.id() != id);
        Ok(())
    }

    async fn commit(mut self) -> Result<(), BookRepositoryError> {
        let (groups_snapshot, books_snapshot, metadata_snapshot, tag_defs_snapshot, bindings_snapshot, bookmarks_snapshot, spans_snapshot) = {
            let mut books = self.books.lock().unwrap();
            books.extend(self.pending_books);
            for updated in self.updated_books {
                if let Some(existing) = books.iter_mut().find(|book| book.id() == updated.id()) {
                    *existing = updated;
                }
            }
            if !self.deleted_book_ids.is_empty() {
                books.retain(|b| !self.deleted_book_ids.contains(b.id()));
                self.staged_tag_bindings
                    .retain(|t| !self.deleted_book_ids.contains(t.book_id()));
                self.staged_bookmarks
                    .retain(|b| !self.deleted_book_ids.contains(b.book_id()));
                self.staged_spans
                    .retain(|s| !self.deleted_book_ids.contains(s.book_id()));
            }
            let mut metadata = self.metadata.lock().unwrap();
            for item in self.pending_metadata {
                metadata.insert(item.book_id().clone(), item);
            }
            for item in self.updated_metadata {
                metadata.insert(item.book_id().clone(), item);
            }
            for id in self.deleted_book_ids {
                metadata.remove(&id);
            }
            *self.tag_bindings.lock().unwrap() = self.staged_tag_bindings.clone();
            *self.bookmarks.lock().unwrap() = self.staged_bookmarks.clone();
            *self.spans.lock().unwrap() = self.staged_spans.clone();

            (
                self.groups.lock().unwrap().clone(),
                books.clone(),
                metadata.values().cloned().collect::<Vec<_>>(),
                self.tag_definitions.lock().unwrap().clone(),
                self.staged_tag_bindings,
                self.staged_bookmarks,
                self.staged_spans,
            )
        };
        sync_all_to_db(
            &self.db,
            groups_snapshot,
            books_snapshot,
            metadata_snapshot,
            tag_defs_snapshot,
            bindings_snapshot,
            bookmarks_snapshot,
            spans_snapshot,
        )
        .await;
        Ok(())
    }
}

#[derive(Clone)]
struct MockGroupRepository {
    db: toasty::Db,
    groups: Arc<Mutex<Vec<BookGroup>>>,
    books: Arc<Mutex<Vec<Book>>>,
    metadata: Arc<Mutex<HashMap<BookId, BookMetadata>>>,
    tag_definitions: Arc<Mutex<Vec<TagDefinition>>>,
    tag_bindings: Arc<Mutex<Vec<BookTag>>>,
    bookmarks: Arc<Mutex<Vec<Bookmark>>>,
    spans: Arc<Mutex<Vec<BookSpan>>>,
}

impl GroupRepository for MockGroupRepository {
    type Tx<'a> = MockGroupTransaction;

    async fn begin_transaction(&mut self) -> Result<Self::Tx<'_>, GroupRepositoryError> {
        Ok(MockGroupTransaction {
            db: self.db.clone(),
            groups: Arc::clone(&self.groups),
            books: Arc::clone(&self.books),
            metadata: Arc::clone(&self.metadata),
            tag_definitions: Arc::clone(&self.tag_definitions),
            tag_bindings: Arc::clone(&self.tag_bindings),
            bookmarks: Arc::clone(&self.bookmarks),
            spans: Arc::clone(&self.spans),
            staged_groups: self.groups.lock().unwrap().clone(),
            staged_books: self.books.lock().unwrap().clone(),
            staged_metadata: self.metadata.lock().unwrap().clone(),
            staged_tag_bindings: self.tag_bindings.lock().unwrap().clone(),
            staged_bookmarks: self.bookmarks.lock().unwrap().clone(),
            staged_spans: self.spans.lock().unwrap().clone(),
        })
    }
}

struct MockGroupTransaction {
    db: toasty::Db,
    groups: Arc<Mutex<Vec<BookGroup>>>,
    books: Arc<Mutex<Vec<Book>>>,
    metadata: Arc<Mutex<HashMap<BookId, BookMetadata>>>,
    tag_definitions: Arc<Mutex<Vec<TagDefinition>>>,
    tag_bindings: Arc<Mutex<Vec<BookTag>>>,
    bookmarks: Arc<Mutex<Vec<Bookmark>>>,
    spans: Arc<Mutex<Vec<BookSpan>>>,
    staged_groups: Vec<BookGroup>,
    staged_books: Vec<Book>,
    staged_metadata: HashMap<BookId, BookMetadata>,
    staged_tag_bindings: Vec<BookTag>,
    staged_bookmarks: Vec<Bookmark>,
    staged_spans: Vec<BookSpan>,
}

impl GroupTransaction for MockGroupTransaction {
    async fn create_group(&mut self, group: BookGroup) -> Result<(), GroupRepositoryError> {
        if let Some(pid) = group.parent_id()
            && !self.staged_groups.iter().any(|g| g.id() == pid && g.status().is_active())
        {
            return Err(GroupRepositoryError::ParentNotFound);
        }
        if self.staged_groups.iter().any(|g| {
            g.status().is_active() && g.parent_id() == group.parent_id() && g.name() == group.name()
        }) {
            return Err(GroupRepositoryError::SiblingNameConflict);
        }
        self.staged_groups.push(group);
        Ok(())
    }

    async fn find_group_by_id(&mut self, id: &GroupId) -> Result<BookGroup, GroupRepositoryError> {
        self.staged_groups
            .iter()
            .find(|g| g.id() == id)
            .cloned()
            .ok_or(GroupRepositoryError::NotFound)
    }

    async fn find_groups_by_ids(
        &mut self,
        ids: &[GroupId],
    ) -> Result<Vec<BookGroup>, GroupRepositoryError> {
        let id_set: HashSet<&GroupId> = ids.iter().collect();
        Ok(self
            .staged_groups
            .iter()
            .filter(|g| id_set.contains(g.id()))
            .cloned()
            .collect())
    }

    async fn group_status(
        &mut self,
        id: &GroupId,
    ) -> Result<Option<GroupStatus>, GroupRepositoryError> {
        Ok(self
            .staged_groups
            .iter()
            .find(|g| g.id() == id)
            .map(BookGroup::status))
    }

    async fn list_active_groups(&mut self) -> Result<Vec<BookGroup>, GroupRepositoryError> {
        Ok(self
            .staged_groups
            .iter()
            .filter(|g| g.status().is_active())
            .cloned()
            .collect())
    }

    async fn list_active_group_names_under(
        &mut self,
        parent_id: Option<&GroupId>,
    ) -> Result<HashSet<String>, GroupRepositoryError> {
        Ok(self
            .staged_groups
            .iter()
            .filter(|g| g.status().is_active() && g.parent_id() == parent_id)
            .map(|g| g.name().as_str().to_owned())
            .collect())
    }

    async fn list_independent_archived_child_groups(
        &mut self,
        parent_ids: &[GroupId],
    ) -> Result<Vec<BookGroup>, GroupRepositoryError> {
        let set: HashSet<&GroupId> = parent_ids.iter().collect();
        Ok(self
            .staged_groups
            .iter()
            .filter(|g| {
                !g.status().is_active()
                    && g.archived_root_group_id().is_none()
                    && g.parent_id().is_some_and(|pid| set.contains(pid))
            })
            .cloned()
            .collect())
    }

    async fn list_groups_archived_under_roots(
        &mut self,
        root_ids: &[GroupId],
    ) -> Result<Vec<BookGroup>, GroupRepositoryError> {
        let set: HashSet<&GroupId> = root_ids.iter().collect();
        Ok(self
            .staged_groups
            .iter()
            .filter(|g| g.archived_root_group_id().is_some_and(|rid| set.contains(rid)))
            .cloned()
            .collect())
    }

    async fn apply_group_change(
        &mut self,
        change: BookGroupChange<'_>,
    ) -> Result<(), GroupRepositoryError> {
        let entity = change.entity();
        let slot = self
            .staged_groups
            .iter_mut()
            .find(|g| g.id() == entity.id())
            .ok_or(GroupRepositoryError::NotFound)?;
        *slot = entity.clone();
        Ok(())
    }

    async fn delete_groups(&mut self, groups: Vec<BookGroup>) -> Result<(), GroupRepositoryError> {
        let set: HashSet<GroupId> = groups.into_iter().map(|g| g.id().clone()).collect();
        self.staged_groups.retain(|g| !set.contains(g.id()));
        Ok(())
    }

    async fn list_active_books_in_groups(
        &mut self,
        group_ids: &[GroupId],
    ) -> Result<Vec<Book>, GroupRepositoryError> {
        let set: HashSet<&GroupId> = group_ids.iter().collect();
        Ok(self
            .staged_books
            .iter()
            .filter(|b| b.status() == BookStatus::Active && b.group_id().is_some_and(|gid| set.contains(gid)))
            .cloned()
            .collect())
    }

    async fn list_independent_archived_books_in_groups(
        &mut self,
        group_ids: &[GroupId],
    ) -> Result<Vec<Book>, GroupRepositoryError> {
        let set: HashSet<&GroupId> = group_ids.iter().collect();
        Ok(self
            .staged_books
            .iter()
            .filter(|b| {
                b.status() != BookStatus::Active
                    && b.archived_root_group_id().is_none()
                    && b.group_id().is_some_and(|gid| set.contains(gid))
            })
            .cloned()
            .collect())
    }

    async fn list_books_archived_under_roots(
        &mut self,
        root_ids: &[GroupId],
    ) -> Result<Vec<Book>, GroupRepositoryError> {
        let set: HashSet<&GroupId> = root_ids.iter().collect();
        Ok(self
            .staged_books
            .iter()
            .filter(|b| b.archived_root_group_id().is_some_and(|rid| set.contains(rid)))
            .cloned()
            .collect())
    }

    async fn list_active_titles_in_group(
        &mut self,
        group_id: Option<&GroupId>,
    ) -> Result<HashSet<String>, GroupRepositoryError> {
        Ok(self
            .staged_books
            .iter()
            .filter(|b| b.status() == BookStatus::Active && b.group_id() == group_id)
            .map(|b| b.title().as_str().to_owned())
            .collect())
    }

    async fn apply_book_change(
        &mut self,
        change: BookChange<'_>,
    ) -> Result<(), GroupRepositoryError> {
        let entity = change.entity();
        let slot = self
            .staged_books
            .iter_mut()
            .find(|b| b.id() == entity.id())
            .ok_or(GroupRepositoryError::Storage(anyhow::anyhow!("book not found")))?;
        *slot = entity.clone();
        Ok(())
    }

    async fn delete_books(&mut self, books: Vec<Book>) -> Result<(), GroupRepositoryError> {
        let set: HashSet<BookId> = books.into_iter().map(|b| b.id().clone()).collect();
        self.staged_books.retain(|b| !set.contains(b.id()));
        for id in &set {
            self.staged_metadata.remove(id);
        }
        self.staged_tag_bindings.retain(|t| !set.contains(t.book_id()));
        self.staged_bookmarks.retain(|b| !set.contains(b.book_id()));
        self.staged_spans.retain(|s| !set.contains(s.book_id()));
        Ok(())
    }

    async fn find_metadata_by_book_ids(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookMetadata>, GroupRepositoryError> {
        Ok(book_ids
            .iter()
            .filter_map(|id| self.staged_metadata.get(id).cloned())
            .collect())
    }

    async fn apply_metadata_change(
        &mut self,
        change: BookMetadataChange<'_>,
    ) -> Result<(), GroupRepositoryError> {
        let entity = change.entity();
        self.staged_metadata
            .insert(entity.book_id().clone(), entity.clone());
        Ok(())
    }

    async fn list_tag_bindings(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookTag>, GroupRepositoryError> {
        let set: HashSet<&BookId> = book_ids.iter().collect();
        Ok(self
            .staged_tag_bindings
            .iter()
            .filter(|t| set.contains(t.book_id()))
            .cloned()
            .collect())
    }

    async fn apply_tag_binding_change(
        &mut self,
        change: BookTagChange<'_>,
    ) -> Result<(), GroupRepositoryError> {
        let entity = change.entity();
        if let Some(slot) = self.staged_tag_bindings.iter_mut().find(|t| {
            t.book_id() == entity.book_id() && t.tag_id() == entity.tag_id()
        }) {
            *slot = entity.clone();
        }
        Ok(())
    }

    async fn commit(self) -> Result<(), GroupRepositoryError> {
        let tag_defs = {
            *self.groups.lock().unwrap() = self.staged_groups.clone();
            *self.books.lock().unwrap() = self.staged_books.clone();
            *self.metadata.lock().unwrap() = self.staged_metadata.clone();
            *self.tag_bindings.lock().unwrap() = self.staged_tag_bindings.clone();
            *self.bookmarks.lock().unwrap() = self.staged_bookmarks.clone();
            *self.spans.lock().unwrap() = self.staged_spans.clone();
            self.tag_definitions.lock().unwrap().clone()
        };
        sync_all_to_db(
            &self.db,
            self.staged_groups,
            self.staged_books,
            self.staged_metadata.into_values().collect(),
            tag_defs,
            self.staged_tag_bindings,
            self.staged_bookmarks,
            self.staged_spans,
        )
        .await;
        Ok(())
    }
}

#[derive(Clone, Default)]
struct MockTagRepository {
    db: Option<toasty::Db>,
    groups: Arc<Mutex<Vec<BookGroup>>>,
    definitions: Arc<Mutex<Vec<TagDefinition>>>,
    books: Arc<Mutex<Vec<Book>>>,
    metadata: Arc<Mutex<HashMap<BookId, BookMetadata>>>,
    tag_bindings: Arc<Mutex<Vec<BookTag>>>,
    bookmarks: Arc<Mutex<Vec<Bookmark>>>,
    spans: Arc<Mutex<Vec<BookSpan>>>,
}

impl TagRepository for MockTagRepository {
    type Tx<'a> = MockTagTransaction;

    async fn create(&self, definition: TagDefinition) -> Result<(), TagRepositoryError> {
        {
            let defs = self.definitions.lock().unwrap();
            if let Some(parent_id) = definition.parent_id()
                && !defs.iter().any(|d| d.id() == parent_id)
            {
                return Err(TagRepositoryError::ParentNotFound);
            }
            if defs
                .iter()
                .any(|d| d.parent_id() == definition.parent_id() && d.name() == definition.name())
            {
                return Err(TagRepositoryError::SiblingNameConflict);
            }
        }
        if let Some(db) = &self.db {
            let mut db = db.clone();
            to_tag_def_record(&definition)
                .into_create()
                .exec(&mut db)
                .await
                .unwrap();
        }
        self.definitions.lock().unwrap().push(definition);
        Ok(())
    }

    async fn begin_transaction(&mut self) -> Result<Self::Tx<'_>, TagRepositoryError> {
        let staged_definitions = self.definitions.lock().unwrap().clone();
        let staged_bindings = self.tag_bindings.lock().unwrap().clone();
        Ok(MockTagTransaction {
            db: self.db.clone(),
            groups: Arc::clone(&self.groups),
            definitions: Arc::clone(&self.definitions),
            books: Arc::clone(&self.books),
            metadata: Arc::clone(&self.metadata),
            tag_bindings: Arc::clone(&self.tag_bindings),
            bookmarks: Arc::clone(&self.bookmarks),
            spans: Arc::clone(&self.spans),
            staged_definitions,
            staged_bindings,
        })
    }
}

struct MockTagTransaction {
    db: Option<toasty::Db>,
    groups: Arc<Mutex<Vec<BookGroup>>>,
    definitions: Arc<Mutex<Vec<TagDefinition>>>,
    books: Arc<Mutex<Vec<Book>>>,
    metadata: Arc<Mutex<HashMap<BookId, BookMetadata>>>,
    tag_bindings: Arc<Mutex<Vec<BookTag>>>,
    bookmarks: Arc<Mutex<Vec<Bookmark>>>,
    spans: Arc<Mutex<Vec<BookSpan>>>,
    staged_definitions: Vec<TagDefinition>,
    staged_bindings: Vec<BookTag>,
}

impl TagTransaction for MockTagTransaction {
    async fn find_definition_by_id(
        &mut self,
        id: &TagId,
    ) -> Result<TagDefinition, TagRepositoryError> {
        self.staged_definitions
            .iter()
            .find(|d| d.id() == id)
            .cloned()
            .ok_or(TagRepositoryError::NotFound)
    }

    async fn definition_exists(&mut self, id: &TagId) -> Result<bool, TagRepositoryError> {
        Ok(self.staged_definitions.iter().any(|d| d.id() == id))
    }

    async fn list_definitions(&mut self) -> Result<Vec<TagDefinition>, TagRepositoryError> {
        Ok(self.staged_definitions.clone())
    }

    async fn apply_definition_change(
        &mut self,
        change: TagDefinitionChange<'_>,
    ) -> Result<(), TagRepositoryError> {
        let entity = change.entity();
        let slot = self
            .staged_definitions
            .iter_mut()
            .find(|d| d.id() == entity.id())
            .ok_or(TagRepositoryError::NotFound)?;
        *slot = entity.clone();
        Ok(())
    }

    async fn delete_definitions(
        &mut self,
        definitions: Vec<TagDefinition>,
    ) -> Result<(), TagRepositoryError> {
        let deleted_ids: HashSet<TagId> = definitions.into_iter().map(|d| d.id().clone()).collect();
        self.staged_definitions
            .retain(|d| !deleted_ids.contains(d.id()));
        self.staged_bindings
            .retain(|b| !deleted_ids.contains(b.tag_id()));
        Ok(())
    }

    async fn active_book_exists(&mut self, book_id: &BookId) -> Result<bool, TagRepositoryError> {
        Ok(self
            .books
            .lock()
            .unwrap()
            .iter()
            .any(|b| b.id() == book_id && b.status() == BookStatus::Active))
    }

    async fn find_binding(
        &mut self,
        book_id: &BookId,
        tag_id: &TagId,
    ) -> Result<Option<BookTag>, TagRepositoryError> {
        Ok(self
            .staged_bindings
            .iter()
            .find(|b| b.book_id() == book_id && b.tag_id() == tag_id)
            .cloned())
    }

    async fn create_binding(&mut self, binding: BookTag) -> Result<(), TagRepositoryError> {
        self.staged_bindings.push(binding);
        Ok(())
    }

    async fn apply_binding_change(
        &mut self,
        change: BookTagChange<'_>,
    ) -> Result<(), TagRepositoryError> {
        let entity = change.entity();
        if let Some(slot) = self
            .staged_bindings
            .iter_mut()
            .find(|b| b.book_id() == entity.book_id() && b.tag_id() == entity.tag_id())
        {
            *slot = entity.clone();
        }
        Ok(())
    }

    async fn delete_binding(&mut self, binding: BookTag) -> Result<(), TagRepositoryError> {
        self.staged_bindings.retain(|b| {
            !(b.book_id() == binding.book_id() && b.tag_id() == binding.tag_id())
        });
        Ok(())
    }

    async fn commit(self) -> Result<(), TagRepositoryError> {
        let snapshot = {
            *self.definitions.lock().unwrap() = self.staged_definitions.clone();
            *self.tag_bindings.lock().unwrap() = self.staged_bindings.clone();
            self.db.map(|db| {
                (
                    db,
                    self.groups.lock().unwrap().clone(),
                    self.books.lock().unwrap().clone(),
                    self.metadata.lock().unwrap().values().cloned().collect::<Vec<_>>(),
                    self.staged_definitions,
                    self.staged_bindings,
                    self.bookmarks.lock().unwrap().clone(),
                    self.spans.lock().unwrap().clone(),
                )
            })
        };
        if let Some((db, groups, books, metadata, defs, bindings, bookmarks, spans)) = snapshot {
            sync_all_to_db(&db, groups, books, metadata, defs, bindings, bookmarks, spans).await;
        }
        Ok(())
    }
}

#[tokio::test]
async fn book_file_service_upload_guard_blocks_concurrent_upload_until_release() {
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let gate = Arc::new(SaveGate {
        entered: Mutex::new(Some(entered_tx)),
        release: tokio::sync::Mutex::new(Some(release_rx)),
    });

    let store = MockBookFileStore::default();
    store.set_gate(gate);
    let service = Arc::new(BookFileService::new(store));

    let payload = b"sample-content".to_vec();
    let hash = blake3::hash(&payload).to_hex().to_string();

    let svc = Arc::clone(&service);
    let upload_hash = hash.clone();
    let upload_data = payload.clone();
    let task = tokio::spawn(async move {
        let len = upload_data.len() as u64;
        svc.upload_book_file(upload_hash, len, Cursor::new(upload_data))
            .await
    });

    entered_rx.await.unwrap();

    // Probe also returns UploadConflict while an upload is in progress.
    assert!(matches!(
        service.probe_book_file(&hash),
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadConflict
        ))
    ));

    let dup = service
        .upload_book_file(hash.clone(), payload.len() as u64, Cursor::new(payload.clone()))
        .await;
    assert!(matches!(
        dup,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadConflict
        ))
    ));

    release_tx.send(()).unwrap();
    task.await.unwrap().expect("first upload completes");

    // Once stored, probe returns Ok and subsequent uploads see AlreadyExists.
    assert!(service.probe_book_file(&hash).is_ok());
    let after = service
        .upload_book_file(hash, payload.len() as u64, Cursor::new(payload))
        .await;
    assert!(matches!(
        after,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::AlreadyExists
        ))
    ));
}

#[tokio::test]
async fn book_file_service_maps_storage_errors_to_application_errors() {
    let store = MockBookFileStore::default();
    let service = BookFileService::new(store);
    let hash_obj = blake3::hash(b"x");
    let hash = hash_obj.to_hex().to_string();

    let empty = MockBookFileStore::default();
    empty.set_save_error(BookFileStorageError::AlreadyExists);
    assert!(matches!(
        BookFileService::new(empty)
            .upload_book_file(hash.clone(), 1, Cursor::new(b"x"))
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::AlreadyExists
        ))
    ));

    let mismatch = MockBookFileStore::default();
    mismatch.set_save_error(BookFileStorageError::HashMismatch);
    assert!(matches!(
        BookFileService::new(mismatch)
            .upload_book_file(hash.clone(), 1, Cursor::new(b"x"))
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::HashMismatch
        ))
    ));

    let unsupported = MockBookFileStore::default();
    unsupported.set_save_error(BookFileStorageError::Unsupported);
    assert!(matches!(
        BookFileService::new(unsupported)
            .upload_book_file(hash.clone(), 1, Cursor::new(b"x"))
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::Unsupported
        ))
    ));

    let io_err = MockBookFileStore::default();
    io_err.set_save_error(BookFileStorageError::Io(io::Error::other("disk")));
    assert!(matches!(
        BookFileService::new(io_err)
            .upload_book_file(hash.clone(), 1, Cursor::new(b"x"))
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::Storage(_)
        ))
    ));

    // open_book_file_range and read_book_file_exact_at map NotFound, RangeOutOfBounds, and Io.
    assert!(matches!(
        service.open_book_file_range(&hash_obj, 0, None).await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotFound
        ))
    ));
    assert!(matches!(
        service.read_book_file_exact_at(&hash_obj, 0, 1).await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotFound
        ))
    ));
    let missing_on_disk = MockBookFileStore::default();
    missing_on_disk.insert_book_file(hash_obj, BookType::EPUB, Bytes::from_static(b"x"));
    missing_on_disk.set_open_error(BookFileStorageError::NotFound);
    assert!(matches!(
        BookFileService::new(missing_on_disk)
            .open_book_file_range(&hash_obj, 0, None)
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotFound
        ))
    ));

    let range_oob = MockBookFileStore::default();
    range_oob.insert_book_file(hash_obj, BookType::EPUB, Bytes::from_static(b"x"));
    assert!(matches!(
        BookFileService::new(range_oob)
            .open_book_file_range(&hash_obj, 1, Some(1))
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::RangeNotSatisfiable { file_size: 1 }
        ))
    ));

    let open_io_err = MockBookFileStore::default();
    open_io_err.insert_book_file(hash_obj, BookType::EPUB, Bytes::from_static(b"x"));
    open_io_err.set_open_error(BookFileStorageError::Io(io::Error::from(
        ErrorKind::PermissionDenied,
    )));
    let err = BookFileService::new(open_io_err)
        .open_book_file_range(&hash_obj, 0, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        LibraryApplicationError::BookFile(BookFileApplicationError::Storage(_))
    ));
}

#[tokio::test]
async fn book_service_cover_file_descriptor_and_open_range_serve_archived_books_until_purged() {
    let payload = Bytes::from_static(b"0123456789abcdef");
    let cover_bytes = Bytes::from_static(b"cover-png-bytes");
    let hash = blake3::hash(&payload);

    let active = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Active Book").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        payload.len() as u64,
    );
    let active_id = active.id().to_string();

    let mut archived = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Archived Book").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        payload.len() as u64,
    );
    let archived_id = archived.id().to_string();
    let _ = archived.archive().unwrap();

    let missing_file_hash = blake3::hash(b"missing-from-store");
    let orphan_book = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Missing File Book").unwrap(),
        BookHash::new(missing_file_hash),
        BookType::EPUB,
        64,
    );
    let orphan_id = orphan_book.id().to_string();

    let cloud_undownloaded = Book::new_cloud_synced(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Undownloaded Cloud Book").unwrap(),
        BookHash::new(missing_file_hash),
        BookType::PDF,
        128,
    );
    let cloud_id = cloud_undownloaded.id().to_string();

    let repo = MockBookRepository::with_books(
        vec![active, archived, orphan_book, cloud_undownloaded],
        HashSet::new(),
    )
    .await;
    let store = MockBookFileStore::default();
    store.insert_book_file(hash, BookType::EPUB, payload.clone());
    store.set_cover(hash, cover_bytes.clone(), "image/png");

    let bookfile = Arc::new(BookFileService::new(store));
    let cmd_service = BookCommandService::new(&repo, &bookfile);
    let query_service = BookQueryService::new(repo.db(), Arc::clone(&bookfile));

    for (id, expected_title, expected_archived) in [
        (&active_id, "Active Book", false),
        (&archived_id, "Archived Book", true),
    ] {
        let (mut cover_stream, mime) = query_service
            .get_cover(GetBookCoverQuery { id: id.clone() })
            .await
            .expect("cover read succeeds for active and archived books");
        assert_eq!(mime, "image/png");
        let mut collected_cover = Vec::new();
        while let Some(chunk) = cover_stream.next().await {
            collected_cover.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(collected_cover.as_slice(), cover_bytes.as_ref());

        let descriptor = query_service
            .get_book_file_descriptor(GetBookFileDescriptorQuery { id: id.clone() })
            .await
            .expect("book file descriptor succeeds for active and archived books");
        assert_eq!(
            descriptor,
            BookFileDescriptor {
                title: expected_title.to_owned(),
                file_hash: hash,
                book_type: BookType::EPUB,
                file_size: payload.len() as u64,
                sync_state: BookSyncState::LocalOnly,
                is_archived: expected_archived,
                has_local_file: true,
            }
        );

        let (opened_desc, mut opened) = query_service
            .open_book_file_range(OpenBookFileRangeQuery {
                id: id.clone(),
                offset: 4,
                length: Some(6),
            })
            .await
            .expect("open book range succeeds for active and archived books");
        assert_eq!(opened_desc, descriptor);
        assert_eq!(opened.total_size, payload.len() as u64);
        assert_eq!(opened.offset, 4);
        assert_eq!(opened.length, 6);
        let mut slice = Vec::new();
        opened.reader.read_to_end(&mut slice).await.unwrap();
        assert_eq!(slice.as_slice(), b"456789");
    }

    // Purging causes all file-backed reads to return NotFound.
    cmd_service
        .execute(BookCommand::PurgeArchived {
            ids: vec![archived_id.clone()],
        })
        .await
        .unwrap();
    for purged_res in [
        query_service
            .get_cover(GetBookCoverQuery {
                id: archived_id.clone(),
            })
            .await
            .map(|_| ()),
        query_service
            .get_book_file_descriptor(GetBookFileDescriptorQuery {
                id: archived_id.clone(),
            })
            .await
            .map(|_| ()),
        query_service
            .open_book_file_range(OpenBookFileRangeQuery {
                id: archived_id,
                offset: 0,
                length: None,
            })
            .await
            .map(|_| ()),
    ] {
        assert!(matches!(
            purged_res,
            Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
        ));
    }

    let missing_book_err = query_service
        .get_book_file_descriptor(GetBookFileDescriptorQuery {
            id: BookId::from_uuid(Uuid::now_v7()).to_string(),
        })
        .await
        .unwrap_err();
    assert!(matches!(
        missing_book_err,
        LibraryApplicationError::Book(BookApplicationError::NotFound)
    ));

    // O(1) get_book_file_descriptor succeeds with has_local_file == false even when physical files are absent,
    // while open_book_file_range distinguishes LocalOnly -> NotFound (2105) vs CloudSynced -> NotDownloaded (2109).
    let orphan_desc = query_service
        .get_book_file_descriptor(GetBookFileDescriptorQuery {
            id: orphan_id.clone(),
        })
        .await
        .unwrap();
    assert!(!orphan_desc.has_local_file);
    assert_eq!(orphan_desc.sync_state, BookSyncState::LocalOnly);

    let cloud_desc = query_service
        .get_book_file_descriptor(GetBookFileDescriptorQuery {
            id: cloud_id.clone(),
        })
        .await
        .unwrap();
    assert!(!cloud_desc.has_local_file);
    assert_eq!(cloud_desc.sync_state, BookSyncState::CloudSynced);

    let missing_file_err = query_service
        .open_book_file_range(OpenBookFileRangeQuery {
            id: orphan_id,
            offset: 0,
            length: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        missing_file_err,
        LibraryApplicationError::BookFile(BookFileApplicationError::NotFound)
    ));

    let not_downloaded_err = query_service
        .open_book_file_range(OpenBookFileRangeQuery {
            id: cloud_id,
            offset: 0,
            length: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        not_downloaded_err,
        LibraryApplicationError::BookFile(BookFileApplicationError::NotDownloaded)
    ));
}

#[tokio::test]
async fn book_service_restore_exhausted_suffixes_and_missing_file_projection_succeeds() {
    let hash = blake3::hash(b"book-bytes");
    let mut archived = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Title").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        9,
    );
    let archived_id = archived.id().to_string();
    let _ = archived.archive().unwrap();

    let mut occupied = HashSet::new();
    occupied.insert("Title".to_owned());
    for suffix in 1..=1024 {
        occupied.insert(format!("Title ({suffix})"));
    }

    let repo = MockBookRepository::with_books(vec![archived], occupied).await;
    let store = MockBookFileStore::default();
    let bookfile = Arc::new(BookFileService::new(store));
    let cmd_service = BookCommandService::new(&repo, &bookfile);
    let query_service = BookQueryService::new(repo.db(), Arc::clone(&bookfile));

    let restore_err = cmd_service
        .execute(BookCommand::Restore { id: archived_id })
        .await
        .unwrap_err();
    assert!(matches!(
        restore_err,
        LibraryApplicationError::Book(BookApplicationError::TitleConflict)
    ));

    let archived_items = query_service.project_archived_items().await.unwrap();
    assert_eq!(archived_items.len(), 1);
    let ArchivedItemDto::Book(ref archived_book) = archived_items[0] else {
        panic!("expected archived book item");
    };
    assert!(!archived_book.book.has_local_file);
    assert_eq!(archived_book.book.book_type, "EPUB");

    let active = Book::new_cloud_synced(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("ActiveUndownloaded").unwrap(),
        BookHash::new(hash),
        BookType::PDF,
        512,
    );
    let active_repo = MockBookRepository::with_books(vec![active], HashSet::new()).await;
    let active_query_service = BookQueryService::new(
        active_repo.db(),
        Arc::new(BookFileService::new(MockBookFileStore::default())),
    );
    let shelf = active_query_service.project_bookshelf().await.unwrap();
    assert_eq!(shelf.len(), 1);
    assert_eq!(shelf[0].book_type, "PDF");
    assert_eq!(shelf[0].sync_state, BookSyncState::CloudSynced);
    assert!(!shelf[0].has_local_file);
}

#[tokio::test]
async fn tag_service_reflects_corrupted_tag_tree_from_repository_as_application_error() {
    let orphan = TagDefinition::new(
        TagId::from_uuid(Uuid::now_v7()),
        TagName::parse("Orphan").unwrap(),
        Some(TagId::from_uuid(Uuid::now_v7())),
        TagColor::parse("#112233").unwrap(),
        TagValueRule::new(false, None).unwrap(),
    )
    .unwrap();
    let orphan_id = orphan.id().to_string();
    let repo = MockTagRepository {
        definitions: Arc::new(Mutex::new(vec![orphan])),
        ..MockTagRepository::default()
    };
    let cmd_service = TagCommandService::new(&repo);
    let err = cmd_service
        .execute(TagCommand::Undefine {
            id: orphan_id,
            strategy: TagUndefineStrategy::Promote,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        LibraryApplicationError::Tag(TagApplicationError::Domain(TagDomainError::InvalidTree))
    ));

    // On the CQRS read path, TagQueryService builds hierarchical sorted trees directly from
    // persisted rows without hydrating TagTree or running domain validation.
    let book_repo = MockBookRepository::new_empty().await;
    let tag_repo = book_repo.tag_repo();
    let tag_cmd = TagCommandService::new(&tag_repo);
    let tag_query = TagQueryService::new(book_repo.db());
    let root_b_id = Uuid::now_v7().to_string();
    tag_cmd
        .execute(TagCommand::Define {
            id: root_b_id.clone(),
            name: "Beta".into(),
            parent_id: None,
            color: "#112233".into(),
            allows_value: false,
            value_regex: None,
        })
        .await
        .unwrap();

    let root_a_id = Uuid::now_v7().to_string();
    tag_cmd
        .execute(TagCommand::Define {
            id: root_a_id.clone(),
            name: "Alpha".into(),
            parent_id: None,
            color: "#445566".into(),
            allows_value: true,
            value_regex: Some("^[0-9]+$".into()),
        })
        .await
        .unwrap();

    let child_a1_id = Uuid::now_v7().to_string();
    tag_cmd
        .execute(TagCommand::Define {
            id: child_a1_id.clone(),
            name: "SubAlpha".into(),
            parent_id: Some(root_a_id.clone()),
            color: "#778899".into(),
            allows_value: false,
            value_regex: None,
        })
        .await
        .unwrap();

    let tree = tag_query.project_tag_tree().await.unwrap();
    assert_eq!(tree.len(), 2);
    assert_eq!(tree[0].tag.id, root_a_id);
    assert_eq!(tree[0].children.len(), 1);
    assert_eq!(tree[0].children[0].tag.id, child_a1_id);
    assert_eq!(tree[1].tag.id, root_b_id);
    assert!(tree[1].children.is_empty());
}

struct PendingReader;

impl AsyncRead for PendingReader {
    fn poll_read(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        _buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Pending
    }
}

#[test]
fn upload_timeout_policy_scales_safely_without_overflow() {
    let policy = UploadTimeoutPolicy::default();
    assert_eq!(policy.timeout_for_size(0), Duration::from_secs(30));
    assert_eq!(
        policy.timeout_for_size(1024 * 1024),
        Duration::from_secs(46)
    );
    assert_eq!(
        policy.timeout_for_size(64 * 1024 * 1024),
        Duration::from_secs(30 + 1024)
    );
    assert_eq!(
        policy.timeout_for_size(512 * 1024 * 1024),
        Duration::from_secs(30 + 8192)
    );
    assert_eq!(
        policy.timeout_for_size(u64::MAX),
        Duration::from_secs(86_400)
    );

    let zero_rate = UploadTimeoutPolicy {
        min_bytes_per_sec: 0,
        ..UploadTimeoutPolicy::default()
    };
    assert_eq!(
        zero_rate.timeout_for_size(u64::MAX),
        Duration::from_secs(86_400)
    );
}

#[tokio::test]
async fn book_file_service_stalled_stream_times_out_and_releases_lease() {
    let policy = UploadTimeoutPolicy {
        base_timeout: Duration::from_millis(60),
        min_bytes_per_sec: 1_000_000,
        min_timeout: Duration::from_millis(60),
        max_timeout: Duration::from_secs(5),
    };
    let service = BookFileService::with_timeout_policy(MockBookFileStore::default(), policy);
    let payload = b"retry-after-timeout".to_vec();
    let hash = blake3::hash(&payload).to_hex().to_string();

    let err = service
        .upload_book_file(hash.clone(), payload.len() as u64, PendingReader)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        LibraryApplicationError::BookFile(BookFileApplicationError::UploadTimeout)
    ));

    // Lease has been released, so probe sees NotFound and a retry succeeds.
    assert!(matches!(
        service.probe_book_file(&hash),
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotFound
        ))
    ));
    service
        .upload_book_file(hash.clone(), payload.len() as u64, Cursor::new(payload))
        .await
        .expect("retry upload after timeout succeeds");
    assert!(service.probe_book_file(&hash).is_ok());
}

#[tokio::test]
async fn book_file_service_finalizing_phase_is_not_preempted_by_stream_timeout() {
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let post_gate = Arc::new(SaveGate {
        entered: Mutex::new(Some(entered_tx)),
        release: tokio::sync::Mutex::new(Some(release_rx)),
    });

    let store = MockBookFileStore::default();
    store.set_post_read_gate(post_gate);

    let policy = UploadTimeoutPolicy {
        base_timeout: Duration::from_millis(40),
        min_bytes_per_sec: 1_000_000,
        min_timeout: Duration::from_millis(40),
        max_timeout: Duration::from_secs(5),
    };
    let service = Arc::new(BookFileService::with_timeout_policy(store, policy));

    let payload = b"finalize-protected".to_vec();
    let hash = blake3::hash(&payload).to_hex().to_string();

    let svc = Arc::clone(&service);
    let h = hash.clone();
    let data = payload.clone();
    let task = tokio::spawn(async move {
        let len = data.len() as u64;
        svc.upload_book_file(h, len, Cursor::new(data)).await
    });

    // Wait until stream EOF has transitioned the lease to Finalizing.
    entered_rx.await.unwrap();
    // Sleep well beyond the 40ms streaming deadline.
    tokio::time::sleep(Duration::from_millis(120)).await;

    // Probe and concurrent upload must still get UploadConflict (not preempted).
    assert!(matches!(
        service.probe_book_file(&hash),
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadConflict
        ))
    ));
    assert!(matches!(
        service
            .upload_book_file(hash.clone(), payload.len() as u64, Cursor::new(payload))
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadConflict
        ))
    ));

    release_tx.send(()).unwrap();
    task.await
        .unwrap()
        .expect("finalizing upload finishes cleanly");
    assert!(service.probe_book_file(&hash).is_ok());
}

#[tokio::test]
async fn book_file_service_rejects_shorter_and_longer_streams_as_size_mismatch() {
    let service = BookFileService::new(MockBookFileStore::default());
    let payload = b"exact-size-payload".to_vec();
    let hash = blake3::hash(&payload).to_hex().to_string();

    // Actual shorter than declared.
    let shorter = service
        .upload_book_file(
            hash.clone(),
            payload.len() as u64 + 5,
            Cursor::new(payload.clone()),
        )
        .await;
    assert!(matches!(
        shorter,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::SizeMismatch
        ))
    ));

    // Actual longer than declared.
    let longer = service
        .upload_book_file(
            hash.clone(),
            payload.len() as u64 - 1,
            Cursor::new(payload.clone()),
        )
        .await;
    assert!(matches!(
        longer,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::SizeMismatch
        ))
    ));

    // Invalid hash rejected by probe.
    assert!(matches!(
        service.probe_book_file("not-a-valid-hash"),
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::InvalidHashFormat
        ))
    ));

    // Exact match still succeeds cleanly afterwards.
    service
        .upload_book_file(hash, payload.len() as u64, Cursor::new(payload))
        .await
        .expect("exact size upload succeeds");
}

#[tokio::test]
async fn book_file_service_expired_streaming_lease_takeover_does_not_suffer_aba_removal() {
    // Simulate a stuck save gate that holds an expired streaming lease until after another upload takes over.
    let (entered_1_tx, entered_1_rx) = oneshot::channel();
    let (release_1_tx, release_1_rx) = oneshot::channel();
    let gate1 = Arc::new(SaveGate {
        entered: Mutex::new(Some(entered_1_tx)),
        release: tokio::sync::Mutex::new(Some(release_1_rx)),
    });

    let store = MockBookFileStore::default();
    store.set_gate(gate1);

    let policy = UploadTimeoutPolicy {
        base_timeout: Duration::from_millis(50),
        min_bytes_per_sec: 1_000_000,
        min_timeout: Duration::from_millis(50),
        max_timeout: Duration::from_secs(5),
    };
    let service = Arc::new(BookFileService::with_timeout_policy(store, policy));

    let payload = b"aba-test-payload".to_vec();
    let hash = blake3::hash(&payload).to_hex().to_string();

    // Task 1 enters save() and blocks before reading.
    let svc1 = Arc::clone(&service);
    let h1 = hash.clone();
    let d1 = payload.clone();
    let task1 = tokio::spawn(async move {
        let len = d1.len() as u64;
        svc1.upload_book_file(h1, len, Cursor::new(d1)).await
    });
    entered_1_rx.await.unwrap();

    // Wait for Task 1's streaming lease deadline to expire.
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Install gate2 isn't accessible directly once moved into service, so instead use a
    // second upload with PendingReader? No, we need Task 2 to stay in flight while Task 1 drops!
    // PendingReader stays in flight for 50ms — let's release Task 1 right after Task 2 starts.
    let svc2 = Arc::clone(&service);
    let h2 = hash.clone();
    let len = payload.len() as u64;
    let task2 = tokio::spawn(async move {
        svc2.upload_book_file(h2, len, PendingReader).await
    });

    // Give Task 2 a moment to take over the lease.
    tokio::time::sleep(Duration::from_millis(10)).await;

    // Release Task 1: its ExactSizeReader sees Instant::now() >= deadline and returns UploadTimeout,
    // dropping Task 1's UploadGuard. Because lease_id differs, Task 2's lease MUST remain intact!
    release_1_tx.send(()).unwrap();
    let res1 = task1.await.unwrap();
    assert!(matches!(
        res1,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadTimeout
        ))
    ));

    // Task 2's lease must STILL be active (not removed by Task 1's Drop)!
    assert!(matches!(
        service.probe_book_file(&hash),
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadConflict
        ))
    ));

    // Cleanly wait for Task 2 to time out.
    let res2 = task2.await.unwrap();
    assert!(matches!(
        res2,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadTimeout
        ))
    ));
}

#[tokio::test]
async fn book_file_service_eof_after_deadline_expiration_cannot_enter_finalizing() {
    let (bytes_read_tx, bytes_read_rx) = oneshot::channel();
    let (eof_release_tx, eof_release_rx) = oneshot::channel();
    let after_read_gate = Arc::new(SaveGate {
        entered: Mutex::new(Some(bytes_read_tx)),
        release: tokio::sync::Mutex::new(Some(eof_release_rx)),
    });

    let store = MockBookFileStore::default();
    store.set_after_first_read_gate(after_read_gate);

    let policy = UploadTimeoutPolicy {
        base_timeout: Duration::from_millis(50),
        min_bytes_per_sec: 1_000_000,
        min_timeout: Duration::from_millis(50),
        max_timeout: Duration::from_secs(5),
    };
    let service = Arc::new(BookFileService::with_timeout_policy(store, policy));

    let payload = b"eof-after-deadline-payload".to_vec();
    let hash = blake3::hash(&payload).to_hex().to_string();

    // Task 1 reads all payload bytes before deadline, then pauses before reading EOF (simulating async disk flush).
    let svc1 = Arc::clone(&service);
    let h1 = hash.clone();
    let d1 = payload.clone();
    let task1 = tokio::spawn(async move {
        let len = d1.len() as u64;
        svc1.upload_book_file(h1, len, Cursor::new(d1)).await
    });
    bytes_read_rx.await.unwrap();

    // Expire Task 1's streaming deadline, then start Task 2 which steals the expired lease.
    tokio::time::sleep(Duration::from_millis(80)).await;
    let svc2 = Arc::clone(&service);
    let h2 = hash.clone();
    let len = payload.len() as u64;
    let task2 = tokio::spawn(async move {
        svc2.upload_book_file(h2, len, PendingReader).await
    });
    tokio::time::sleep(Duration::from_millis(10)).await;

    // Release Task 1 to poll EOF: it must fail with UploadTimeout and NEVER persist or touch Task 2's lease.
    eof_release_tx.send(()).unwrap();
    let res1 = task1.await.unwrap();
    assert!(matches!(
        res1,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadTimeout
        ))
    ));
    assert!(matches!(
        service.probe_book_file(&hash),
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadConflict
        ))
    ));

    let res2 = task2.await.unwrap();
    assert!(matches!(
        res2,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::UploadTimeout
        ))
    ));
    assert!(matches!(
        service.probe_book_file(&hash),
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotFound
        ))
    ));
}

#[tokio::test]
async fn book_service_get_book_navigation_returns_navigation_and_enforces_invariants() {
    let payload = Bytes::from_static(b"navigation-book-bytes");
    let hash = blake3::hash(&payload);

    let active = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Active Book").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        payload.len() as u64,
    );
    let active_id = active.id().to_string();

    let mut archived = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Archived Book").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        payload.len() as u64,
    );
    let archived_id = archived.id().to_string();
    let _ = archived.archive().unwrap();

    let missing_file_hash = blake3::hash(b"missing-nav-file");
    let orphan_book = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Missing File Book").unwrap(),
        BookHash::new(missing_file_hash),
        BookType::EPUB,
        64,
    );
    let orphan_id = orphan_book.id().to_string();

    let cloud_book = Book::new_cloud_synced(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Cloud Missing File Book").unwrap(),
        BookHash::new(missing_file_hash),
        BookType::EPUB,
        64,
    );
    let cloud_id = cloud_book.id().to_string();

    let nav = BookNavigation::build(
        vec![TocEntryDraft {
            title: "  Chapter   One ".to_owned(),
            locator: Some(
                NavigationLocator::epub(
                    Some(0),
                    EpubResourcePath::parse("EPUB/ch1.xhtml").unwrap(),
                    EpubNavTarget::Fragment(EpubFragment::parse("sec-1").unwrap()),
                )
                .unwrap(),
            ),
            unit_offset: ReadingUnitOffset::new(0.25).unwrap(),
            flags: TocEntryFlags::empty(),
            children: vec![],
        }],
        vec![ReadingUnitDraft {
            is_linear: true,
            weight: 100,
            display_label: Some("EPUB/ch1.xhtml".to_owned()),
        }],
    )
    .unwrap();

    let repo = MockBookRepository::with_books(
        vec![active, archived, orphan_book, cloud_book],
        HashSet::new(),
    )
    .await;
    let store = MockBookFileStore::default();
    store.insert_book_file(hash, BookType::EPUB, payload);
    store.set_navigation(hash, nav);

    let bookfile = Arc::new(BookFileService::new(store));
    let cmd_service = BookCommandService::new(&repo, &bookfile);
    let query_service = BookQueryService::new(repo.db(), Arc::clone(&bookfile));

    for id in [&active_id, &archived_id] {
        let output = query_service
            .get_book_navigation(GetBookNavigationQuery { id: id.clone() })
            .await
            .expect("book navigation succeeds for active and archived books");
        assert_eq!(output.total_weight, 100);
        assert_eq!(output.linear_units.len(), 1);
        assert_eq!(output.toc.len(), 1);
        assert_eq!(output.toc[0].title, "Chapter One");
        assert_eq!(output.toc[0].start_progression, Some(0.25));
        assert!(matches!(
            output.toc[0].locator,
            Some(NavigationLocatorDto::Epub {
                spine_index: Some(0),
                ref href,
                target: EpubNavTargetDto::Fragment {
                    fragment: ref frag,
                },
            }) if href == "EPUB/ch1.xhtml" && frag == "sec-1"
        ));
    }

    cmd_service
        .execute(BookCommand::PurgeArchived {
            ids: vec![archived_id.clone()],
        })
        .await
        .unwrap();
    assert!(matches!(
        query_service
            .get_book_navigation(GetBookNavigationQuery { id: archived_id })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::NotFound
        ))
    ));

    assert!(matches!(
        query_service
            .get_book_navigation(GetBookNavigationQuery {
                id: "not-a-uuid".to_owned()
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::InvalidId
        ))
    ));
    assert!(matches!(
        query_service
            .get_book_navigation(GetBookNavigationQuery {
                id: BookId::from_uuid(Uuid::now_v7()).to_string()
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::NotFound
        ))
    ));
    assert!(matches!(
        query_service
            .get_book_navigation(GetBookNavigationQuery { id: orphan_id })
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotFound
        ))
    ));
    assert!(matches!(
        query_service
            .get_book_navigation(GetBookNavigationQuery { id: cloud_id })
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotDownloaded
        ))
    ));
}

#[test]
fn book_anchor_dtos_round_trip_normalize_paths_and_reject_invalid_payloads() {
    // 1. NavigationLocatorDto (EPUB + PDF)
    let epub_nav_dto = NavigationLocatorDto::Epub {
        spine_index: Some(2),
        href: "/OEBPS/./ch2.xhtml".to_owned(),
        target: EpubNavTargetDto::Fragment {
            fragment: "sec-2".to_owned(),
        },
    };
    let epub_nav_domain = epub_nav_dto.try_into_domain().expect("valid epub nav");
    assert_eq!(epub_nav_domain.epub_href().unwrap().as_str(), "OEBPS/ch2.xhtml");
    let epub_nav_back = NavigationLocatorDto::from(&epub_nav_domain);
    let epub_nav_json = serde_json::to_value(&epub_nav_back).unwrap();
    assert_eq!(
        epub_nav_json,
        serde_json::json!({
            "kind": "epub",
            "spine_index": 2,
            "href": "OEBPS/ch2.xhtml",
            "target": {
                "kind": "fragment",
                "fragment": "sec-2"
            }
        })
    );
    assert_eq!(
        serde_json::from_value::<NavigationLocatorDto>(epub_nav_json).unwrap(),
        epub_nav_back
    );

    let pdf_nav_dto = NavigationLocatorDto::Pdf {
        page_index: 5,
        target: PdfDestDto::Xyz {
            left: Some(10.0),
            top: Some(200.0),
            zoom: Some(1.5),
            normalized_top: Some(0.25),
        },
    };
    let pdf_nav_domain = pdf_nav_dto.clone().try_into_domain().expect("valid pdf nav");
    let pdf_nav_back = NavigationLocatorDto::from(&pdf_nav_domain);
    assert_eq!(pdf_nav_back, pdf_nav_dto);

    // 2. BookmarkLocatorDto (EPUB point CFI + unit_offset, PDF FitPage)
    let epub_bm_dto = BookmarkLocatorDto::Epub {
        spine_index: Some(0),
        href: "OEBPS/ch1.xhtml".to_owned(),
        target: EpubPointTargetDto::Cfi {
            cfi: "epubcfi(/6/4[ch1]!/4/2/1:8)".to_owned(),
        },
    };
    let epub_bm_domain = epub_bm_dto.clone().try_into_domain().expect("valid epub bm");
    assert_eq!(BookmarkLocatorDto::from(&epub_bm_domain), epub_bm_dto);

    let epub_offset_bm_dto = BookmarkLocatorDto::Epub {
        spine_index: Some(0),
        href: "OEBPS/cover.xhtml".to_owned(),
        target: EpubPointTargetDto::UnitOffset { offset: 0.5 },
    };
    let epub_offset_domain = epub_offset_bm_dto
        .clone()
        .try_into_domain()
        .expect("valid offset bm");
    assert_eq!(
        BookmarkLocatorDto::from(&epub_offset_domain),
        epub_offset_bm_dto
    );

    let pdf_bm_dto = BookmarkLocatorDto::Pdf {
        page_index: 1,
        target: PdfDestDto::FitPage,
    };
    let pdf_bm_domain = pdf_bm_dto.clone().try_into_domain().expect("valid pdf bm");
    assert_eq!(BookmarkLocatorDto::from(&pdf_bm_domain), pdf_bm_dto);

    // 3. HighlightLocatorDto (EPUB range CFI + PDF selection rects)
    let epub_hl_dto = HighlightLocatorDto::Epub {
        spine_index: Some(1),
        href: "OEBPS/../OEBPS/ch1.xhtml".to_owned(),
        target: EpubRangeTargetDto {
            cfi: "epubcfi(/6/4[ch1]!/4/2,/1:0,/1:12)".to_owned(),
        },
    };
    let epub_hl_domain = epub_hl_dto.try_into_domain().expect("valid epub highlight");
    assert_eq!(epub_hl_domain.epub_href().unwrap().as_str(), "OEBPS/ch1.xhtml");
    let epub_hl_json = serde_json::to_value(HighlightLocatorDto::from(&epub_hl_domain)).unwrap();
    assert_eq!(
        epub_hl_json,
        serde_json::json!({
            "kind": "epub",
            "spine_index": 1,
            "href": "OEBPS/ch1.xhtml",
            "target": {
                "cfi": "epubcfi(/6/4[ch1]!/4/2,/1:0,/1:12)"
            }
        })
    );

    let pdf_hl_dto = HighlightLocatorDto::Pdf {
        page_index: 3,
        target: PdfSelectionTargetDto {
            rects: vec![NormalizedRectDto {
                left: 0.1,
                top: 0.2,
                width: 0.6,
                height: 0.05,
            }],
            extra_pages: vec![PdfPageRectsDto {
                page_index: 4,
                rects: vec![NormalizedRectDto {
                    left: 0.1,
                    top: 0.05,
                    width: 0.4,
                    height: 0.05,
                }],
            }],
        },
    };
    let pdf_hl_domain = pdf_hl_dto.clone().try_into_domain().expect("valid pdf hl");
    assert_eq!(HighlightLocatorDto::from(&pdf_hl_domain), pdf_hl_dto);
    assert_eq!(
        serde_json::from_value::<HighlightLocatorDto>(
            serde_json::to_value(&pdf_hl_dto).unwrap()
        )
        .unwrap(),
        pdf_hl_dto
    );

    // 4. Reject invalid payloads in try_into_domain and serde(deny_unknown_fields).
    assert_eq!(
        HighlightLocatorDto::Epub {
            spine_index: Some(0),
            href: "ch1.xhtml".to_owned(),
            target: EpubRangeTargetDto {
                cfi: "epubcfi(/6/4!/4/2/1:0)".to_owned(),
            },
        }
        .try_into_domain()
        .unwrap_err(),
        BookDomainError::InvalidEpubCfi
    );
    assert_eq!(
        BookmarkLocatorDto::Epub {
            spine_index: Some(0),
            href: "../../escape.xhtml".to_owned(),
            target: EpubPointTargetDto::UnitOffset { offset: 0.0 },
        }
        .try_into_domain()
        .unwrap_err(),
        BookDomainError::InvalidEpubResourcePath
    );
    assert_eq!(
        HighlightLocatorDto::Pdf {
            page_index: 2,
            target: PdfSelectionTargetDto {
                rects: vec![],
                extra_pages: vec![],
            },
        }
        .try_into_domain()
        .unwrap_err(),
        BookDomainError::InvalidPdfSelection
    );

    // Verify BookAnchor / EpubAnchor / EpubPointTarget direct construction works as expected.
    let direct_bm = BookAnchor::Epub(EpubAnchor {
        spine_index: Some(0),
        href: EpubResourcePath::parse("ch1.xhtml").unwrap(),
        target: EpubPointTarget::UnitOffset(ReadingUnitOffset::ZERO),
    });
    assert!(matches!(
        BookmarkLocatorDto::from(&direct_bm),
        BookmarkLocatorDto::Epub {
            target: EpubPointTargetDto::UnitOffset { offset },
            ..
        } if offset == 0.0
    ));
}

#[test]
fn book_navigation_output_conversion_preserves_toc_and_units() {
    let nav = BookNavigation::build(
        vec![TocEntryDraft {
            title: "Chapter 1".to_owned(),
            locator: Some(
                NavigationLocator::epub(
                    Some(0),
                    EpubResourcePath::parse(String::from("OEBPS/ch1.xhtml")).unwrap(),
                    EpubNavTarget::Fragment(EpubFragment::parse(String::from("sec-1")).unwrap()),
                )
                .unwrap(),
            ),
            unit_offset: ReadingUnitOffset::ZERO,
            flags: TocEntryFlags::empty(),
            children: vec![],
        }],
        vec![ReadingUnitDraft {
            is_linear: true,
            weight: 42,
            display_label: Some("OEBPS/ch1.xhtml".to_owned()),
        }],
    )
    .unwrap();

    let output = BookNavigationOutput::from(nav);
    assert_eq!(output.toc[0].title, "Chapter 1");
    assert_eq!(
        output.linear_units[0].display_label.as_deref(),
        Some("OEBPS/ch1.xhtml")
    );
    match &output.toc[0].locator {
        Some(NavigationLocatorDto::Epub {
            href,
            target: EpubNavTargetDto::Fragment { fragment },
            ..
        }) => {
            assert_eq!(href, "OEBPS/ch1.xhtml");
            assert_eq!(fragment, "sec-1");
        }
        other => panic!("unexpected locator dto: {other:?}"),
    }
}

#[tokio::test]
async fn book_service_create_populates_file_metadata_and_converges_output() {
    let payload = Bytes::from_static(b"%PDF-1.4-mock");
    let hash = blake3::hash(&payload);
    let hash_hex = hash.to_hex().to_string();

    let store = MockBookFileStore::default();
    store.insert_book_file_with_pages(hash, BookType::PDF, payload.clone(), Some(128));
    store.set_file_metadata(
        hash,
        MockBookFileMetadata {
            book_type: BookType::PDF,
            file_size: payload.len() as u64,
            page_count: Some(128),
            subtitle: Some(BookSubtitle::parse("Second Edition").unwrap()),
            authors: vec![
                BookAuthor::parse("Ada Lovelace").unwrap(),
                BookAuthor::parse("Grace Hopper").unwrap(),
            ],
            publisher: Some(BookPublisher::parse("MIT Press").unwrap()),
            published_date: Some(BookPublishedDate::parse("2024-03").unwrap()),
            language: Some(BookLanguage::parse("en-us").unwrap()),
            description: Some(BookDescription::parse("Mock PDF book").unwrap()),
            identifier: Some(BookIdentifier::parse("978-0-306-40615-7").unwrap()),
        },
    );

    let repo = MockBookRepository::new_empty().await;
    let bookfile = Arc::new(BookFileService::new(store));
    let cmd_service = BookCommandService::new(&repo, &bookfile);
    let query_service = BookQueryService::new(repo.db(), Arc::clone(&bookfile));

    let created_id = Uuid::now_v7().to_string();
    cmd_service
        .execute(BookCommand::Add {
            id: created_id.clone(),
            title: "PDF With Metadata".into(),
            file_hash: hash_hex,
            group_id: None,
        })
        .await
        .expect("create book");

    let created = query_service
        .project_bookshelf()
        .await
        .unwrap()
        .into_iter()
        .find(|b| b.id == created_id)
        .unwrap();
    let detail = query_service
        .project_book_detail(BookId::parse(&created_id).unwrap())
        .await
        .expect("project book detail")
        .expect("active book detail");
    let output: BookMetadataOutput = detail.metadata;

    let expected_updated_at = {
        let book_id = BookId::parse(&created_id).unwrap();
        let stored_book = repo
            .books
            .lock()
            .unwrap()
            .iter()
            .find(|book| book.id() == &book_id)
            .cloned()
            .unwrap();
        let stored_meta = repo.metadata.lock().unwrap().get(&book_id).cloned().unwrap();
        stored_book
            .updated_at()
            .max(stored_meta.updated_at())
            .to_string()
    };

    assert_eq!(output.book_id, created_id);
    assert_eq!(output.subtitle.as_deref(), Some("Second Edition"));
    assert_eq!(output.authors, vec!["Ada Lovelace", "Grace Hopper"]);
    assert_eq!(output.publisher.as_deref(), Some("MIT Press"));
    assert_eq!(output.published_date.as_deref(), Some("2024-03"));
    assert_eq!(output.language.as_deref(), Some("en-US"));
    assert_eq!(output.description.as_deref(), Some("Mock PDF book"));
    assert_eq!(output.identifier.as_deref(), Some("9780306406157"));
    assert_eq!(output.book_type, "PDF");
    assert_eq!(output.file_size, payload.len() as u64);
    assert_eq!(output.page_count, Some(128));
    assert_eq!(output.created_at, created.created_at);
    assert_eq!(output.updated_at, expected_updated_at);
}

#[tokio::test]
async fn book_service_metadata_changes_enforce_validation_active_state_and_existence() {
    let payload = Bytes::from_static(b"epub-bytes");
    let hash = blake3::hash(&payload);
    let hash_hex = hash.to_hex().to_string();

    let store = MockBookFileStore::default();
    store.insert_book_file(hash, BookType::EPUB, payload);
    let repo = MockBookRepository::new_empty().await;
    let bookfile = Arc::new(BookFileService::new(store));
    let cmd_service = BookCommandService::new(&repo, &bookfile);
    let query_service = BookQueryService::new(repo.db(), Arc::clone(&bookfile));

    let created_id = Uuid::now_v7().to_string();
    let created_book_id = BookId::parse(&created_id).unwrap();
    cmd_service
        .execute(BookCommand::Add {
            id: created_id.clone(),
            title: "Editable Metadata Book".into(),
            file_hash: hash_hex,
            group_id: None,
        })
        .await
        .expect("create book");
    let created = query_service
        .project_bookshelf()
        .await
        .unwrap()
        .into_iter()
        .find(|b| b.id == created_id)
        .unwrap();

    // An unchanged full edit is accepted, and empty strings represent cleared optional values.
    cmd_service
        .execute(empty_metadata_edit(created_id.clone()))
        .await
        .unwrap();

    // Invalid fields reject the complete edit before persistence.
    let BookCommand::EditMetadata {
        id,
        authors,
        publisher,
        published_date,
        language,
        description,
        identifier,
        ..
    } = empty_metadata_edit(created_id.clone())
    else {
        unreachable!()
    };
    assert!(matches!(
        cmd_service
            .execute(BookCommand::EditMetadata {
                id,
                subtitle: " Leading".into(),
                authors,
                publisher,
                published_date,
                language,
                description,
                identifier,
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidSubtitle))
    ));

    let BookCommand::EditMetadata {
        id,
        subtitle,
        publisher,
        published_date,
        language,
        description,
        identifier,
        ..
    } = empty_metadata_edit(created_id.clone())
    else {
        unreachable!()
    };
    assert!(matches!(
        cmd_service
            .execute(BookCommand::EditMetadata {
                id,
                subtitle,
                authors: vec!["Alice".into(), "Alice".into()],
                publisher,
                published_date,
                language,
                description,
                identifier,
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidAuthor))
    ));

    let BookCommand::EditMetadata {
        id,
        subtitle,
        authors,
        publisher,
        language,
        description,
        identifier,
        ..
    } = empty_metadata_edit(created_id.clone())
    else {
        unreachable!()
    };
    assert!(matches!(
        cmd_service
            .execute(BookCommand::EditMetadata {
                id,
                subtitle,
                authors,
                publisher,
                published_date: "2023-02-29".into(),
                language,
                description,
                identifier,
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidPublishedDate))
    ));

    let BookCommand::EditMetadata {
        id,
        subtitle,
        authors,
        publisher,
        published_date,
        description,
        identifier,
        ..
    } = empty_metadata_edit(created_id.clone())
    else {
        unreachable!()
    };
    assert!(matches!(
        cmd_service
            .execute(BookCommand::EditMetadata {
                id,
                subtitle,
                authors,
                publisher,
                published_date,
                language: "english".into(),
                description,
                identifier,
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidLanguage))
    ));

    let BookCommand::EditMetadata {
        id,
        subtitle,
        authors,
        publisher,
        published_date,
        language,
        identifier,
        ..
    } = empty_metadata_edit(created_id.clone())
    else {
        unreachable!()
    };
    assert!(matches!(
        cmd_service
            .execute(BookCommand::EditMetadata {
                id,
                subtitle,
                authors,
                publisher,
                published_date,
                language,
                description: "   ".into(),
                identifier,
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidDescription))
    ));

    let BookCommand::EditMetadata {
        id,
        subtitle,
        authors,
        publisher,
        published_date,
        language,
        description,
        ..
    } = empty_metadata_edit(created_id.clone())
    else {
        unreachable!()
    };
    assert!(matches!(
        cmd_service
            .execute(BookCommand::EditMetadata {
                id,
                subtitle,
                authors,
                publisher,
                published_date,
                language,
                description,
                identifier: "978-0-306-40615-8".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidIdentifier))
    ));

    // A single command updates all editable fields and canonicalizes value objects.
    cmd_service
        .execute(BookCommand::EditMetadata {
            id: created_id.clone(),
            subtitle: "Vol. 1".into(),
            authors: vec!["Alice".into(), "Bob".into()],
            publisher: "Shiro".into(),
            published_date: "2025".into(),
            language: "ja-jp".into(),
            description: "Synopsis".into(),
            identifier: "ISBN-10:0-8044-2957-x".into(),
        })
        .await
        .unwrap();

    let updated = query_service
        .project_book_detail(created_book_id.clone())
        .await
        .unwrap()
        .unwrap()
        .metadata;
    assert_eq!(updated.subtitle.as_deref(), Some("Vol. 1"));
    assert_eq!(updated.authors, vec!["Alice", "Bob"]);
    assert_eq!(updated.publisher.as_deref(), Some("Shiro"));
    assert_eq!(updated.published_date.as_deref(), Some("2025"));
    assert_eq!(updated.language.as_deref(), Some("ja-JP"));
    assert_eq!(updated.description.as_deref(), Some("Synopsis"));
    assert_eq!(updated.identifier.as_deref(), Some("080442957X"));
    assert_eq!(updated.page_count, None);
    let expected_updated_at = {
        let stored_book = repo
            .books
            .lock()
            .unwrap()
            .iter()
            .find(|book| book.id() == &created_book_id)
            .cloned()
            .unwrap();
        let stored_meta = repo
            .metadata
            .lock()
            .unwrap()
            .get(&created_book_id)
            .cloned()
            .unwrap();
        stored_book
            .updated_at()
            .max(stored_meta.updated_at())
            .to_string()
    };
    assert_eq!(updated.created_at, created.created_at);
    assert_eq!(updated.updated_at, expected_updated_at);

    cmd_service
        .execute(empty_metadata_edit(created_id.clone()))
        .await
        .unwrap();
    let cleared = query_service
        .project_book_detail(created_book_id.clone())
        .await
        .unwrap()
        .unwrap()
        .metadata;
    assert_eq!(cleared.subtitle, None);
    assert!(cleared.authors.is_empty());
    assert_eq!(cleared.publisher, None);
    assert_eq!(cleared.published_date, None);
    assert_eq!(cleared.language, None);
    assert_eq!(cleared.description, None);
    assert_eq!(cleared.identifier, None);

    // Distinct timestamps on Book vs BookMetadata verify project_book_detail picks the newer updated_at
    // while keeping created_at from Book.
    let distinct_id = BookId::from_uuid(Uuid::now_v7());
    let distinct_book = Book::reconstruct(
        distinct_id.clone(),
        BookTitle::parse("Distinct Timestamps").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        10,
        BookSyncState::LocalOnly,
        None,
        "2025-01-01T00:00:00Z".parse().unwrap(),
        "2025-01-02T00:00:00Z".parse().unwrap(),
        None,
        None,
    );
    let distinct_meta = BookMetadata::reconstruct(
        distinct_id.clone(),
        None,
        Vec::new(),
        None,
        None,
        None,
        None,
        None,
        None,
        "2026-06-01T00:00:00Z".parse().unwrap(),
        "2026-06-02T00:00:00Z".parse().unwrap(),
        None,
    );
    repo.books.lock().unwrap().push(distinct_book);
    repo.metadata
        .lock()
        .unwrap()
        .insert(distinct_id.clone(), distinct_meta);
    repo.sync_db().await;
    let distinct_output = query_service
        .project_book_detail(distinct_id)
        .await
        .unwrap()
        .unwrap()
        .metadata;
    assert_eq!(distinct_output.created_at, "2025-01-01T00:00:00Z");
    assert_eq!(distinct_output.updated_at, "2026-06-02T00:00:00Z");

    let book_newer_id = BookId::from_uuid(Uuid::now_v7());
    let book_newer = Book::reconstruct(
        book_newer_id.clone(),
        BookTitle::parse("Book Newer Timestamp").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        10,
        BookSyncState::LocalOnly,
        None,
        "2025-01-01T00:00:00Z".parse().unwrap(),
        "2026-08-02T00:00:00Z".parse().unwrap(),
        None,
        None,
    );
    let meta_older = BookMetadata::reconstruct(
        book_newer_id.clone(),
        None,
        Vec::new(),
        None,
        None,
        None,
        None,
        None,
        None,
        "2026-06-01T00:00:00Z".parse().unwrap(),
        "2026-06-02T00:00:00Z".parse().unwrap(),
        None,
    );
    repo.books.lock().unwrap().push(book_newer);
    repo.metadata
        .lock()
        .unwrap()
        .insert(book_newer_id.clone(), meta_older);
    repo.sync_db().await;
    let book_newer_output = query_service
        .project_book_detail(book_newer_id)
        .await
        .unwrap()
        .unwrap()
        .metadata;
    assert_eq!(book_newer_output.created_at, "2025-01-01T00:00:00Z");
    assert_eq!(book_newer_output.updated_at, "2026-08-02T00:00:00Z");

    // Archived books return None on project_book_detail and reject edits, and restore enables them again.
    let mut archived = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Archived").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        10,
    );
    let archived_book_id = archived.id().clone();
    let archived_id = archived_book_id.to_string();
    let _ = archived.archive().unwrap();
    let mut archived_meta = BookMetadata::empty(archived_book_id.clone());
    let _ = archived_meta.archive().unwrap();
    repo.books.lock().unwrap().push(archived);
    repo.metadata
        .lock()
        .unwrap()
        .insert(archived_book_id.clone(), archived_meta);
    repo.sync_db().await;

    assert_eq!(
        query_service
            .project_book_detail(archived_book_id)
            .await
            .unwrap(),
        None
    );
    assert!(matches!(
        cmd_service
            .execute(empty_metadata_edit(archived_id.clone()))
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::AlreadyArchived))
    ));

    cmd_service
        .execute(BookCommand::Archive {
            ids: vec![created_id.clone()],
        })
        .await
        .unwrap();
    assert!(matches!(
        cmd_service
            .execute(empty_metadata_edit(created_id.clone()))
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::AlreadyArchived))
    ));
    cmd_service
        .execute(BookCommand::Restore {
            id: created_id.clone(),
        })
        .await
        .unwrap();
    cmd_service
        .execute(BookCommand::EditMetadata {
            id: created_id,
            subtitle: String::new(),
            authors: Vec::new(),
            publisher: "Restored Press".into(),
            published_date: String::new(),
            language: String::new(),
            description: String::new(),
            identifier: String::new(),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn region_projections_reflect_active_archived_restored_and_purged_lifecycle()
{
    let payload = Bytes::from_static(b"%PDF-1.4-archived-query-fixture");
    let hash = blake3::hash(&payload);
    let hash_hex = hash.to_hex().to_string();

    let store = MockBookFileStore::default();
    store.insert_book_file_with_pages(hash, BookType::PDF, payload.clone(), Some(42));
    store.set_file_metadata(
        hash,
        MockBookFileMetadata {
            book_type: BookType::PDF,
            file_size: payload.len() as u64,
            page_count: Some(42),
            subtitle: Some(BookSubtitle::parse("Archived Subtitle").unwrap()),
            authors: vec![BookAuthor::parse("Jane Doe").unwrap()],
            publisher: Some(BookPublisher::parse("Archive House").unwrap()),
            published_date: Some(BookPublishedDate::parse("2025-11").unwrap()),
            language: Some(BookLanguage::parse("en").unwrap()),
            description: Some(BookDescription::parse("Preserved in archive").unwrap()),
            identifier: Some(BookIdentifier::parse("978-0-306-40615-7").unwrap()),
        },
    );

    let book_repo = MockBookRepository::new_empty().await;
    let ctx = LibraryContext::new(
        book_repo.db(),
        book_repo.clone(),
        book_repo.group_repo(),
        book_repo.tag_repo(),
        Arc::new(BookFileService::new(store)),
    );
    let book_cmd = ctx.book_command_service();
    let book_query = ctx.book_query_service();
    let tag_cmd = ctx.tag_command_service();
    let tag_query = ctx.tag_query_service();

    let created_id = Uuid::now_v7().to_string();
    let created_book_id = BookId::parse(&created_id).unwrap();
    book_cmd
        .execute(BookCommand::Add {
            id: created_id.clone(),
            title: "Lifecycle Book".into(),
            file_hash: hash_hex,
            group_id: None,
        })
        .await
        .unwrap();

    let plain_tag_id = Uuid::now_v7().to_string();
    tag_cmd
        .execute(TagCommand::Define {
            id: plain_tag_id.clone(),
            name: "Favorites".into(),
            parent_id: None,
            color: "#112233".into(),
            allows_value: false,
            value_regex: None,
        })
        .await
        .unwrap();

    let valued_tag_id = Uuid::now_v7().to_string();
    tag_cmd
        .execute(TagCommand::Define {
            id: valued_tag_id.clone(),
            name: "Rating".into(),
            parent_id: None,
            color: "#445566".into(),
            allows_value: true,
            value_regex: Some("^[1-5]$".into()),
        })
        .await
        .unwrap();

    tag_cmd
        .execute(TagCommand::BindBook {
            book_id: created_id.clone(),
            tag_id: plain_tag_id.clone(),
            value: None,
        })
        .await
        .unwrap();
    tag_cmd
        .execute(TagCommand::BindBook {
            book_id: created_id.clone(),
            tag_id: valued_tag_id.clone(),
            value: Some("5".into()),
        })
        .await
        .unwrap();

    assert!(book_query.project_archived_items().await.unwrap().is_empty());
    let active_detail = book_query
        .project_book_detail(created_book_id.clone())
        .await
        .unwrap()
        .expect("active detail");
    assert_eq!(active_detail.tags.len(), 2);
    assert_eq!(
        tag_query.project_bookshelf_tag_index().await.unwrap(),
        vec![BookTagIndexEntryDto {
            book_id: created_id.clone(),
            tags: active_detail.tags.clone(),
        }]
    );

    // Archiving moves book to project_archived_items and hides from active detail & bookshelf tag index.
    book_cmd
        .execute(BookCommand::Archive {
            ids: vec![created_id.clone()],
        })
        .await
        .unwrap();

    assert!(book_query.project_bookshelf().await.unwrap().is_empty());
    assert!(tag_query.project_bookshelf_tag_index().await.unwrap().is_empty());
    assert_eq!(
        book_query
            .project_book_detail(created_book_id.clone())
            .await
            .unwrap(),
        None
    );
    let archived_list = book_query.project_archived_items().await.unwrap();
    assert_eq!(archived_list.len(), 1);
    let ArchivedItemDto::Book(ref archived_book) = archived_list[0] else {
        panic!("expected archived book item");
    };
    assert_eq!(archived_book.book.id, created_id);
    assert_eq!(archived_book.book.title, "Lifecycle Book");
    assert_eq!(archived_book.book.book_type, "PDF");
    assert_eq!(archived_book.book.file_size, payload.len() as u64);
    assert!(!archived_book.archived_at.is_empty());

    // Restore returns metadata & tag bindings to active projections.
    book_cmd
        .execute(BookCommand::Restore {
            id: created_id.clone(),
        })
        .await
        .unwrap();
    assert!(book_query.project_archived_items().await.unwrap().is_empty());
    let restored_detail = book_query
        .project_book_detail(created_book_id.clone())
        .await
        .unwrap()
        .expect("restored detail");
    assert_eq!(restored_detail.metadata.subtitle.as_deref(), Some("Archived Subtitle"));
    assert_eq!(restored_detail.metadata.authors, vec!["Jane Doe"]);
    assert_eq!(restored_detail.metadata.publisher.as_deref(), Some("Archive House"));
    assert_eq!(restored_detail.metadata.published_date.as_deref(), Some("2025-11"));
    assert_eq!(restored_detail.metadata.language.as_deref(), Some("en"));
    assert_eq!(restored_detail.metadata.description.as_deref(), Some("Preserved in archive"));
    assert_eq!(restored_detail.metadata.identifier.as_deref(), Some("9780306406157"));
    assert_eq!(restored_detail.metadata.book_type, "PDF");
    assert_eq!(restored_detail.metadata.file_size, payload.len() as u64);
    assert_eq!(restored_detail.metadata.page_count, Some(42));
    assert_eq!(restored_detail.tags, active_detail.tags);
    assert_eq!(
        tag_query.project_bookshelf_tag_index().await.unwrap(),
        vec![BookTagIndexEntryDto {
            book_id: created_id.clone(),
            tags: active_detail.tags,
        }]
    );

    // Archive + purge removes from both active and archived projections.
    book_cmd
        .execute(BookCommand::Archive {
            ids: vec![created_id.clone()],
        })
        .await
        .unwrap();
    book_cmd
        .execute(BookCommand::PurgeArchived {
            ids: vec![created_id],
        })
        .await
        .unwrap();
    assert!(book_query.project_archived_items().await.unwrap().is_empty());
    assert_eq!(
        book_query.project_book_detail(created_book_id).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn bookmark_service_enforces_validation_ownership_uniqueness_and_hard_delete() {
    let epub_hash = blake3::hash(b"epub-bookmark-fixture");
    let pdf_hash = blake3::hash(b"pdf-bookmark-fixture");

    // Empty file store proves bookmark write guards depend solely on DB metadata/book_type!
    let store = MockBookFileStore::default();

    let epub_book = Book::new_cloud_synced(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("EPUB Book").unwrap(),
        BookHash::new(epub_hash),
        BookType::EPUB,
        1024,
    );
    let other_book = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Other EPUB Book").unwrap(),
        BookHash::new(epub_hash),
        BookType::EPUB,
        1024,
    );
    let pdf_book = Book::new_cloud_synced(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("PDF Book").unwrap(),
        BookHash::new(pdf_hash),
        BookType::PDF,
        2048,
    );
    let mut archived_book = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Archived EPUB").unwrap(),
        BookHash::new(epub_hash),
        BookType::EPUB,
        1024,
    );
    let _ = archived_book.archive().unwrap();

    let epub_domain_id = epub_book.id().clone();
    let pdf_domain_id = pdf_book.id().clone();
    let archived_domain_id = archived_book.id().clone();
    let epub_id = epub_book.id().to_string();
    let other_id = other_book.id().to_string();
    let pdf_id = pdf_book.id().to_string();

    let book_repo = MockBookRepository::with_books(
        vec![epub_book, other_book, pdf_book, archived_book],
        HashSet::new(),
    )
    .await;
    book_repo.metadata.lock().unwrap().insert(
        pdf_domain_id.clone(),
        BookMetadata::new(
            pdf_domain_id,
            None,
            Vec::new(),
            None,
            None,
            None,
            None,
            None,
            Some(10),
        ),
    );
    book_repo.sync_db().await;

    let ctx = LibraryContext::new(
        book_repo.db(),
        book_repo.clone(),
        book_repo.group_repo(),
        book_repo.tag_repo(),
        Arc::new(BookFileService::new(store)),
    );

    let svc = ctx.book_command_service();
    let query_svc = ctx.book_query_service();

    // 1. Locator validation errors map to typed BookApplicationError variants (never Storage).
    assert!(matches!(
        svc.execute(BookCommand::AddBookmark {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubPointTargetDto::Cfi {
                    cfi: "not-a-cfi".into(),
                },
            },
            progression: None,
            label: None,
        })
        .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidEpubCfi))
    ));
    assert!(matches!(
        svc.execute(BookCommand::AddBookmark {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "../escape.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.2 },
            },
            progression: None,
            label: None,
        })
        .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::InvalidEpubResourcePath
        ))
    ));
    assert!(matches!(
        svc.execute(BookCommand::AddBookmark {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.2 },
            },
            progression: Some(1.5),
            label: None,
        })
        .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::InvalidBookProgression
        ))
    ));
    assert!(matches!(
        svc.execute(BookCommand::AddBookmark {
            id: Uuid::now_v7().to_string(),
            book_id: pdf_id.clone(),
            locator: BookmarkLocatorDto::Pdf {
                page_index: 10,
                target: PdfDestDto::PageOnly,
            },
            progression: None,
            label: None,
        })
        .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::InvalidPdfDestination
        ))
    ));

    // 2. Format mismatches.
    assert!(matches!(
        svc.execute(BookCommand::AddBookmark {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: BookmarkLocatorDto::Pdf {
                page_index: 0,
                target: PdfDestDto::PageOnly,
            },
            progression: None,
            label: None,
        })
        .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::LocatorFormatMismatch
        ))
    ));

    // 3. Add normalizes href, rejects duplicate exact locator, enforces ownership & archived checks.
    let created_id = Uuid::now_v7().to_string();
    svc.execute(BookCommand::AddBookmark {
        id: created_id.clone(),
        book_id: epub_id.clone(),
        locator: BookmarkLocatorDto::Epub {
            spine_index: Some(0),
            href: "./OEBPS/ch1.xhtml".into(),
            target: EpubPointTargetDto::Cfi {
                cfi: "epubcfi(/6/4[ch1]!/4/2/1:4)".into(),
            },
        },
        progression: Some(0.1),
        label: Some("Start".into()),
    })
    .await
    .unwrap();
    let epub_bms = query_svc
        .project_book_bookmarks(epub_domain_id.clone())
        .await
        .unwrap();
    assert_eq!(epub_bms.len(), 1);
    assert_eq!(epub_bms[0].id, created_id);
    assert!(matches!(
        &epub_bms[0].locator,
        BookmarkLocatorDto::Epub { href, .. } if href == "OEBPS/ch1.xhtml"
    ));

    assert!(matches!(
        svc.execute(BookCommand::AddBookmark {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "/OEBPS/ch1.xhtml".into(),
                target: EpubPointTargetDto::Cfi {
                    cfi: "epubcfi(/6/4[ch1]!/4/2/1:4)".into(),
                },
            },
            progression: None,
            label: None,
        })
        .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::AlreadyExists
        ))
    ));

    // PDF -0.0 and 0.0 match as duplicate bookmark.
    svc.execute(BookCommand::AddBookmark {
        id: Uuid::now_v7().to_string(),
        book_id: pdf_id.clone(),
        locator: BookmarkLocatorDto::Pdf {
            page_index: 2,
            target: PdfDestDto::Xyz {
                left: Some(-0.0),
                top: Some(100.0),
                zoom: Some(1.0),
                normalized_top: Some(0.25),
            },
        },
        progression: None,
        label: None,
    })
    .await
    .unwrap();
    assert!(matches!(
        svc.execute(BookCommand::AddBookmark {
            id: Uuid::now_v7().to_string(),
            book_id: pdf_id.clone(),
            locator: BookmarkLocatorDto::Pdf {
                page_index: 2,
                target: PdfDestDto::Xyz {
                    left: Some(0.0),
                    top: Some(100.0),
                    zoom: Some(1.0),
                    normalized_top: Some(0.25),
                },
            },
            progression: None,
            label: None,
        })
        .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::AlreadyExists
        ))
    ));

    // Cross-book write access is rejected as BookmarkApplicationError::NotFound.
    assert!(matches!(
        svc.execute(BookCommand::RemoveBookmark {
            book_id: other_id.clone(),
            bookmark_id: created_id.clone(),
        })
        .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::NotFound
        ))
    ));
    assert!(matches!(
        svc.execute(BookCommand::ChangeBookmarkLabel {
            book_id: other_id,
            bookmark_id: created_id.clone(),
            label: "WrongBook".into(),
        })
        .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::NotFound
        ))
    ));

    // Archived book returns empty bookmark projection and rejects writes with AlreadyArchived.
    assert!(
        query_svc
            .project_book_bookmarks(archived_domain_id.clone())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        svc.execute(BookCommand::AddBookmark {
            id: Uuid::now_v7().to_string(),
            book_id: archived_domain_id.to_string(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.5 },
            },
            progression: None,
            label: None,
        })
        .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));

    // Label update, unchanged check, clear, and permanent removal.
    assert!(matches!(
        svc.execute(BookCommand::ChangeBookmarkLabel {
            book_id: epub_id.clone(),
            bookmark_id: created_id.clone(),
            label: "Start".into(),
        })
        .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::Domain(BookmarkDomainError::LabelUnchanged)
        ))
    ));
    svc.execute(BookCommand::ClearBookmarkLabel {
        book_id: epub_id.clone(),
        bookmark_id: created_id.clone(),
    })
    .await
    .unwrap();
    assert_eq!(
        query_svc
            .project_book_bookmarks(epub_domain_id.clone())
            .await
            .unwrap()[0]
            .label,
        None
    );

    svc.execute(BookCommand::RemoveBookmark {
        book_id: epub_id,
        bookmark_id: created_id,
    })
    .await
    .unwrap();
    assert!(
        query_svc
            .project_book_bookmarks(epub_domain_id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn highlight_service_enforces_multi_highlight_merging_stacking_bounds_and_anchors() {
    let epub_hash = blake3::hash(b"epub-highlight-fixture");
    let pdf_hash = blake3::hash(b"pdf-highlight-fixture");

    // Empty file store proves highlight write guards depend solely on DB metadata/book_type!
    let store = MockBookFileStore::default();

    let epub_book = Book::new_cloud_synced(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("EPUB Highlight Book").unwrap(),
        BookHash::new(epub_hash),
        BookType::EPUB,
        1024,
    );
    let other_book = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Other Highlight Book").unwrap(),
        BookHash::new(epub_hash),
        BookType::EPUB,
        1024,
    );
    let pdf_book = Book::new_cloud_synced(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("PDF Highlight Book").unwrap(),
        BookHash::new(pdf_hash),
        BookType::PDF,
        2048,
    );
    let mut archived_book = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Archived Highlight Book").unwrap(),
        BookHash::new(epub_hash),
        BookType::EPUB,
        1024,
    );
    let _ = archived_book.archive().unwrap();

    let epub_book_domain_id = epub_book.id().clone();
    let pdf_book_domain_id = pdf_book.id().clone();
    let archived_book_domain_id = archived_book.id().clone();
    let epub_id = epub_book.id().to_string();
    let other_id = other_book.id().to_string();
    let pdf_id = pdf_book.id().to_string();

    let book_repo = MockBookRepository::with_books(
        vec![epub_book, other_book, pdf_book, archived_book],
        HashSet::new(),
    )
    .await;
    book_repo.metadata.lock().unwrap().insert(
        pdf_book_domain_id.clone(),
        BookMetadata::new(
            pdf_book_domain_id,
            None,
            Vec::new(),
            None,
            None,
            None,
            None,
            None,
            Some(5),
        ),
    );
    let anchor_ts = jiff::Timestamp::now();
    let hidden_anchor = BookSpan::reconstruct(
        BookSpanId::from_uuid(Uuid::now_v7()),
        epub_book_domain_id.clone(),
        HighlightLocator::epub(
            Some(0),
            EpubResourcePath::parse("OEBPS/ch1.xhtml").unwrap(),
            EpubRangeCfi::parse("epubcfi(/6/4[ch1]!/4/2,/1:0,/1:4)").unwrap(),
        )
        .unwrap(),
        None,
        SpanQuote::parse("anchor text").unwrap(),
        None,
        anchor_ts,
        anchor_ts,
    )
    .unwrap();
    let hidden_anchor_id = hidden_anchor.id().to_string();
    book_repo.spans.lock().unwrap().push(hidden_anchor);
    book_repo.sync_db().await;

    let ctx = LibraryContext::new(
        book_repo.db(),
        book_repo.clone(),
        book_repo.group_repo(),
        book_repo.tag_repo(),
        Arc::new(BookFileService::new(store)),
    );

    let svc = ctx.book_command_service();
    let query_svc = ctx.book_query_service();

    let shared_locator = HighlightLocatorDto::Epub {
        spine_index: Some(0),
        href: "./OEBPS/ch1.xhtml".into(),
        target: EpubRangeTargetDto {
            cfi: "epubcfi(/6/4[ch1]!/4/2,/1:0,/3:15)".into(),
        },
    };

    // 1. Color & style validation errors.
    assert!(matches!(
        svc.execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: shared_locator.clone(),
            progression: None,
            quote: "Quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FF000019".into()),
            },
        })
        .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::Domain(BookSpanDomainError::ColorTooTransparent)
        ))
    ));
    assert!(matches!(
        svc.execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: shared_locator.clone(),
            progression: None,
            quote: "Quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FF000000".into()),
            },
        })
        .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::Domain(BookSpanDomainError::ColorTooTransparent)
        ))
    ));
    assert!(matches!(
        svc.execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: shared_locator.clone(),
            progression: None,
            quote: "Quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Underline,
                color: None,
            },
        })
        .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::Domain(BookSpanDomainError::MissingColorForStyle)
        ))
    ));

    // 2. PDF bounds & locator validation errors map to BookApplicationError.
    assert!(matches!(
        svc.execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: pdf_id.clone(),
            locator: HighlightLocatorDto::Pdf {
                page_index: 3,
                target: PdfSelectionTargetDto {
                    rects: vec![NormalizedRectDto {
                        left: 0.1,
                        top: 0.1,
                        width: 0.5,
                        height: 0.1,
                    }],
                    extra_pages: vec![PdfPageRectsDto {
                        page_index: 5,
                        rects: vec![NormalizedRectDto {
                            left: 0.1,
                            top: 0.1,
                            width: 0.5,
                            height: 0.1,
                        }],
                    }],
                },
            },
            progression: None,
            quote: "Out of bounds".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3B".into()),
            },
        })
        .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::InvalidPdfSelection
        ))
    ));
    assert!(matches!(
        svc.execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: pdf_id.clone(),
            locator: HighlightLocatorDto::Pdf {
                page_index: 0,
                target: PdfSelectionTargetDto {
                    rects: vec![NormalizedRectDto {
                        left: 0.1,
                        top: 0.1,
                        width: 0.0,
                        height: 0.1,
                    }],
                    extra_pages: vec![],
                },
            },
            progression: None,
            quote: "Zero width".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3B".into()),
            },
        })
        .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::InvalidNormalizedRect
        ))
    ));
    assert!(matches!(
        svc.execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: HighlightLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubRangeTargetDto {
                    cfi: "epubcfi(/6/4!/4/2/1:0)".into(),
                },
            },
            progression: None,
            quote: "Point CFI".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3B".into()),
            },
        })
        .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidEpubCfi))
    ));

    // 3. Multi-highlight idempotent merge & stacking rules.
    let h1_id = Uuid::now_v7().to_string();
    svc.execute(BookCommand::AddHighlight {
        id: h1_id.clone(),
        book_id: epub_id.clone(),
        locator: shared_locator.clone(),
        progression: Some(0.2),
        quote: "Quote".into(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Highlight,
            color: Some("#ffeb3b".into()),
        },
    })
    .await
    .unwrap();

    // Duplicate add with identical locator & appearance returns AlreadyExists and keeps existing h1_id.
    assert!(matches!(
        svc.execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: shared_locator.clone(),
            progression: Some(0.2),
            quote: "Quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3BFF".into()),
            },
        })
        .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::AlreadyExists
        ))
    ));
    assert_eq!(
        query_svc
            .project_book_highlights(epub_book_domain_id.clone())
            .await
            .unwrap()
            .len(),
        1
    );

    let h2_id = Uuid::now_v7().to_string();
    svc.execute(BookCommand::AddHighlight {
        id: h2_id.clone(),
        book_id: epub_id.clone(),
        locator: shared_locator.clone(),
        progression: Some(0.2),
        quote: "Quote".into(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Highlight,
            color: Some("#4caf50".into()),
        },
    })
    .await
    .unwrap();

    let h3_id = Uuid::now_v7().to_string();
    svc.execute(BookCommand::AddHighlight {
        id: h3_id.clone(),
        book_id: epub_id.clone(),
        locator: shared_locator.clone(),
        progression: Some(0.2),
        quote: "Quote".into(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Underline,
            color: Some("#2196f3".into()),
        },
    })
    .await
    .unwrap();

    let h4_id = Uuid::now_v7().to_string();
    svc.execute(BookCommand::AddHighlight {
        id: h4_id.clone(),
        book_id: epub_id.clone(),
        locator: shared_locator.clone(),
        progression: Some(0.2),
        quote: "Quote".into(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::WavyUnderline,
            color: Some("#e91e63".into()),
        },
    })
    .await
    .unwrap();

    let h5_id = Uuid::now_v7().to_string();
    svc.execute(BookCommand::AddHighlight {
        id: h5_id.clone(),
        book_id: epub_id.clone(),
        locator: shared_locator.clone(),
        progression: Some(0.2),
        quote: "Quote".into(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Strikethrough,
            color: None,
        },
    })
    .await
    .unwrap();

    assert!(matches!(
        svc.execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: epub_id.clone(),
            locator: shared_locator.clone(),
            progression: Some(0.2),
            quote: "Quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Strikethrough,
                color: None,
            },
        })
        .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::AlreadyExists
        ))
    ));

    let h6_id = Uuid::now_v7().to_string();
    svc.execute(BookCommand::AddHighlight {
        id: h6_id.clone(),
        book_id: epub_id.clone(),
        locator: shared_locator,
        progression: Some(0.2),
        quote: "Quote".into(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Strikethrough,
            color: Some("#ff000080".into()),
        },
    })
    .await
    .unwrap();

    let h7_id = Uuid::now_v7().to_string();
    svc.execute(BookCommand::AddHighlight {
        id: h7_id.clone(),
        book_id: epub_id.clone(),
        locator: HighlightLocatorDto::Epub {
            spine_index: Some(0),
            href: "OEBPS/ch1.xhtml".into(),
            target: EpubRangeTargetDto {
                cfi: "epubcfi(/6/4[ch1]!/4/2,/1:2,/3:15)".into(),
            },
        },
        progression: Some(0.21),
        quote: "Quote overlap".into(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Highlight,
            color: Some("#ffeb3b".into()),
        },
    })
    .await
    .unwrap();

    // Non-highlight anchor is never returned by project_book_highlights or removable via remove_highlight.
    let listed = query_svc
        .project_book_highlights(epub_book_domain_id.clone())
        .await
        .unwrap();
    assert_eq!(listed.len(), 7);
    assert!(!listed.iter().any(|h| h.id == hidden_anchor_id));
    assert!(matches!(
        svc.execute(BookCommand::RemoveHighlight {
            book_id: epub_id.clone(),
            highlight_id: hidden_anchor_id,
        })
        .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::NotFound
        ))
    ));

    // Appearance change: unchanged fails, non-colliding updates, colliding merges WHILE PRESERVING CALLER highlight_id!
    assert!(matches!(
        svc.execute(BookCommand::RestyleHighlight {
            book_id: epub_id.clone(),
            highlight_id: h2_id.clone(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#4CAF50FF".into()),
            },
        })
        .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::Domain(BookSpanDomainError::AppearanceUnchanged)
        ))
    ));
    svc.execute(BookCommand::RestyleHighlight {
        book_id: epub_id.clone(),
        highlight_id: h2_id.clone(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Highlight,
            color: Some("#9c27b0".into()),
        },
    })
    .await
    .unwrap();

    // Restyle h3_id onto #FFEB3B (colliding with h1_id): h3_id is preserved and h1_id is deleted!
    svc.execute(BookCommand::RestyleHighlight {
        book_id: epub_id.clone(),
        highlight_id: h3_id.clone(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Highlight,
            color: Some("#FFEB3B".into()),
        },
    })
    .await
    .unwrap();

    let after_merge = query_svc
        .project_book_highlights(epub_book_domain_id.clone())
        .await
        .unwrap();
    assert_eq!(after_merge.len(), 6);
    assert!(!after_merge.iter().any(|h| h.id == h1_id));
    let merged_h3 = after_merge.iter().find(|h| h.id == h3_id).unwrap();
    assert_eq!(merged_h3.appearance.style, HighlightStyleDto::Highlight);
    assert_eq!(merged_h3.appearance.color.as_deref(), Some("#FFEB3BFF"));

    // Subsequent restyle on h3_id continues to work because caller's ID was preserved!
    svc.execute(BookCommand::RestyleHighlight {
        book_id: epub_id.clone(),
        highlight_id: h3_id.clone(),
        appearance: HighlightAppearanceDto {
            style: HighlightStyleDto::Underline,
            color: Some("#FFEB3B".into()),
        },
    })
    .await
    .unwrap();

    // Cross-book & archived-book protections.
    assert!(matches!(
        svc.execute(BookCommand::RemoveHighlight {
            book_id: other_id,
            highlight_id: h4_id.clone(),
        })
        .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::NotFound
        ))
    ));
    assert!(
        query_svc
            .project_book_highlights(archived_book_domain_id)
            .await
            .unwrap()
            .is_empty()
    );

    // Removal deletes only the targeted highlight and leaves stacked siblings intact.
    svc.execute(BookCommand::RemoveHighlight {
        book_id: epub_id,
        highlight_id: h4_id,
    })
    .await
    .unwrap();
    let after_delete = query_svc
        .project_book_highlights(epub_book_domain_id)
        .await
        .unwrap();
    assert_eq!(after_delete.len(), 5);
    assert!(after_delete.iter().any(|h| h.id == h2_id));
    assert!(after_delete.iter().any(|h| h.id == h3_id));
    assert!(after_delete.iter().any(|h| h.id == h5_id));
    assert!(after_delete.iter().any(|h| h.id == h6_id));
    assert!(after_delete.iter().any(|h| h.id == h7_id));
}

#[tokio::test]
async fn creation_commands_accept_external_id_and_reject_invalid_ids() {
    let epub_hash = blake3::hash(b"external-id-epub-fixture");
    let epub_hash_hex = epub_hash.to_hex().to_string();

    let store = MockBookFileStore::default();
    store.insert_existing(epub_hash, Some(BookType::EPUB));

    let repo = MockBookRepository::new_empty().await;
    let ctx = LibraryContext::new(
        repo.db(),
        repo.clone(),
        repo.group_repo(),
        repo.tag_repo(),
        Arc::new(BookFileService::new(store)),
    );

    let book_cmd_svc = ctx.book_command_service();
    let book_query_svc = ctx.book_query_service();
    let tag_cmd_svc = ctx.tag_command_service();
    let tag_query_svc = ctx.tag_query_service();

    let custom_book_id = Uuid::now_v7().to_string();
    let custom_book_domain_id = BookId::parse(&custom_book_id).unwrap();
    book_cmd_svc
        .execute(BookCommand::Add {
            id: custom_book_id.clone(),
            title: "External ID Book".into(),
            file_hash: epub_hash_hex.clone(),
            group_id: None,
        })
        .await
        .unwrap();
    let detail: BookDetailDto = book_query_svc
        .project_book_detail(custom_book_domain_id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.metadata.book_id, custom_book_id);

    // Verify BookSummaryDto & ArchivedBookDto flattened JSON contract round-trips cleanly.
    let shelf: Vec<BookSummaryDto> = book_query_svc.project_bookshelf().await.unwrap();
    assert_eq!(shelf.len(), 1);
    let archived_dto = ArchivedBookDto {
        book: shelf[0].clone(),
        archived_at: "2026-12-03T00:00:00Z".into(),
    };
    let encoded_archived = serde_json::to_value(&archived_dto).unwrap();
    assert_eq!(encoded_archived["sync_state"], "local_only");
    assert_eq!(encoded_archived["has_local_file"], true);
    assert_eq!(encoded_archived["archived_at"], "2026-12-03T00:00:00Z");
    let decoded_archived: ArchivedBookDto = serde_json::from_value(encoded_archived).unwrap();
    assert_eq!(decoded_archived, archived_dto);

    let custom_bookmark_id = Uuid::now_v7().to_string();
    book_cmd_svc
        .execute(BookCommand::AddBookmark {
            id: custom_bookmark_id.clone(),
            book_id: custom_book_id.clone(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.25 },
            },
            progression: Some(0.25),
            label: Some("Pinned".into()),
        })
        .await
        .unwrap();
    assert_eq!(
        book_query_svc
            .project_book_bookmarks(custom_book_domain_id.clone())
            .await
            .unwrap()[0]
            .id,
        custom_bookmark_id
    );

    let custom_highlight_id = Uuid::now_v7().to_string();
    let highlight_locator = HighlightLocatorDto::Epub {
        spine_index: Some(0),
        href: "OEBPS/ch1.xhtml".into(),
        target: EpubRangeTargetDto {
            cfi: "epubcfi(/6/4[ch1]!/4/2,/1:0,/3:10)".into(),
        },
    };
    let highlight_appearance = HighlightAppearanceDto {
        style: HighlightStyleDto::Highlight,
        color: Some("#FFEB3B".into()),
    };
    book_cmd_svc
        .execute(BookCommand::AddHighlight {
            id: custom_highlight_id.clone(),
            book_id: custom_book_id.clone(),
            locator: highlight_locator.clone(),
            progression: Some(0.3),
            quote: "Highlighted".into(),
            appearance: highlight_appearance.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        book_query_svc
            .project_book_highlights(custom_book_domain_id)
            .await
            .unwrap()[0]
            .id,
        custom_highlight_id
    );

    let custom_tag_id = Uuid::now_v7().to_string();
    tag_cmd_svc
        .execute(TagCommand::Define {
            id: custom_tag_id.clone(),
            name: "ExternalTag".into(),
            parent_id: None,
            color: "#336699".into(),
            allows_value: false,
            value_regex: None,
        })
        .await
        .unwrap();
    let tree = tag_query_svc.project_tag_tree().await.unwrap();
    assert!(tree.iter().any(|node| node.tag.id == custom_tag_id));

    for invalid_id in ["", "not-a-uuid"] {
        assert!(matches!(
            book_cmd_svc
                .execute(BookCommand::Add {
                    id: invalid_id.into(),
                    title: "Bad Book".into(),
                    file_hash: epub_hash_hex.clone(),
                    group_id: None,
                })
                .await,
            Err(LibraryApplicationError::Book(BookApplicationError::InvalidId))
        ));

        assert!(matches!(
            book_cmd_svc
                .execute(BookCommand::RegisterCloud {
                    id: invalid_id.into(),
                    title: "Bad Cloud Book".into(),
                    file_hash: epub_hash_hex.clone(),
                    book_type: BookType::EPUB,
                    file_size: 128,
                    page_count: None,
                    group_id: None,
                    subtitle: None,
                    authors: Vec::new(),
                    publisher: None,
                    published_date: None,
                    language: None,
                    description: None,
                    identifier: None,
                })
                .await,
            Err(LibraryApplicationError::Book(BookApplicationError::InvalidId))
        ));

        assert!(matches!(
            book_cmd_svc
                .execute(BookCommand::AddBookmark {
                    id: invalid_id.into(),
                    book_id: custom_book_id.clone(),
                    locator: BookmarkLocatorDto::Epub {
                        spine_index: Some(0),
                        href: "OEBPS/ch1.xhtml".into(),
                        target: EpubPointTargetDto::UnitOffset { offset: 0.5 },
                    },
                    progression: None,
                    label: None,
                })
                .await,
            Err(LibraryApplicationError::Bookmark(
                BookmarkApplicationError::Domain(BookmarkDomainError::InvalidId)
            ))
        ));

        assert!(matches!(
            book_cmd_svc
                .execute(BookCommand::AddHighlight {
                    id: invalid_id.into(),
                    book_id: custom_book_id.clone(),
                    locator: highlight_locator.clone(),
                    progression: None,
                    quote: "Quote".into(),
                    appearance: highlight_appearance.clone(),
                })
                .await,
            Err(LibraryApplicationError::Highlight(
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidId)
            ))
        ));

        assert!(matches!(
            tag_cmd_svc
                .execute(TagCommand::Define {
                    id: invalid_id.into(),
                    name: "BadTag".into(),
                    parent_id: None,
                    color: "#112233".into(),
                    allows_value: false,
                    value_regex: None,
                })
                .await,
            Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
                TagDomainError::InvalidId
            )))
        ));
    }

    let self_tag_id = Uuid::now_v7().to_string();
    assert!(matches!(
        tag_cmd_svc
            .execute(TagCommand::Define {
                id: self_tag_id.clone(),
                name: "SelfParent".into(),
                parent_id: Some(self_tag_id),
                color: "#112233".into(),
                allows_value: false,
                value_regex: None,
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidTree
        )))
    ));
}

#[derive(Default, Clone)]
struct MockRecordingSink {
    events: Arc<Mutex<Vec<LibraryInvalidation>>>,
}

impl MockRecordingSink {
    fn take(&self) -> Vec<LibraryInvalidation> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

impl InvalidationSink for MockRecordingSink {
    fn invalidate(&self, invalidation: LibraryInvalidation) {
        self.events.lock().unwrap().push(invalidation);
    }
}

#[tokio::test]
async fn mock_services_enforce_cloud_sync_archival_guard_and_emit_exact_invalidations() {
    let payload = Bytes::from_static(b"%PDF-1.4-cloud-mock");
    let hash = blake3::hash(&payload);
    let hash_hex = hash.to_hex().to_string();

    let store = MockBookFileStore::default();
    let sink = MockRecordingSink::default();
    let repo = MockBookRepository::new_empty().await;
    let book_files = Arc::new(BookFileService::with_invalidation_sink(
        store,
        sink.clone(),
    ));
    let ctx = LibraryContext::with_invalidation_sink(
        repo.db(),
        repo.clone(),
        repo.group_repo(),
        repo.tag_repo(),
        book_files,
        sink.clone(),
    );

    let cloud_id_str = Uuid::now_v7().to_string();
    let cloud_id = BookId::parse(&cloud_id_str).unwrap();
    ctx.book_command_service()
        .execute(BookCommand::RegisterCloud {
            id: cloud_id_str.clone(),
            title: "Cloud Mock PDF".into(),
            file_hash: hash_hex.clone(),
            book_type: BookType::PDF,
            file_size: payload.len() as u64,
            page_count: Some(8),
            group_id: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .unwrap();
    assert_eq!(
        sink.take(),
        vec![LibraryInvalidation::BookAdded {
            book_id: cloud_id.clone(),
            has_tags: false,
        }]
    );

    let tag_id = Uuid::now_v7().to_string();
    ctx.tag_command_service()
        .execute(TagCommand::Define {
            id: tag_id.clone(),
            name: "CloudLabel".into(),
            parent_id: None,
            color: "#abcdef".into(),
            allows_value: true,
            value_regex: None,
        })
        .await
        .unwrap();
    ctx.tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: cloud_id_str.clone(),
            tag_id: tag_id.clone(),
            value: Some("v1".into()),
        })
        .await
        .unwrap();
    assert_eq!(
        ctx.tag_query_service()
            .project_bookshelf_tag_index()
            .await
            .unwrap(),
        vec![BookTagIndexEntryDto {
            book_id: cloud_id_str.clone(),
            tags: vec![BookTagOutput {
                tag_id,
                value: Some("v1".into()),
            }],
        }]
    );
    let _ = sink.take();

    // Archiving & restoring an undownloaded CloudSynced book succeed directly and preserve CloudSynced.
    ctx.book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![cloud_id_str.clone()],
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::Restore {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        sink.take(),
        vec![
            LibraryInvalidation::BooksArchived {
                book_ids: vec![cloud_id.clone()],
            },
            LibraryInvalidation::BookRestored {
                book_id: cloud_id.clone(),
            },
        ]
    );

    // Upload matching book file -> emits BookFileStored while book remains CloudSynced.
    ctx.book_file_service()
        .upload_book_file(hash_hex, payload.len() as u64, Cursor::new(payload.to_vec()))
        .await
        .unwrap();
    assert_eq!(
        sink.take(),
        vec![LibraryInvalidation::BookFileStored { file_hash: hash }]
    );

    ctx.book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![cloud_id_str.clone()],
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::MarkLocalOnly {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::Restore {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::MarkCloudSynced { id: cloud_id_str })
        .await
        .unwrap();

    assert_eq!(
        sink.take(),
        vec![
            LibraryInvalidation::BooksArchived {
                book_ids: vec![cloud_id.clone()],
            },
            LibraryInvalidation::BookSyncStateChanged {
                book_id: cloud_id.clone(),
            },
            LibraryInvalidation::BookRestored {
                book_id: cloud_id.clone(),
            },
            LibraryInvalidation::BookSyncStateChanged { book_id: cloud_id },
        ]
    );
}

#[test]
fn group_and_archived_item_dtos_roundtrip_serde_contracts() {
    let book_summary = BookSummaryDto {
        id: Uuid::now_v7().to_string(),
        title: "Grouped Book".into(),
        file_hash: "a".repeat(64),
        book_type: "EPUB".into(),
        file_size: 2048,
        sync_state: BookSyncState::LocalOnly,
        has_local_file: true,
        group_id: Some(Uuid::now_v7().to_string()),
        created_at: "2026-12-04T00:00:00Z".into(),
        updated_at: "2026-12-04T00:00:00Z".into(),
    };
    let book_item = ArchivedItemDto::Book(ArchivedBookDto {
        book: book_summary.clone(),
        archived_at: "2026-12-04T01:00:00Z".into(),
    });
    let book_json = serde_json::to_value(&book_item).unwrap();
    assert_eq!(book_json["kind"], "book");
    assert_eq!(book_json["group_id"], book_summary.group_id.clone().unwrap());
    assert_eq!(
        serde_json::from_value::<ArchivedItemDto>(book_json).unwrap(),
        book_item
    );

    let preview_id = Uuid::now_v7().to_string();
    let group_item = ArchivedItemDto::Group(ArchivedGroupDto {
        id: Uuid::now_v7().to_string(),
        name: "Archived Shelf".into(),
        parent_id: None,
        created_at: "2026-12-04T00:00:00Z".into(),
        updated_at: "2026-12-04T00:00:00Z".into(),
        archived_at: "2026-12-04T01:00:00Z".into(),
        child_group_count: 3,
        book_count: 7,
        preview_books: vec![ArchivedGroupPreviewBookDto {
            id: preview_id.clone(),
            has_local_file: true,
        }],
    });
    let group_json = serde_json::to_value(&group_item).unwrap();
    assert_eq!(group_json["kind"], "group");
    assert_eq!(group_json["child_group_count"], 3);
    assert_eq!(group_json["book_count"], 7);
    assert_eq!(
        group_json["preview_books"],
        serde_json::json!([{ "id": preview_id, "has_local_file": true }])
    );
    assert_eq!(
        serde_json::from_value::<ArchivedItemDto>(group_json).unwrap(),
        group_item
    );

    let tree_node = GroupTreeNodeOutput {
        group: GroupOutput {
            id: Uuid::now_v7().to_string(),
            name: "Parent".into(),
            parent_id: None,
            created_at: "2026-12-04T00:00:00Z".into(),
            updated_at: "2026-12-04T00:00:00Z".into(),
        },
        children: vec![],
    };
    let tree_json = serde_json::to_value(&tree_node).unwrap();
    assert_eq!(tree_json["name"], "Parent");
    assert_eq!(
        serde_json::from_value::<GroupTreeNodeOutput>(tree_json).unwrap(),
        tree_node
    );
}
