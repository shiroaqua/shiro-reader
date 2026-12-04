use std::collections::HashSet;

use toasty::{Db, Executor, Transaction};
use uuid::Uuid;

use crate::{
    application::library::ports::{
        BookRepository, BookRepositoryError, BookTransaction, BookWriteGuard,
    },
    domain::library::{
        book::{
            entity::{
                Book, BookChange, BookFields, BookMetadata, BookMetadataChange, BookMetadataFields,
                Bookmark, BookmarkChange, BookmarkFields,
            },
            locator::SectionKey,
            value_objects::{BookId, BookmarkId},
        },
        span::{
            entity::{BookSpan, BookSpanChange, BookSpanFields},
            value_objects::BookSpanId,
        },
        tag::entity::{BookTag, BookTagChange, BookTagFields},
    },
    infrastructure::db::{
        models::{
            BookBookmarkRecord, BookMetadataRecord, BookRecord, BookSpanRecord,
            BookSpanSectionRecord, BookTagRecord, book_to_record, bookmark_to_record,
            metadata_to_record, record_to_book, record_to_book_tag, record_to_bookmark,
            record_to_metadata, record_to_span, span_to_record,
        },
        scalars::{DbBookAuthors, DbBookSyncState, DbBookType, DbFileSize, DbPageCount, DbTimestamp},
        sqlite::sqlite_error,
    },
};

#[derive(Clone)]
pub struct SqliteBookRepository {
    db: Db,
}

impl SqliteBookRepository {
    pub fn new(db: Db) -> Self {
        Self { db }
    }
}

impl BookRepository for SqliteBookRepository {
    type Tx<'a> = SqliteBookTransaction<'a>;

    async fn begin_transaction(
        &mut self,
    ) -> Result<SqliteBookTransaction<'_>, BookRepositoryError> {
        let tx = self.db.transaction().await.map_err(map_book_db_error)?;
        Ok(SqliteBookTransaction { tx })
    }
}

pub struct SqliteBookTransaction<'a> {
    tx: Transaction<'a>,
}

impl BookTransaction for SqliteBookTransaction<'_> {
    async fn create_book(&mut self, book: Book) -> Result<(), BookRepositoryError> {
        let _ = book_to_record(book)
            .map_err(BookRepositoryError::Storage)?
            .into_create()
            .exec(&mut self.tx)
            .await
            .map_err(map_book_db_error)?;
        Ok(())
    }

    async fn create_metadata(
        &mut self,
        metadata: BookMetadata,
    ) -> Result<(), BookRepositoryError> {
        let _ = metadata_to_record(metadata)
            .into_create()
            .exec(&mut self.tx)
            .await
            .map_err(map_book_db_error)?;
        Ok(())
    }

    async fn find_by_id(&mut self, id: &BookId) -> Result<Book, BookRepositoryError> {
        find_book_by_id(&mut self.tx, id).await
    }

    async fn find_by_ids(&mut self, ids: &[BookId]) -> Result<Vec<Book>, BookRepositoryError> {
        find_books_by_ids(&mut self.tx, ids).await
    }

    async fn find_metadata_by_book_id(
        &mut self,
        book_id: &BookId,
    ) -> Result<BookMetadata, BookRepositoryError> {
        find_book_metadata_by_id(&mut self.tx, book_id).await
    }

    async fn find_metadata_by_book_ids(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookMetadata>, BookRepositoryError> {
        let records = match book_ids {
            [] => Vec::new(),
            [book_id] => BookMetadataRecord::filter(
                BookMetadataRecord::fields()
                    .book_id()
                    .eq(book_id.as_uuid()),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_book_db_error)?,
            book_ids => BookMetadataRecord::filter(
                BookMetadataRecord::fields()
                    .book_id()
                    .in_list(book_uuid_list(book_ids)),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_book_db_error)?,
        };
        records
            .into_iter()
            .map(record_to_metadata)
            .collect::<Result<Vec<_>, _>>()
            .map_err(BookRepositoryError::Storage)
    }

    async fn find_book_write_guard(
        &mut self,
        id: &BookId,
    ) -> Result<BookWriteGuard, BookRepositoryError> {
        let bf = BookRecord::fields();
        let (raw_hash, DbBookType(book_type), archived_at) =
            BookRecord::filter(bf.id().eq(id.as_uuid()))
                .select((bf.file_hash(), bf.book_type(), bf.archived_at()))
                .first()
                .exec(&mut self.tx)
                .await
                .map_err(map_book_db_error)?
                .ok_or(BookRepositoryError::NotFound)?;
        let file_hash = blake3::Hash::from_hex(&raw_hash).map_err(|_| {
            BookRepositoryError::Storage(anyhow::anyhow!("invalid persisted book file_hash"))
        })?;
        let mf = BookMetadataRecord::fields();
        let page_count = BookMetadataRecord::filter(mf.book_id().eq(id.as_uuid()))
            .select((mf.book_id(), mf.page_count()))
            .first()
            .exec(&mut self.tx)
            .await
            .map_err(map_book_db_error)?
            .and_then(|(_, pc)| pc.map(|v| v.0));
        Ok(BookWriteGuard {
            file_hash,
            book_type,
            page_count,
            is_archived: archived_at.is_some(),
        })
    }

    async fn list_active_titles(&mut self) -> Result<HashSet<String>, BookRepositoryError> {
        Ok(
            BookRecord::filter(BookRecord::fields().archived_at().is_none())
                .select(BookRecord::fields().title())
                .exec(&mut self.tx)
                .await
                .map_err(map_book_db_error)?
                .into_iter()
                .collect(),
        )
    }

    async fn apply_book_change(
        &mut self,
        change: BookChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        if change.is_empty() {
            return Ok(());
        }
        let entity = change.entity();
        let fields = change.fields();
        let mut update =
            BookRecord::filter(BookRecord::fields().id().eq(entity.id().as_uuid())).update();
        if fields.contains(BookFields::TITLE) {
            update.set_title(entity.title().as_str().to_owned());
        }
        if fields.contains(BookFields::BOOK_TYPE) {
            update.set_book_type(DbBookType(entity.book_type()));
        }
        if fields.contains(BookFields::FILE_SIZE) {
            update.set_file_size(
                DbFileSize::try_new(entity.file_size()).map_err(BookRepositoryError::Storage)?,
            );
        }
        if fields.contains(BookFields::SYNC_STATE) {
            update.set_sync_state(DbBookSyncState(entity.sync_state()));
        }
        if fields.contains(BookFields::UPDATED_AT) {
            update.set_updated_at(DbTimestamp(entity.updated_at()));
        }
        if fields.contains(BookFields::ARCHIVED_AT) {
            update.set_archived_at(entity.archived_at().map(DbTimestamp));
        }
        update.exec(&mut self.tx).await.map_err(map_book_db_error)
    }

    async fn apply_metadata_change(
        &mut self,
        change: BookMetadataChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        if change.is_empty() {
            return Ok(());
        }
        let entity = change.entity();
        let fields = change.fields();
        let mut update = BookMetadataRecord::filter(
            BookMetadataRecord::fields()
                .book_id()
                .eq(entity.book_id().as_uuid()),
        )
        .update();
        if fields.contains(BookMetadataFields::SUBTITLE) {
            update.set_subtitle(entity.subtitle().map(|v| v.as_str().to_owned()));
        }
        if fields.contains(BookMetadataFields::AUTHORS) {
            update.set_authors(DbBookAuthors(
                entity
                    .authors()
                    .iter()
                    .map(|author| author.as_str().to_owned())
                    .collect(),
            ));
        }
        if fields.contains(BookMetadataFields::PUBLISHER) {
            update.set_publisher(entity.publisher().map(|v| v.as_str().to_owned()));
        }
        if fields.contains(BookMetadataFields::PUBLISHED_DATE) {
            update.set_published_date(entity.published_date().map(|v| v.to_string()));
        }
        if fields.contains(BookMetadataFields::LANGUAGE) {
            update.set_language(entity.language().map(|v| v.as_str().to_owned()));
        }
        if fields.contains(BookMetadataFields::DESCRIPTION) {
            update.set_description(entity.description().map(|v| v.as_str().to_owned()));
        }
        if fields.contains(BookMetadataFields::IDENTIFIER) {
            update.set_identifier(entity.identifier().map(|v| v.as_str().to_owned()));
        }
        if fields.contains(BookMetadataFields::PAGE_COUNT) {
            update.set_page_count(entity.page_count().map(DbPageCount));
        }
        if fields.contains(BookMetadataFields::UPDATED_AT) {
            update.set_updated_at(DbTimestamp(entity.updated_at()));
        }
        if fields.contains(BookMetadataFields::ARCHIVED_AT) {
            update.set_archived_at(entity.archived_at().map(DbTimestamp));
        }
        update.exec(&mut self.tx).await.map_err(map_book_db_error)
    }

    async fn delete_books(&mut self, books: Vec<Book>) -> Result<(), BookRepositoryError> {
        let ids: Vec<Uuid> = books.into_iter().map(|book| book.id().as_uuid()).collect();
        match ids.as_slice() {
            [] => Ok(()),
            [id] => BookRecord::filter(BookRecord::fields().id().eq(*id))
                .delete()
                .exec(&mut self.tx)
                .await
                .map_err(map_book_db_error),
            _ => BookRecord::filter(BookRecord::fields().id().in_list(ids))
                .delete()
                .exec(&mut self.tx)
                .await
                .map_err(map_book_db_error),
        }
    }

    async fn list_tag_bindings(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookTag>, BookRepositoryError> {
        let records = match book_ids {
            [] => Vec::new(),
            [id] => BookTagRecord::filter(BookTagRecord::fields().book_id().eq(id.as_uuid()))
                .exec(&mut self.tx)
                .await
                .map_err(map_book_db_error)?,
            ids => BookTagRecord::filter(
                BookTagRecord::fields()
                    .book_id()
                    .in_list(book_uuid_list(ids)),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_book_db_error)?,
        };
        Ok(records.into_iter().map(record_to_book_tag).collect())
    }

    async fn apply_tag_binding_change(
        &mut self,
        change: BookTagChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        apply_book_tag_change(&mut self.tx, change)
            .await
            .map_err(map_book_db_error)
    }

    async fn find_bookmark_by_id(
        &mut self,
        id: &BookmarkId,
    ) -> Result<Bookmark, BookRepositoryError> {
        find_bookmark_by_id(&mut self.tx, id).await
    }

    async fn list_bookmarks_by_book_and_section(
        &mut self,
        book_id: &BookId,
        section: &SectionKey,
    ) -> Result<Vec<Bookmark>, BookRepositoryError> {
        list_bookmarks_by_book_and_section(&mut self.tx, book_id, section).await
    }

    async fn create_bookmark(
        &mut self,
        bookmark: Bookmark,
    ) -> Result<(), BookRepositoryError> {
        let _ = bookmark_to_record(bookmark)
            .into_create()
            .exec(&mut self.tx)
            .await
            .map_err(map_bookmark_db_error)?;
        Ok(())
    }

    async fn apply_bookmark_change(
        &mut self,
        change: BookmarkChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        if change.is_empty() {
            return Ok(());
        }
        let entity = change.entity();
        let fields = change.fields();
        let mut update = BookBookmarkRecord::filter(
            BookBookmarkRecord::fields().id().eq(entity.id().as_uuid()),
        )
        .update();
        if fields.contains(BookmarkFields::LABEL) {
            update.set_label(entity.label().map(|label| label.as_str().to_owned()));
        }
        if fields.contains(BookmarkFields::UPDATED_AT) {
            update.set_updated_at(DbTimestamp(entity.updated_at()));
        }
        update
            .exec(&mut self.tx)
            .await
            .map_err(map_bookmark_db_error)
    }

    async fn delete_bookmark(&mut self, id: &BookmarkId) -> Result<(), BookRepositoryError> {
        BookBookmarkRecord::filter(BookBookmarkRecord::fields().id().eq(id.as_uuid()))
            .delete()
            .exec(&mut self.tx)
            .await
            .map_err(map_bookmark_db_error)
    }

    async fn find_span_by_id(
        &mut self,
        id: &BookSpanId,
    ) -> Result<BookSpan, BookRepositoryError> {
        find_span_by_id(&mut self.tx, id).await
    }

    async fn list_spans_by_book_and_section(
        &mut self,
        book_id: &BookId,
        section: &SectionKey,
    ) -> Result<Vec<BookSpan>, BookRepositoryError> {
        list_spans_by_book_and_section(&mut self.tx, book_id, section).await
    }

    async fn create_span(&mut self, span: BookSpan) -> Result<(), BookRepositoryError> {
        let covered_sections = span.locator().covered_section_keys();
        let record = span_to_record(span)
            .into_create()
            .exec(&mut self.tx)
            .await
            .map_err(map_span_db_error)?;
        for section in covered_sections {
            BookSpanSectionRecord {
                span_id: record.id,
                book_id: record.book_id,
                section_key: section.as_key_str().into_owned(),
            }
            .into_create()
            .exec(&mut self.tx)
            .await
            .map_err(map_span_db_error)?;
        }
        Ok(())
    }

    async fn apply_span_change(
        &mut self,
        change: BookSpanChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        if change.is_empty() {
            return Ok(());
        }
        let entity = change.entity();
        let fields = change.fields();
        let mut update =
            BookSpanRecord::filter(BookSpanRecord::fields().id().eq(entity.id().as_uuid()))
                .update();
        if fields.contains(BookSpanFields::APPEARANCE) {
            let (style, color) = match entity.appearance() {
                Some(appearance) => (
                    Some(appearance.style().as_str().to_owned()),
                    appearance.color().map(|color| color.as_str().to_owned()),
                ),
                None => (None, None),
            };
            update.set_style(style);
            update.set_color(color);
        }
        if fields.contains(BookSpanFields::UPDATED_AT) {
            update.set_updated_at(DbTimestamp(entity.updated_at()));
        }
        update.exec(&mut self.tx).await.map_err(map_span_db_error)
    }

    async fn delete_span(&mut self, id: &BookSpanId) -> Result<(), BookRepositoryError> {
        BookSpanRecord::filter(BookSpanRecord::fields().id().eq(id.as_uuid()))
            .delete()
            .exec(&mut self.tx)
            .await
            .map_err(map_span_db_error)
    }

    async fn commit(self) -> Result<(), BookRepositoryError> {
        self.tx.commit().await.map_err(map_book_db_error)
    }
}

pub(crate) async fn apply_book_tag_change(
    executor: &mut impl Executor,
    change: BookTagChange<'_>,
) -> toasty::Result<()> {
    if change.is_empty() {
        return Ok(());
    }
    let entity = change.entity();
    let fields = change.fields();
    let filter = BookTagRecord::fields()
        .tag_id()
        .eq(entity.tag_id().as_uuid())
        .and(
            BookTagRecord::fields()
                .book_id()
                .eq(entity.book_id().as_uuid()),
        );
    let mut update = BookTagRecord::filter(filter).update();
    if fields.contains(BookTagFields::VALUE) {
        update.set_value(entity.value().map(str::to_owned));
    }
    if fields.contains(BookTagFields::UPDATED_AT) {
        update.set_updated_at(DbTimestamp(entity.updated_at()));
    }
    if fields.contains(BookTagFields::ARCHIVED_AT) {
        update.set_archived_at(entity.archived_at().map(DbTimestamp));
    }
    update.exec(executor).await
}

async fn find_book_by_id(
    executor: &mut impl Executor,
    id: &BookId,
) -> Result<Book, BookRepositoryError> {
    let record = BookRecord::get_by_id(executor, id.as_uuid())
        .await
        .map_err(map_book_db_error)?;
    record_to_book(record).map_err(BookRepositoryError::Storage)
}

async fn find_book_metadata_by_id(
    executor: &mut impl Executor,
    book_id: &BookId,
) -> Result<BookMetadata, BookRepositoryError> {
    let record = BookMetadataRecord::get_by_book_id(executor, book_id.as_uuid())
        .await
        .map_err(map_book_db_error)?;
    record_to_metadata(record).map_err(BookRepositoryError::Storage)
}

async fn find_books_by_ids(
    executor: &mut impl Executor,
    ids: &[BookId],
) -> Result<Vec<Book>, BookRepositoryError> {
    let records = match ids {
        [] => Vec::new(),
        [id] => BookRecord::filter(BookRecord::fields().id().eq(id.as_uuid()))
            .exec(executor)
            .await
            .map_err(map_book_db_error)?,
        ids => BookRecord::filter(BookRecord::fields().id().in_list(book_uuid_list(ids)))
            .exec(executor)
            .await
            .map_err(map_book_db_error)?,
    };
    records
        .into_iter()
        .map(record_to_book)
        .collect::<Result<Vec<_>, _>>()
        .map_err(BookRepositoryError::Storage)
}

fn book_uuid_list(ids: &[BookId]) -> Vec<Uuid> {
    ids.iter().map(BookId::as_uuid).collect()
}

fn map_book_db_error(error: toasty::Error) -> BookRepositoryError {
    if error.is_record_not_found() {
        return BookRepositoryError::NotFound;
    }
    if let Some(rusqlite::Error::SqliteFailure(code, message)) = sqlite_error(&error)
        && code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
        && message
            .as_deref()
            .is_some_and(|msg| msg.contains("books.title"))
    {
        return BookRepositoryError::TitleConflict;
    }
    BookRepositoryError::Storage(error.into())
}

async fn find_bookmark_by_id(
    executor: &mut impl Executor,
    id: &BookmarkId,
) -> Result<Bookmark, BookRepositoryError> {
    let record = BookBookmarkRecord::get_by_id(executor, id.as_uuid())
        .await
        .map_err(map_bookmark_db_error)?;
    record_to_bookmark(record).map_err(BookRepositoryError::Storage)
}

async fn list_bookmarks_by_book_and_section(
    executor: &mut impl Executor,
    book_id: &BookId,
    section: &SectionKey,
) -> Result<Vec<Bookmark>, BookRepositoryError> {
    let records = BookBookmarkRecord::filter(
        BookBookmarkRecord::fields()
            .book_id()
            .eq(book_id.as_uuid())
            .and(
                BookBookmarkRecord::fields()
                    .section_key()
                    .eq(section.as_key_str().into_owned()),
            ),
    )
    .exec(executor)
    .await
    .map_err(map_bookmark_db_error)?;
    records
        .into_iter()
        .map(record_to_bookmark)
        .collect::<Result<Vec<_>, _>>()
        .map_err(BookRepositoryError::Storage)
}

fn map_bookmark_db_error(error: toasty::Error) -> BookRepositoryError {
    if error.is_record_not_found() {
        return BookRepositoryError::BookmarkNotFound;
    }
    if let Some(rusqlite::Error::SqliteFailure(code, _)) = sqlite_error(&error) {
        if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY {
            return BookRepositoryError::NotFound;
        }
        if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE {
            return BookRepositoryError::BookmarkAlreadyExists;
        }
    }
    BookRepositoryError::Storage(error.into())
}

async fn find_span_by_id(
    executor: &mut impl Executor,
    id: &BookSpanId,
) -> Result<BookSpan, BookRepositoryError> {
    let record = BookSpanRecord::get_by_id(executor, id.as_uuid())
        .await
        .map_err(map_span_db_error)?;
    record_to_span(record).map_err(BookRepositoryError::Storage)
}

async fn list_spans_by_book_and_section(
    executor: &mut impl Executor,
    book_id: &BookId,
    section: &SectionKey,
) -> Result<Vec<BookSpan>, BookRepositoryError> {
    let section_records = BookSpanSectionRecord::filter(
        BookSpanSectionRecord::fields()
            .book_id()
            .eq(book_id.as_uuid())
            .and(
                BookSpanSectionRecord::fields()
                    .section_key()
                    .eq(section.as_key_str().into_owned()),
            ),
    )
    .exec(executor)
    .await
    .map_err(map_span_db_error)?;

    let span_ids: Vec<Uuid> = section_records.into_iter().map(|r| r.span_id).collect();
    let span_records = match span_ids.as_slice() {
        [] => Vec::new(),
        [id] => BookSpanRecord::filter(BookSpanRecord::fields().id().eq(*id))
            .exec(executor)
            .await
            .map_err(map_span_db_error)?,
        ids => BookSpanRecord::filter(BookSpanRecord::fields().id().in_list(ids.to_vec()))
            .exec(executor)
            .await
            .map_err(map_span_db_error)?,
    };

    span_records
        .into_iter()
        .map(record_to_span)
        .collect::<Result<Vec<_>, _>>()
        .map_err(BookRepositoryError::Storage)
}

fn map_span_db_error(error: toasty::Error) -> BookRepositoryError {
    if error.is_record_not_found() {
        return BookRepositoryError::SpanNotFound;
    }
    if let Some(rusqlite::Error::SqliteFailure(code, _)) = sqlite_error(&error)
        && code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
    {
        return BookRepositoryError::NotFound;
    }
    BookRepositoryError::Storage(error.into())
}
