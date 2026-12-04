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
        group::value_objects::{GroupId, GroupStatus},
        span::{
            entity::{BookSpan, BookSpanChange, BookSpanFields},
            value_objects::BookSpanId,
        },
        tag::entity::{BookTag, BookTagChange, BookTagFields},
    },
    infrastructure::db::{
        models::{
            BookBookmarkRecord, BookGroupRecord, BookMetadataRecord, BookRecord, BookSpanRecord,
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
            .map_err(map_book_group_write_db_error)?;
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
        find_metadata_by_book_ids_exec(&mut self.tx, book_ids, map_book_db_error, BookRepositoryError::Storage).await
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

    async fn list_active_titles_in_group(
        &mut self,
        group_id: Option<&GroupId>,
    ) -> Result<HashSet<String>, BookRepositoryError> {
        list_active_titles_in_group_exec(&mut self.tx, group_id)
            .await
            .map_err(map_book_db_error)
    }

    async fn group_status(
        &mut self,
        id: &GroupId,
    ) -> Result<Option<GroupStatus>, BookRepositoryError> {
        group_status_exec(&mut self.tx, id)
            .await
            .map_err(map_book_db_error)
    }

    async fn apply_book_change(
        &mut self,
        change: BookChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        apply_book_change_exec(
            &mut self.tx,
            change,
            map_book_group_write_db_error,
            BookRepositoryError::Storage,
        )
        .await
    }

    async fn apply_metadata_change(
        &mut self,
        change: BookMetadataChange<'_>,
    ) -> Result<(), BookRepositoryError> {
        apply_book_metadata_change_exec(&mut self.tx, change)
            .await
            .map_err(map_book_db_error)
    }

    async fn delete_books(&mut self, books: Vec<Book>) -> Result<(), BookRepositoryError> {
        delete_books_exec(&mut self.tx, books)
            .await
            .map_err(map_book_db_error)
    }

    async fn list_tag_bindings(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookTag>, BookRepositoryError> {
        list_tag_bindings_exec(&mut self.tx, book_ids)
            .await
            .map_err(map_book_db_error)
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

pub(in crate::infrastructure::repositories) async fn group_status_exec(
    executor: &mut impl Executor,
    id: &GroupId,
) -> toasty::Result<Option<GroupStatus>> {
    let gf = BookGroupRecord::fields();
    let row: Option<(Uuid, Option<DbTimestamp>, Option<Uuid>)> =
        BookGroupRecord::filter(gf.id().eq(id.as_uuid()))
            .select((gf.id(), gf.archived_at(), gf.archived_root_group_id()))
            .first()
            .exec(executor)
            .await?;
    Ok(row.map(|(_, archived_at, archived_root_group_id)| match archived_at {
        Some(DbTimestamp(ts)) => GroupStatus::Archived {
            archived_at: ts,
            archived_root_group_id: archived_root_group_id.map(GroupId::from_uuid),
        },
        None => GroupStatus::Active,
    }))
}

pub(in crate::infrastructure::repositories) async fn list_active_titles_in_group_exec(
    executor: &mut impl Executor,
    group_id: Option<&GroupId>,
) -> toasty::Result<HashSet<String>> {
    let bf = BookRecord::fields();
    let filter = match group_id {
        None => bf.archived_at().is_none().and(bf.group_id().is_none()),
        Some(gid) => bf.archived_at().is_none().and(bf.group_id().eq(gid.as_uuid())),
    };
    let rows = BookRecord::filter(filter)
        .select(bf.title())
        .exec(executor)
        .await?;
    Ok(rows.into_iter().collect())
}

pub(in crate::infrastructure::repositories) async fn apply_book_change_exec<E>(
    executor: &mut impl Executor,
    change: BookChange<'_>,
    map_db: fn(toasty::Error) -> E,
    map_other: fn(anyhow::Error) -> E,
) -> Result<(), E> {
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
        update.set_file_size(DbFileSize::try_new(entity.file_size()).map_err(map_other)?);
    }
    if fields.contains(BookFields::SYNC_STATE) {
        update.set_sync_state(DbBookSyncState(entity.sync_state()));
    }
    if fields.contains(BookFields::GROUP_ID) {
        update.set_group_id(entity.group_id().map(GroupId::as_uuid));
    }
    if fields.contains(BookFields::UPDATED_AT) {
        update.set_updated_at(DbTimestamp(entity.updated_at()));
    }
    if fields.contains(BookFields::ARCHIVED_AT) {
        update.set_archived_at(entity.archived_at().map(DbTimestamp));
    }
    if fields.contains(BookFields::ARCHIVED_ROOT_GROUP_ID) {
        update.set_archived_root_group_id(entity.archived_root_group_id().map(GroupId::as_uuid));
    }
    update.exec(executor).await.map_err(map_db)
}

pub(in crate::infrastructure::repositories) async fn apply_book_metadata_change_exec(
    executor: &mut impl Executor,
    change: BookMetadataChange<'_>,
) -> toasty::Result<()> {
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
    update.exec(executor).await
}

pub(in crate::infrastructure::repositories) async fn delete_books_exec(
    executor: &mut impl Executor,
    books: Vec<Book>,
) -> toasty::Result<()> {
    let ids: Vec<Uuid> = books.into_iter().map(|book| book.id().as_uuid()).collect();
    match ids.as_slice() {
        [] => Ok(()),
        [id] => BookRecord::filter(BookRecord::fields().id().eq(*id))
            .delete()
            .exec(executor)
            .await,
        _ => BookRecord::filter(BookRecord::fields().id().in_list(ids))
            .delete()
            .exec(executor)
            .await,
    }
}

pub(in crate::infrastructure::repositories) async fn find_metadata_by_book_ids_exec<E>(
    executor: &mut impl Executor,
    book_ids: &[BookId],
    map_db: fn(toasty::Error) -> E,
    map_other: fn(anyhow::Error) -> E,
) -> Result<Vec<BookMetadata>, E> {
    let records = match book_ids {
        [] => Vec::new(),
        [book_id] => BookMetadataRecord::filter(
            BookMetadataRecord::fields()
                .book_id()
                .eq(book_id.as_uuid()),
        )
        .exec(executor)
        .await
        .map_err(map_db)?,
        book_ids => BookMetadataRecord::filter(
            BookMetadataRecord::fields()
                .book_id()
                .in_list(book_uuid_list(book_ids)),
        )
        .exec(executor)
        .await
        .map_err(map_db)?,
    };
    records
        .into_iter()
        .map(record_to_metadata)
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_other)
}

pub(in crate::infrastructure::repositories) async fn list_tag_bindings_exec(
    executor: &mut impl Executor,
    book_ids: &[BookId],
) -> toasty::Result<Vec<BookTag>> {
    let records = match book_ids {
        [] => Vec::new(),
        [id] => BookTagRecord::filter(BookTagRecord::fields().book_id().eq(id.as_uuid()))
            .exec(executor)
            .await?,
        ids => BookTagRecord::filter(
            BookTagRecord::fields()
                .book_id()
                .in_list(book_uuid_list(ids)),
        )
        .exec(executor)
        .await?,
    };
    Ok(records.into_iter().map(record_to_book_tag).collect())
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

fn map_book_group_write_db_error(error: toasty::Error) -> BookRepositoryError {
    if let Some(rusqlite::Error::SqliteFailure(code, _)) = sqlite_error(&error)
        && code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
    {
        return BookRepositoryError::GroupNotFound;
    }
    map_book_db_error(error)
}

fn map_book_db_error(error: toasty::Error) -> BookRepositoryError {
    if error.is_record_not_found() {
        return BookRepositoryError::NotFound;
    }
    if let Some(rusqlite::Error::SqliteFailure(code, message)) = sqlite_error(&error) {
        match (code.extended_code, message.as_deref()) {
            (rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE, Some(msg))
                if msg.contains("books.title") =>
            {
                return BookRepositoryError::TitleConflict;
            }
            _ => {}
        }
    }
    BookRepositoryError::Storage(error.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::library::book::value_objects::{BookHash, BookSyncState, BookTitle, BookType},
        infrastructure::db::pool::connect_library,
    };

    #[tokio::test]
    async fn foreign_key_mapping_distinguishes_book_group_write_from_metadata_fk() {
        let dir = tempfile::tempdir().unwrap();
        let db = connect_library(&dir.path().join("library.db")).await.unwrap();
        let mut repo = SqliteBookRepository::new(db);

        // create_book referencing a nonexistent group_id -> GroupNotFound.
        let missing_group = GroupId::from_uuid(Uuid::now_v7());
        let book = Book::new(
            BookId::from_uuid(Uuid::now_v7()),
            BookTitle::parse("Missing Group Book").unwrap(),
            BookHash::new(blake3::hash(b"missing-group-book")),
            BookType::EPUB,
            128,
            BookSyncState::LocalOnly,
            Some(missing_group),
        );
        {
            let mut tx = repo.begin_transaction().await.unwrap();
            let err = tx.create_book(book).await.unwrap_err();
            assert!(matches!(err, BookRepositoryError::GroupNotFound));
        }

        // create_metadata referencing a nonexistent book_id -> Storage, not GroupNotFound.
        let missing_book_id = BookId::from_uuid(Uuid::now_v7());
        let metadata = BookMetadata::empty(missing_book_id);
        {
            let mut tx = repo.begin_transaction().await.unwrap();
            let err = tx.create_metadata(metadata).await.unwrap_err();
            assert!(matches!(err, BookRepositoryError::Storage(_)));
        }
    }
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
