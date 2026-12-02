use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use blake3::Hash;
use uuid::Uuid;

use crate::{
    application::library::{
        book::{
            commands::{
                AddBookCommand, AddBookmarkCommand, AddHighlightCommand, ArchiveBookCommand,
                ArchiveBooksCommand, ChangeBookmarkLabelCommand, ClearBookmarkLabelCommand,
                EditBookMetadataCommand, PurgeArchivedBooksCommand, RemoveBookmarkCommand,
                RemoveHighlightCommand, RenameBookCommand, RestoreBookCommand,
                RestyleHighlightCommand,
            },
            dto::{
                AddBookOutput, ArchivedBookOutput, BookFileDescriptor, BookMetadataOutput,
                BookNavigationOutput, BookmarkOutput, GetBookOutput, HighlightAppearanceDto,
                HighlightOutput, HighlightStyleDto,
            },
            errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
            file::{errors::BookFileApplicationError, service::BookFileService},
            queries::{
                GetBookCoverQuery, GetBookFileDescriptorQuery, GetBookMetadataQuery,
                GetBookNavigationQuery, GetBookmarkQuery, GetBooksQuery, GetHighlightQuery,
                ListBookmarksQuery, ListHighlightsQuery, OpenBookFileRangeQuery,
            },
        },
        errors::LibraryApplicationError,
        ports::{
            BookFileMetadata, BookFileStore, BookRepository, BookTransaction, CoverByteStream,
            OpenedBookFile,
        },
    },
    domain::library::{
        book::{
            entity::{Book, BookMetadata, Bookmark},
            errors::{BookDomainError, BookMetadataDomainError, BookmarkDomainError},
            locator::{BookAnchor, BookProgression, EpubResourcePath, SectionKey},
            value_objects::{
                BookAuthor, BookDescription, BookHash, BookId, BookIdentifier, BookLanguage,
                BookPublishedDate, BookPublisher, BookStatus, BookSubtitle, BookTitle, BookType,
                BookmarkId, BookmarkLabel,
            },
        },
        span::{
            entity::BookSpan,
            errors::BookSpanDomainError,
            value_objects::{BookSpanId, SpanQuote},
        },
        tag::value_objects::BookTagStatus,
    },
    infrastructure::db::{
        models::{
            BookBookmarkRecord, BookMetadataRecord, BookRecord, BookSpanRecord,
            BookSpanSectionRecord,
        },
        scalars::{
            DbBookAuthors, DbBookmarkLocator, DbHighlightLocator, DbTimestamp,
        },
    },
};

pub struct BookCommandService<R, F> {
    repository: R,
    bookfile: Arc<BookFileService<F>>,
}

impl<R: Clone, F> Clone for BookCommandService<R, F> {
    fn clone(&self) -> Self {
        Self {
            repository: self.repository.clone(),
            bookfile: Arc::clone(&self.bookfile),
        }
    }
}

impl<R, F> BookCommandService<R, F> {
    pub fn new(repository: R, bookfile: Arc<BookFileService<F>>) -> Self {
        Self {
            repository,
            bookfile,
        }
    }
}

fn available_restore_title(
    occupied: &HashSet<String>,
    original: &BookTitle,
) -> Result<BookTitle, LibraryApplicationError> {
    let original_title: &String = original.as_ref();
    if !occupied.contains(original_title) {
        return Ok(original.clone());
    }
    for suffix in 1..=1024 {
        let candidate = format!("{original_title} ({suffix})");
        if !occupied.contains(&candidate) {
            return Ok(BookTitle::parse(candidate)?);
        }
    }
    Err(BookApplicationError::TitleConflict.into())
}

fn parse_optional_metadata<T>(
    value: String,
    parse: impl FnOnce(String) -> Result<T, BookMetadataDomainError>,
) -> Result<Option<T>, BookMetadataDomainError> {
    if value.is_empty() {
        Ok(None)
    } else {
        parse(value).map(Some)
    }
}

impl<R, F> BookCommandService<R, F>
where
    R: BookRepository,
    F: BookFileStore,
{
    pub async fn add_book(
        &mut self,
        command: AddBookCommand,
    ) -> Result<AddBookOutput, LibraryApplicationError> {
        let id = BookId::parse(command.id)?;
        let title = BookTitle::parse(command.title)?;
        let hash = self.bookfile.parse_existing_hash(&command.file_hash)?;
        let file_metadata = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::Unsupported)?;
        let book_type = file_metadata.book_type();
        let book = Book::new(id, title, BookHash::new(hash));
        let metadata = BookMetadata::new(
            book.id().clone(),
            file_metadata.subtitle().await,
            file_metadata.authors().await,
            file_metadata.publisher().await,
            file_metadata.published_date().await,
            file_metadata.language().await,
            file_metadata.description().await,
            file_metadata.identifier().await,
        );
        let mut tx = self.repository.begin_transaction().await?;
        let book = tx.create_book(book).await?;
        let _ = tx.create_metadata(metadata).await?;
        tx.commit().await?;

        Ok((book, book_type).into())
    }

    pub async fn archive_book(
        &mut self,
        command: ArchiveBookCommand,
    ) -> Result<(), LibraryApplicationError> {
        self.archive_books(ArchiveBooksCommand {
            ids: vec![command.id],
        })
        .await
    }

    pub async fn archive_books(
        &mut self,
        command: ArchiveBooksCommand,
    ) -> Result<(), LibraryApplicationError> {
        let ids = command
            .ids
            .iter()
            .map(BookId::parse)
            .collect::<Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Ok(());
        }

        let mut tx = self.repository.begin_transaction().await?;
        let mut books = tx
            .find_by_ids(&ids)
            .await?
            .into_iter()
            .map(|book| (book.id().clone(), book))
            .collect::<HashMap<_, _>>();
        for id in &ids {
            if !books.contains_key(id) {
                return Err(BookApplicationError::NotFound.into());
            }
        }
        for id in &ids {
            let change = books
                .get_mut(id)
                .expect("book existence checked")
                .archive()?;
            tx.apply_book_change(change).await?;
        }
        for mut metadata in tx.find_metadata_by_book_ids(&ids).await? {
            let change = metadata.archive()?;
            tx.apply_metadata_change(change).await?;
        }
        for mut binding in tx.list_tag_bindings(&ids).await? {
            let change = binding.archive()?;
            tx.apply_tag_binding_change(change).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn restore_book(
        &mut self,
        command: RestoreBookCommand,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(command.id)?;
        let mut tx = self.repository.begin_transaction().await?;
        let mut book = tx.find_by_id(&id).await?;
        if book.status() == BookStatus::Active {
            return Err(BookDomainError::NotArchived.into());
        }
        let occupied = tx.list_active_titles().await?;
        let restored_title = available_restore_title(&occupied, book.title())?;
        let change = book.restore(restored_title)?;
        tx.apply_book_change(change).await?;
        let mut metadata = tx.find_metadata_by_book_id(&id).await?;
        let change = metadata.restore()?;
        tx.apply_metadata_change(change).await?;
        for mut binding in tx.list_tag_bindings(std::slice::from_ref(&id)).await? {
            if binding.status() != BookTagStatus::Active {
                let change = binding.restore()?;
                tx.apply_tag_binding_change(change).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn purge_archived_books(
        &mut self,
        command: PurgeArchivedBooksCommand,
    ) -> Result<(), LibraryApplicationError> {
        let ids = command
            .ids
            .iter()
            .map(BookId::parse)
            .collect::<Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Ok(());
        }

        let mut tx = self.repository.begin_transaction().await?;
        let books = tx.find_by_ids(&ids).await?;
        if books.len() != ids.len() {
            return Err(BookApplicationError::NotFound.into());
        }
        if books.iter().any(|book| book.status() == BookStatus::Active) {
            return Err(BookApplicationError::NotFound.into());
        }
        tx.delete_books(books).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn rename_book(
        &mut self,
        command: RenameBookCommand,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(command.id)?;
        let new_title = BookTitle::parse(command.title)?;
        let mut tx = self.repository.begin_transaction().await?;
        let mut book = tx.find_by_id(&id).await?;
        let change = book.rename(new_title)?;
        tx.apply_book_change(change).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn edit_book_metadata(
        &mut self,
        command: EditBookMetadataCommand,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(command.id)?;
        let subtitle = parse_optional_metadata(command.subtitle, BookSubtitle::parse)?;
        let authors = if command.authors.is_empty() {
            Vec::new()
        } else {
            BookAuthor::parse_list(command.authors)?
        };
        let publisher = parse_optional_metadata(command.publisher, BookPublisher::parse)?;
        let published_date =
            parse_optional_metadata(command.published_date, BookPublishedDate::parse)?;
        let language = parse_optional_metadata(command.language, BookLanguage::parse)?;
        let description = parse_optional_metadata(command.description, BookDescription::parse)?;
        let identifier = parse_optional_metadata(command.identifier, BookIdentifier::parse)?;

        let mut tx = self.repository.begin_transaction().await?;
        let mut metadata = tx.find_metadata_by_book_id(&id).await?;
        if let Some(change) = metadata.edit(
            subtitle,
            authors,
            publisher,
            published_date,
            language,
            description,
            identifier,
        )? {
            tx.apply_metadata_change(change).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn add_bookmark(
        &mut self,
        command: AddBookmarkCommand,
    ) -> Result<BookmarkOutput, LibraryApplicationError> {
        let id = BookmarkId::parse(command.id)?;
        let book_id = BookId::parse(command.book_id)?;
        let locator = command.locator.try_into_domain()?;
        let progression = command.progression.map(BookProgression::new).transpose()?;
        let label = command.label.map(BookmarkLabel::parse).transpose()?;

        let mut tx = self.repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(&book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }

        let file_meta = self
            .bookfile
            .get_book_file_metadata(&guard.file_hash)
            .ok_or(BookFileApplicationError::Unsupported)?;
        if locator.book_type() != file_meta.book_type() {
            return Err(BookApplicationError::LocatorFormatMismatch.into());
        }
        if let BookAnchor::Pdf(pdf) = &locator
            && file_meta
                .page_count()
                .await
                .is_some_and(|count| pdf.page_index >= count)
        {
            return Err(BookApplicationError::InvalidPdfDestination.into());
        }

        let existing = tx
            .list_bookmarks_by_book_and_section(&book_id, &locator.section_key())
            .await?;
        if existing.iter().any(|item| item.locator() == &locator) {
            return Err(BookmarkApplicationError::AlreadyExists.into());
        }

        let bookmark = Bookmark::new(id, book_id, locator, progression, label)?;
        let created = tx.create_bookmark(bookmark).await?;
        tx.commit().await?;
        Ok(created.into())
    }

    pub async fn change_bookmark_label(
        &mut self,
        command: ChangeBookmarkLabelCommand,
    ) -> Result<BookmarkOutput, LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let bookmark_id = BookmarkId::parse(command.bookmark_id)?;
        let label = BookmarkLabel::parse(command.label)?;
        self.mutate_bookmark_label(&book_id, &bookmark_id, Some(label))
            .await
    }

    pub async fn clear_bookmark_label(
        &mut self,
        command: ClearBookmarkLabelCommand,
    ) -> Result<BookmarkOutput, LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let bookmark_id = BookmarkId::parse(command.bookmark_id)?;
        self.mutate_bookmark_label(&book_id, &bookmark_id, None)
            .await
    }

    pub async fn remove_bookmark(
        &mut self,
        command: RemoveBookmarkCommand,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let bookmark_id = BookmarkId::parse(command.bookmark_id)?;

        let mut tx = self.repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(&book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }

        let bookmark = tx.find_bookmark_by_id(&bookmark_id).await?;
        if bookmark.book_id() != &book_id {
            return Err(BookmarkApplicationError::NotFound.into());
        }
        tx.delete_bookmark(&bookmark_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn mutate_bookmark_label(
        &mut self,
        book_id: &BookId,
        bookmark_id: &BookmarkId,
        label: Option<BookmarkLabel>,
    ) -> Result<BookmarkOutput, LibraryApplicationError> {
        let mut tx = self.repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }

        let mut bookmark = tx.find_bookmark_by_id(bookmark_id).await?;
        if bookmark.book_id() != book_id {
            return Err(BookmarkApplicationError::NotFound.into());
        }
        let change = bookmark.set_label(label)?;
        tx.apply_bookmark_change(change).await?;
        tx.commit().await?;
        Ok(bookmark.into())
    }

    pub async fn add_highlight(
        &mut self,
        command: AddHighlightCommand,
    ) -> Result<HighlightOutput, LibraryApplicationError> {
        let id = BookSpanId::parse(command.id)?;
        let book_id = BookId::parse(command.book_id)?;
        let locator = command.locator.try_into_domain()?;
        let progression = command.progression.map(BookProgression::new).transpose()?;
        let quote = SpanQuote::parse(command.quote)?;
        let appearance = command.appearance.try_into_domain()?;

        let mut tx = self.repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(&book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }

        let file_meta = self
            .bookfile
            .get_book_file_metadata(&guard.file_hash)
            .ok_or(BookFileApplicationError::Unsupported)?;
        if locator.book_type() != file_meta.book_type() {
            return Err(BookApplicationError::LocatorFormatMismatch.into());
        }
        if let BookAnchor::Pdf(pdf) = &locator
            && let Some(count) = file_meta.page_count().await
            && (pdf.page_index >= count
                || pdf
                    .target
                    .extra_pages()
                    .iter()
                    .any(|extra| extra.page_index() >= count))
        {
            return Err(BookApplicationError::InvalidPdfSelection.into());
        }

        let existing = tx
            .list_spans_by_book_and_section(&book_id, &locator.section_key())
            .await?;
        if let Some(matched) = existing
            .into_iter()
            .find(|span| span.locator() == &locator && span.appearance() == Some(&appearance))
        {
            tx.commit().await?;
            return Ok(
                HighlightOutput::try_from_span(matched).expect("matched highlight has appearance")
            );
        }

        let span = BookSpan::new_highlight(id, book_id, locator, progression, quote, appearance)?;
        let created = tx.create_span(span).await?;
        tx.commit().await?;
        Ok(HighlightOutput::try_from_span(created).expect("created highlight has appearance"))
    }

    pub async fn restyle_highlight(
        &mut self,
        command: RestyleHighlightCommand,
    ) -> Result<HighlightOutput, LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let span_id = BookSpanId::parse(command.highlight_id)?;
        let new_appearance = command.appearance.try_into_domain()?;

        let mut tx = self.repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(&book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }

        let mut span = tx.find_span_by_id(&span_id).await?;
        if span.book_id() != &book_id || !span.is_highlight() {
            return Err(HighlightApplicationError::NotFound.into());
        }

        if span.appearance() == Some(&new_appearance) {
            return Err(BookSpanDomainError::AppearanceUnchanged.into());
        }
        let existing = tx
            .list_spans_by_book_and_section(&book_id, &span.locator().section_key())
            .await?;
        if let Some(target) = existing.into_iter().find(|other| {
            other.id() != span.id()
                && other.locator() == span.locator()
                && other.appearance() == Some(&new_appearance)
        }) {
            tx.delete_span(span.id()).await?;
            tx.commit().await?;
            return Ok(
                HighlightOutput::try_from_span(target).expect("matched highlight has appearance")
            );
        }

        let change = span.restyle(new_appearance)?;
        tx.apply_span_change(change).await?;
        tx.commit().await?;
        Ok(HighlightOutput::try_from_span(span).expect("updated highlight has appearance"))
    }

    pub async fn remove_highlight(
        &mut self,
        command: RemoveHighlightCommand,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let span_id = BookSpanId::parse(command.highlight_id)?;

        let mut tx = self.repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(&book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }

        let span = tx.find_span_by_id(&span_id).await?;
        if span.book_id() != &book_id || !span.is_highlight() {
            return Err(HighlightApplicationError::NotFound.into());
        }

        tx.delete_span(span.id()).await?;
        tx.commit().await?;
        Ok(())
    }
}

pub struct BookQueryService<F> {
    db: toasty::Db,
    bookfile: Arc<BookFileService<F>>,
}

impl<F> Clone for BookQueryService<F> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            bookfile: Arc::clone(&self.bookfile),
        }
    }
}

impl<F> BookQueryService<F> {
    pub fn new(db: toasty::Db, bookfile: Arc<BookFileService<F>>) -> Self {
        Self { db, bookfile }
    }
}

impl<F> BookQueryService<F>
where
    F: BookFileStore,
{
    pub async fn list_books(
        &self,
        query: GetBooksQuery,
    ) -> Result<Vec<GetBookOutput>, LibraryApplicationError> {
        let ids = query
            .ids
            .iter()
            .map(|raw| parse_book_uuid(raw))
            .collect::<Result<Vec<_>, _>>()?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let filter = match ids.as_slice() {
            [] => bf.archived_at().is_none(),
            [uid] => bf.id().eq(*uid).and(bf.archived_at().is_none()),
            uids => bf
                .id()
                .in_list(uids.to_vec())
                .and(bf.archived_at().is_none()),
        };
        let rows = BookRecord::filter(filter)
            .select((
                bf.id(),
                bf.title(),
                bf.file_hash(),
                bf.created_at(),
                bf.updated_at(),
            ))
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?;

        rows.into_iter()
            .map(
                |(id, title, file_hash, DbTimestamp(created_at), DbTimestamp(updated_at))| {
                    let hash = decode_stored_file_hash(&file_hash)?;
                    let book_type = self
                        .bookfile
                        .get_book_type(&hash)
                        .ok_or(BookFileApplicationError::Unsupported)?;
                    Ok(GetBookOutput {
                        id: id.to_string(),
                        title,
                        file_hash,
                        book_type: book_type.to_string(),
                        created_at: created_at.to_string(),
                        updated_at: updated_at.to_string(),
                    })
                },
            )
            .collect()
    }

    pub async fn get_book_metadata(
        &self,
        query: GetBookMetadataQuery,
    ) -> Result<BookMetadataOutput, LibraryApplicationError> {
        let book_uuid = parse_book_uuid(&query.id)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let book_row = BookRecord::filter(bf.id().eq(book_uuid))
            .select((
                bf.file_hash(),
                bf.created_at(),
                bf.updated_at(),
                bf.archived_at(),
            ))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?;
        let (raw_hash, DbTimestamp(book_created_at), DbTimestamp(book_updated_at)) = match book_row
        {
            None => return Err(BookApplicationError::NotFound.into()),
            Some((_, _, _, Some(_))) => return Err(BookApplicationError::AlreadyArchived.into()),
            Some((file_hash, created_at, updated_at, None)) => (file_hash, created_at, updated_at),
        };
        let hash = decode_stored_file_hash(&raw_hash)?;

        let file_meta = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::NotFound)?;
        let book_type = file_meta.book_type();
        let file_size = file_meta.file_size();
        let page_count = file_meta.page_count().await;

        let mf = BookMetadataRecord::fields();
        let (
            (subtitle, DbBookAuthors(authors), publisher, published_date),
            (language, description, identifier, DbTimestamp(meta_updated_at)),
        ) = BookMetadataRecord::filter(
            mf.book_id()
                .eq(book_uuid)
                .and(mf.archived_at().is_none()),
        )
        .select((
            (
                mf.subtitle(),
                mf.authors(),
                mf.publisher(),
                mf.published_date(),
            ),
            (
                mf.language(),
                mf.description(),
                mf.identifier(),
                mf.updated_at(),
            ),
        ))
        .first()
        .exec(&mut db)
        .await
        .map_err(map_query_db_err)?
        .ok_or(BookApplicationError::NotFound)?;

        Ok(BookMetadataOutput {
            book_id: book_uuid.to_string(),
            subtitle,
            authors,
            publisher,
            published_date,
            language,
            description,
            identifier,
            book_type: book_type.to_string(),
            file_size,
            page_count,
            created_at: book_created_at.to_string(),
            updated_at: book_updated_at.max(meta_updated_at).to_string(),
        })
    }

    pub async fn get_bookmark(
        &self,
        query: GetBookmarkQuery,
    ) -> Result<BookmarkOutput, LibraryApplicationError> {
        let book_uuid = parse_book_uuid(&query.book_id)?;
        let bookmark_uuid = parse_bookmark_uuid(&query.bookmark_id)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        match BookRecord::filter(bf.id().eq(book_uuid))
            .select((bf.id(), bf.archived_at()))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
        {
            None => return Err(BookApplicationError::NotFound.into()),
            Some((_, Some(_))) => return Err(BookApplicationError::AlreadyArchived.into()),
            Some((_, None)) => {}
        }

        let bmf = BookBookmarkRecord::fields();
        let (
            (id, book_id, DbBookmarkLocator(locator), progression),
            (label, DbTimestamp(created_at), DbTimestamp(updated_at)),
        ) = BookBookmarkRecord::filter(
            bmf.id()
                .eq(bookmark_uuid)
                .and(bmf.book_id().eq(book_uuid)),
        )
        .select((
            (bmf.id(), bmf.book_id(), bmf.locator(), bmf.progression()),
            (bmf.label(), bmf.created_at(), bmf.updated_at()),
        ))
        .first()
        .exec(&mut db)
        .await
        .map_err(map_query_db_err)?
        .ok_or(BookmarkApplicationError::NotFound)?;

        Ok(BookmarkOutput {
            id: id.to_string(),
            book_id: book_id.to_string(),
            locator,
            progression,
            label,
            created_at: created_at.to_string(),
            updated_at: updated_at.to_string(),
        })
    }

    pub async fn list_bookmarks(
        &self,
        query: ListBookmarksQuery,
    ) -> Result<Vec<BookmarkOutput>, LibraryApplicationError> {
        let book_uuid = parse_book_uuid(&query.book_id)?;
        let section = parse_section_filter(query.href, query.page_index)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let raw_hash = match BookRecord::filter(bf.id().eq(book_uuid))
            .select((bf.file_hash(), bf.archived_at()))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
        {
            None => return Err(BookApplicationError::NotFound.into()),
            Some((_, Some(_))) => return Err(BookApplicationError::AlreadyArchived.into()),
            Some((file_hash, None)) => file_hash,
        };
        let hash = decode_stored_file_hash(&raw_hash)?;

        let file_meta = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::Unsupported)?;
        if let Some(sk) = &section {
            ensure_section_matches_book_type(sk, file_meta.book_type())?;
        }

        let bmf = BookBookmarkRecord::fields();
        let filter = match &section {
            Some(sk) => bmf
                .book_id()
                .eq(book_uuid)
                .and(bmf.section_key().eq(sk.as_key_str().into_owned())),
            None => bmf.book_id().eq(book_uuid),
        };
        let mut rows = BookBookmarkRecord::filter(filter)
            .select((
                (bmf.id(), bmf.book_id(), bmf.locator(), bmf.progression()),
                (bmf.label(), bmf.created_at(), bmf.updated_at()),
            ))
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?;
        rows.sort_by_key(|a| (a.1.1.0, a.0.0));

        Ok(rows
            .into_iter()
            .map(
                |(
                    (id, book_id, DbBookmarkLocator(locator), progression),
                    (label, DbTimestamp(created_at), DbTimestamp(updated_at)),
                )| BookmarkOutput {
                    id: id.to_string(),
                    book_id: book_id.to_string(),
                    locator,
                    progression,
                    label,
                    created_at: created_at.to_string(),
                    updated_at: updated_at.to_string(),
                },
            )
            .collect())
    }

    pub async fn get_highlight(
        &self,
        query: GetHighlightQuery,
    ) -> Result<HighlightOutput, LibraryApplicationError> {
        let book_uuid = parse_book_uuid(&query.book_id)?;
        let span_uuid = parse_highlight_uuid(&query.highlight_id)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        match BookRecord::filter(bf.id().eq(book_uuid))
            .select((bf.id(), bf.archived_at()))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
        {
            None => return Err(BookApplicationError::NotFound.into()),
            Some((_, Some(_))) => return Err(BookApplicationError::AlreadyArchived.into()),
            Some((_, None)) => {}
        }

        let sf = BookSpanRecord::fields();
        let (
            (id, book_id, DbHighlightLocator(locator), progression),
            (quote, style, color, DbTimestamp(created_at), DbTimestamp(updated_at)),
        ) = BookSpanRecord::filter(
            sf.id()
                .eq(span_uuid)
                .and(sf.book_id().eq(book_uuid))
                .and(sf.style().is_some()),
        )
        .select((
            (sf.id(), sf.book_id(), sf.locator(), sf.progression()),
            (
                sf.quote(),
                sf.style(),
                sf.color(),
                sf.created_at(),
                sf.updated_at(),
            ),
        ))
        .first()
        .exec(&mut db)
        .await
        .map_err(map_query_db_err)?
        .ok_or(HighlightApplicationError::NotFound)?;

        let Some(raw_style) = style else {
            return Err(HighlightApplicationError::NotFound.into());
        };
        let style = decode_highlight_style(&raw_style)?;

        Ok(HighlightOutput {
            id: id.to_string(),
            book_id: book_id.to_string(),
            locator,
            progression,
            quote,
            appearance: HighlightAppearanceDto { style, color },
            created_at: created_at.to_string(),
            updated_at: updated_at.to_string(),
        })
    }

    pub async fn list_highlights(
        &self,
        query: ListHighlightsQuery,
    ) -> Result<Vec<HighlightOutput>, LibraryApplicationError> {
        let book_uuid = parse_book_uuid(&query.book_id)?;
        let section = parse_section_filter(query.href, query.page_index)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let raw_hash = match BookRecord::filter(bf.id().eq(book_uuid))
            .select((bf.file_hash(), bf.archived_at()))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
        {
            None => return Err(BookApplicationError::NotFound.into()),
            Some((_, Some(_))) => return Err(BookApplicationError::AlreadyArchived.into()),
            Some((file_hash, None)) => file_hash,
        };
        let hash = decode_stored_file_hash(&raw_hash)?;

        let file_meta = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::Unsupported)?;
        if let Some(sk) = &section {
            ensure_section_matches_book_type(sk, file_meta.book_type())?;
        }

        let sf = BookSpanRecord::fields();
        let filter = match &section {
            Some(sk) => {
                let secf = BookSpanSectionRecord::fields();
                let span_ids = BookSpanSectionRecord::filter(
                    secf.book_id()
                        .eq(book_uuid)
                        .and(secf.section_key().eq(sk.as_key_str().into_owned())),
                )
                .select(secf.span_id())
                .exec(&mut db)
                .await
                .map_err(map_query_db_err)?;
                match span_ids.as_slice() {
                    [] => return Ok(Vec::new()),
                    [uid] => sf.id().eq(*uid).and(sf.style().is_some()),
                    _ => sf.id().in_list(span_ids).and(sf.style().is_some()),
                }
            }
            None => sf.book_id().eq(book_uuid).and(sf.style().is_some()),
        };

        let mut rows = BookSpanRecord::filter(filter)
            .select((
                (sf.id(), sf.book_id(), sf.locator(), sf.progression()),
                (
                    sf.quote(),
                    sf.style(),
                    sf.color(),
                    sf.created_at(),
                    sf.updated_at(),
                ),
            ))
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?;
        rows.sort_by_key(|a| (a.1.3.0, a.0.0));

        let mut highlights = Vec::with_capacity(rows.len());
        for (
            (id, book_id, DbHighlightLocator(locator), progression),
            (quote, style, color, DbTimestamp(created_at), DbTimestamp(updated_at)),
        ) in rows
        {
            let Some(raw_style) = style else {
                continue;
            };
            let style = decode_highlight_style(&raw_style)?;
            highlights.push(HighlightOutput {
                id: id.to_string(),
                book_id: book_id.to_string(),
                locator,
                progression,
                quote,
                appearance: HighlightAppearanceDto { style, color },
                created_at: created_at.to_string(),
                updated_at: updated_at.to_string(),
            });
        }
        Ok(highlights)
    }

    pub async fn list_archived_books(
        &self,
    ) -> Result<Vec<ArchivedBookOutput>, LibraryApplicationError> {
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let rows = BookRecord::filter(bf.archived_at().is_some())
            .select((
                bf.id(),
                bf.title(),
                bf.file_hash(),
                bf.created_at(),
                bf.updated_at(),
                bf.archived_at(),
            ))
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?;

        rows.into_iter()
            .map(
                |(
                    id,
                    title,
                    file_hash,
                    DbTimestamp(created_at),
                    DbTimestamp(updated_at),
                    archived_at,
                )| {
                    let Some(DbTimestamp(archived_at)) = archived_at else {
                        return Err(BookApplicationError::NotArchived.into());
                    };
                    let hash = decode_stored_file_hash(&file_hash)?;
                    let book_type = self
                        .bookfile
                        .get_book_type(&hash)
                        .ok_or(BookFileApplicationError::Unsupported)?;
                    Ok(ArchivedBookOutput {
                        book: GetBookOutput {
                            id: id.to_string(),
                            title,
                            file_hash,
                            book_type: book_type.to_string(),
                            created_at: created_at.to_string(),
                            updated_at: updated_at.to_string(),
                        },
                        archived_at: archived_at.to_string(),
                    })
                },
            )
            .collect()
    }

    pub async fn get_archived_book_metadata(
        &self,
        query: GetBookMetadataQuery,
    ) -> Result<BookMetadataOutput, LibraryApplicationError> {
        let book_uuid = parse_book_uuid(&query.id)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let book_row = BookRecord::filter(bf.id().eq(book_uuid))
            .select((
                bf.file_hash(),
                bf.created_at(),
                bf.updated_at(),
                bf.archived_at(),
            ))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?;
        let (raw_hash, DbTimestamp(book_created_at), DbTimestamp(book_updated_at)) = match book_row
        {
            None => return Err(BookApplicationError::NotFound.into()),
            Some((_, _, _, None)) => return Err(BookApplicationError::NotArchived.into()),
            Some((file_hash, created_at, updated_at, Some(_))) => {
                (file_hash, created_at, updated_at)
            }
        };
        let hash = decode_stored_file_hash(&raw_hash)?;

        let file_meta = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::NotFound)?;
        let book_type = file_meta.book_type();
        let file_size = file_meta.file_size();
        let page_count = file_meta.page_count().await;

        let mf = BookMetadataRecord::fields();
        let (
            (subtitle, DbBookAuthors(authors), publisher, published_date),
            (language, description, identifier, DbTimestamp(meta_updated_at)),
        ) = BookMetadataRecord::filter(
            mf.book_id()
                .eq(book_uuid)
                .and(mf.archived_at().is_some()),
        )
        .select((
            (
                mf.subtitle(),
                mf.authors(),
                mf.publisher(),
                mf.published_date(),
            ),
            (
                mf.language(),
                mf.description(),
                mf.identifier(),
                mf.updated_at(),
            ),
        ))
        .first()
        .exec(&mut db)
        .await
        .map_err(map_query_db_err)?
        .ok_or(BookApplicationError::NotFound)?;

        Ok(BookMetadataOutput {
            book_id: book_uuid.to_string(),
            subtitle,
            authors,
            publisher,
            published_date,
            language,
            description,
            identifier,
            book_type: book_type.to_string(),
            file_size,
            page_count,
            created_at: book_created_at.to_string(),
            updated_at: book_updated_at.max(meta_updated_at).to_string(),
        })
    }

    pub async fn get_cover(
        &self,
        query: GetBookCoverQuery,
    ) -> Result<(CoverByteStream, String), LibraryApplicationError> {
        let file_hash = self.find_book_file_hash_any(&query.id).await?;
        self.bookfile.download_book_cover_file(file_hash).await
    }

    pub async fn get_book_navigation(
        &self,
        query: GetBookNavigationQuery,
    ) -> Result<BookNavigationOutput, LibraryApplicationError> {
        let file_hash = self.find_book_file_hash_any(&query.id).await?;
        if self.bookfile.get_book_file_metadata(&file_hash).is_none() {
            return Err(BookFileApplicationError::NotFound.into());
        }
        let navigation = self.bookfile.extract_book_navigation(&file_hash).await;
        Ok(navigation.into())
    }

    pub async fn get_book_file_descriptor(
        &self,
        query: GetBookFileDescriptorQuery,
    ) -> Result<BookFileDescriptor, LibraryApplicationError> {
        let file_hash = self.find_book_file_hash_any(&query.id).await?;
        let file_meta = self
            .bookfile
            .get_book_file_metadata(&file_hash)
            .ok_or(BookFileApplicationError::NotFound)?;
        Ok(BookFileDescriptor {
            file_hash,
            book_type: file_meta.book_type(),
            file_size: file_meta.file_size(),
        })
    }

    pub async fn open_book_file_range(
        &self,
        query: OpenBookFileRangeQuery,
    ) -> Result<(BookFileDescriptor, OpenedBookFile<F::Reader>), LibraryApplicationError> {
        let file_hash = self.find_book_file_hash_any(&query.id).await?;
        let file_meta = self
            .bookfile
            .get_book_file_metadata(&file_hash)
            .ok_or(BookFileApplicationError::NotFound)?;
        let opened = self
            .bookfile
            .open_book_file_range(&file_hash, query.offset, query.length)
            .await?;
        Ok((
            BookFileDescriptor {
                file_hash,
                book_type: file_meta.book_type(),
                file_size: file_meta.file_size(),
            },
            opened,
        ))
    }

    async fn find_book_file_hash_any(&self, raw_id: &str) -> Result<Hash, LibraryApplicationError> {
        let book_uuid = parse_book_uuid(raw_id)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let raw_hash = BookRecord::filter(bf.id().eq(book_uuid))
            .select(bf.file_hash())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
            .ok_or(BookApplicationError::NotFound)?;
        decode_stored_file_hash(&raw_hash)
    }
}

fn decode_stored_file_hash(raw: &str) -> Result<Hash, LibraryApplicationError> {
    Hash::from_hex(raw).map_err(|_| {
        BookApplicationError::Storage(anyhow::anyhow!("invalid persisted book file_hash")).into()
    })
}

fn map_query_db_err(error: toasty::Error) -> LibraryApplicationError {
    BookApplicationError::Storage(error.into()).into()
}

fn parse_book_uuid(raw: &str) -> Result<Uuid, LibraryApplicationError> {
    Uuid::parse_str(raw).map_err(|_| BookApplicationError::InvalidId.into())
}

fn parse_bookmark_uuid(raw: &str) -> Result<Uuid, LibraryApplicationError> {
    Uuid::parse_str(raw).map_err(|_| BookmarkApplicationError::from(BookmarkDomainError::InvalidId).into())
}

fn parse_highlight_uuid(raw: &str) -> Result<Uuid, LibraryApplicationError> {
    Uuid::parse_str(raw).map_err(|_| HighlightApplicationError::from(BookSpanDomainError::InvalidId).into())
}

fn decode_highlight_style(raw: &str) -> Result<HighlightStyleDto, LibraryApplicationError> {
    match raw {
        "highlight" => Ok(HighlightStyleDto::Highlight),
        "underline" => Ok(HighlightStyleDto::Underline),
        "wavy_underline" => Ok(HighlightStyleDto::WavyUnderline),
        "strikethrough" => Ok(HighlightStyleDto::Strikethrough),
        other => Err(BookApplicationError::Storage(anyhow::anyhow!(
            "unknown highlight style `{other}`"
        ))
        .into()),
    }
}

fn parse_section_filter(
    href: Option<String>,
    page_index: Option<u32>,
) -> Result<Option<SectionKey>, LibraryApplicationError> {
    match (href, page_index) {
        (Some(_), Some(_)) => Err(BookApplicationError::ConflictingSectionFilter.into()),
        (Some(raw_href), None) => Ok(Some(SectionKey::Epub(EpubResourcePath::normalize(raw_href)?))),
        (None, Some(page)) => Ok(Some(SectionKey::Pdf(page))),
        (None, None) => Ok(None),
    }
}

fn ensure_section_matches_book_type(
    section: &SectionKey,
    expected_type: BookType,
) -> Result<(), LibraryApplicationError> {
    let actual_type = match section {
        SectionKey::Epub(_) => BookType::EPUB,
        SectionKey::Pdf(_) => BookType::PDF,
    };
    if actual_type != expected_type {
        return Err(BookApplicationError::LocatorFormatMismatch.into());
    }
    Ok(())
}
