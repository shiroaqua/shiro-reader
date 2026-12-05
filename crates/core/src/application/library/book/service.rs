use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use blake3::Hash;
use uuid::Uuid;

use crate::{
    application::library::{
        book::{
            commands::BookCommand,
            dto::{
                ArchivedBookDto, ArchivedItemDto, BookDetailDto, BookFileDescriptor,
                BookMetadataOutput, BookNavigationOutput, BookSummaryDto, BookmarkLocatorDto,
                BookmarkOutput, HighlightAppearanceDto, HighlightLocatorDto, HighlightOutput,
                HighlightStyleDto,
            },
            errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
            file::{errors::BookFileApplicationError, service::BookFileService},
            queries::{
                GetBookCoverQuery, GetBookFileDescriptorQuery, GetBookNavigationQuery,
                OpenBookFileRangeQuery,
            },
        },
        errors::LibraryApplicationError,
        group::dto::{ArchivedGroupDto, ArchivedGroupPreviewBookDto},
        ports::{
            BookFileMetadata, BookFileStore, BookRepository, BookTransaction, CoverByteStream,
            InvalidationSink, LibraryInvalidation, NoopInvalidationSink, OpenedBookFile,
        },
        tag::dto::BookTagOutput,
    },
    domain::library::{
        book::{
            entity::{Book, BookMetadata, Bookmark},
            errors::{BookDomainError, BookMetadataDomainError},
            locator::{BookAnchor, BookProgression},
            value_objects::{
                BookAuthor, BookDescription, BookHash, BookId, BookIdentifier, BookLanguage,
                BookPublishedDate, BookPublisher, BookStatus, BookSubtitle, BookSyncState,
                BookTitle, BookType, BookmarkId, BookmarkLabel,
            },
        },
        group::{
            errors::GroupDomainError,
            value_objects::{GroupId, GroupStatus},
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
            BookBookmarkRecord, BookGroupRecord, BookMetadataRecord, BookRecord, BookSpanRecord,
            BookTagRecord,
        },
        scalars::{
            DbBookAuthors, DbBookSyncState, DbBookType, DbBookmarkLocator, DbFileSize,
            DbHighlightLocator, DbPageCount, DbTimestamp,
        },
    },
};

pub struct BookCommandService<'a, R, F, S = NoopInvalidationSink> {
    repository: &'a R,
    bookfile: &'a BookFileService<F, S>,
    invalidation_sink: &'a S,
}

impl<R, F, S> Clone for BookCommandService<'_, R, F, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<R, F, S> Copy for BookCommandService<'_, R, F, S> {}

impl<'a, R, F> BookCommandService<'a, R, F, NoopInvalidationSink> {
    pub const fn new(
        repository: &'a R,
        bookfile: &'a BookFileService<F, NoopInvalidationSink>,
    ) -> Self {
        Self {
            repository,
            bookfile,
            invalidation_sink: &NoopInvalidationSink,
        }
    }
}

impl<'a, R, F, S> BookCommandService<'a, R, F, S> {
    pub const fn with_invalidation_sink(
        repository: &'a R,
        bookfile: &'a BookFileService<F, S>,
        invalidation_sink: &'a S,
    ) -> Self {
        Self {
            repository,
            bookfile,
            invalidation_sink,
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

impl<R, F, S> BookCommandService<'_, R, F, S>
where
    R: BookRepository,
    F: BookFileStore,
    S: InvalidationSink,
{
    pub async fn execute(&self, command: BookCommand) -> Result<(), LibraryApplicationError> {
        match command {
            BookCommand::Add { id, title, file_hash, group_id } => self.add_book(id, title, file_hash, group_id).await,
            BookCommand::RegisterCloud { id, title, file_hash, book_type, file_size, page_count, group_id, subtitle, authors, publisher, published_date, language, description, identifier } => self.register_cloud_book(id, title, file_hash, book_type, file_size, page_count, group_id, subtitle, authors, publisher, published_date, language, description, identifier).await,
            BookCommand::MoveToGroup { book_ids, group_id } => self.move_books_to_group(book_ids, group_id).await,
            BookCommand::MarkCloudSynced { id } => self.mark_book_cloud_synced(id).await,
            BookCommand::MarkLocalOnly { id } => self.mark_book_local_only(id).await,
            BookCommand::Archive { ids } => self.archive_books(ids).await,
            BookCommand::Restore { id } => self.restore_book(id).await,
            BookCommand::PurgeArchived { ids } => self.purge_archived_books(ids).await,
            BookCommand::Rename { id, title } => self.rename_book(id, title).await,
            BookCommand::EditMetadata { id, subtitle, authors, publisher, published_date, language, description, identifier } => self.edit_book_metadata(id, subtitle, authors, publisher, published_date, language, description, identifier).await,
            BookCommand::AddBookmark { id, book_id, locator, progression, label } => self.add_bookmark(id, book_id, locator, progression, label).await,
            BookCommand::ChangeBookmarkLabel { book_id, bookmark_id, label } => self.change_bookmark_label(book_id, bookmark_id, label).await,
            BookCommand::ClearBookmarkLabel { book_id, bookmark_id } => self.clear_bookmark_label(book_id, bookmark_id).await,
            BookCommand::RemoveBookmark { book_id, bookmark_id } => self.remove_bookmark(book_id, bookmark_id).await,
            BookCommand::AddHighlight { id, book_id, locator, progression, quote, appearance } => self.add_highlight(id, book_id, locator, progression, quote, appearance).await,
            BookCommand::RestyleHighlight { book_id, highlight_id, appearance } => self.restyle_highlight(book_id, highlight_id, appearance).await,
            BookCommand::RemoveHighlight { book_id, highlight_id } => self.remove_highlight(book_id, highlight_id).await,
        }
    }

    async fn add_book(
        &self,
        id: String,
        title: String,
        file_hash: String,
        group_id: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(id)?;
        let title = BookTitle::parse(title)?;
        let group_id = group_id.map(GroupId::parse).transpose()?;
        let hash = self.bookfile.parse_existing_hash(&file_hash)?;
        let file_metadata = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::Unsupported)?;
        let book_type = file_metadata.book_type();
        let file_size = file_metadata.file_size();
        let page_count = file_metadata.page_count().await;
        let book = Book::new(
            id.clone(),
            title,
            BookHash::new(hash),
            book_type,
            file_size,
            BookSyncState::LocalOnly,
            group_id.clone(),
        );
        let metadata = BookMetadata::new(
            id.clone(),
            file_metadata.subtitle().await,
            file_metadata.authors().await,
            file_metadata.publisher().await,
            file_metadata.published_date().await,
            file_metadata.language().await,
            file_metadata.description().await,
            file_metadata.identifier().await,
            page_count,
        );
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        if let Some(ref gid) = group_id {
            match tx.group_status(gid).await? {
                None => return Err(GroupDomainError::NotFound.into()),
                Some(GroupStatus::Archived { .. }) => {
                    return Err(GroupDomainError::AlreadyArchived.into());
                }
                Some(GroupStatus::Active) => {}
            }
        }
        tx.create_book(book).await?;
        tx.create_metadata(metadata).await?;
        tx.commit().await?;
        self.invalidation_sink.invalidate(LibraryInvalidation::BookAdded {
            book_id: id,
            has_tags: false,
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn register_cloud_book(
        &self,
        id: String,
        title: String,
        file_hash: String,
        book_type: BookType,
        file_size: u64,
        page_count: Option<u32>,
        group_id: Option<String>,
        subtitle: Option<String>,
        authors: Vec<String>,
        publisher: Option<String>,
        published_date: Option<String>,
        language: Option<String>,
        description: Option<String>,
        identifier: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(id)?;
        let title = BookTitle::parse(title)?;
        let group_id = group_id.map(GroupId::parse).transpose()?;
        let hash = Hash::from_hex(&file_hash)
            .map_err(|_| BookFileApplicationError::InvalidHashFormat)?;
        let subtitle = subtitle.map(BookSubtitle::parse).transpose()?;
        let authors = if authors.is_empty() {
            Vec::new()
        } else {
            BookAuthor::parse_list(authors)?
        };
        let publisher = publisher.map(BookPublisher::parse).transpose()?;
        let published_date = published_date
            .as_deref()
            .map(BookPublishedDate::parse)
            .transpose()?;
        let language = language
            .as_deref()
            .map(BookLanguage::parse)
            .transpose()?;
        let description = description.map(BookDescription::parse).transpose()?;
        let identifier = identifier
            .as_deref()
            .map(BookIdentifier::parse)
            .transpose()?;

        let book = Book::new(
            id.clone(),
            title,
            BookHash::new(hash),
            book_type,
            file_size,
            BookSyncState::CloudSynced,
            group_id.clone(),
        );
        let metadata = BookMetadata::new(
            id.clone(),
            subtitle,
            authors,
            publisher,
            published_date,
            language,
            description,
            identifier,
            page_count,
        );

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        if let Some(ref gid) = group_id {
            match tx.group_status(gid).await? {
                None => return Err(GroupDomainError::NotFound.into()),
                Some(GroupStatus::Archived { .. }) => {
                    return Err(GroupDomainError::AlreadyArchived.into());
                }
                Some(GroupStatus::Active) => {}
            }
        }
        tx.create_book(book).await?;
        tx.create_metadata(metadata).await?;
        tx.commit().await?;
        self.invalidation_sink.invalidate(LibraryInvalidation::BookAdded {
            book_id: id,
            has_tags: false,
        });
        Ok(())
    }

    async fn move_books_to_group(
        &self,
        book_ids: Vec<String>,
        group_id: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let mut seen = HashSet::with_capacity(book_ids.len());
        let mut unique_ids = Vec::with_capacity(book_ids.len());
        for raw in &book_ids {
            let id = BookId::parse(raw)?;
            if seen.insert(id.clone()) {
                unique_ids.push(id);
            }
        }
        let target_group_id = group_id.map(GroupId::parse).transpose()?;

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        if let Some(ref gid) = target_group_id {
            match tx.group_status(gid).await? {
                None => return Err(GroupDomainError::NotFound.into()),
                Some(GroupStatus::Archived { .. }) => {
                    return Err(GroupDomainError::AlreadyArchived.into());
                }
                Some(GroupStatus::Active) => {}
            }
        }
        if unique_ids.is_empty() {
            return Ok(());
        }

        let mut books_by_id: HashMap<BookId, Book> = tx
            .find_by_ids(&unique_ids)
            .await?
            .into_iter()
            .map(|book| (book.id().clone(), book))
            .collect();
        let mut books_to_move = Vec::new();
        for id in &unique_ids {
            let Some(book) = books_by_id.remove(id) else {
                return Err(BookApplicationError::NotFound.into());
            };
            if book.status() != BookStatus::Active {
                return Err(BookDomainError::AlreadyArchived.into());
            }
            if book.group_id() != target_group_id.as_ref() {
                books_to_move.push(book);
            }
        }
        if books_to_move.is_empty() {
            return Ok(());
        }

        let mut occupied = tx
            .list_active_titles_in_group(target_group_id.as_ref())
            .await?;
        for book in &books_to_move {
            if !occupied.insert(book.title().as_str().to_owned()) {
                return Err(BookApplicationError::TitleConflict.into());
            }
        }

        let mut moved_book_ids = Vec::with_capacity(books_to_move.len());
        for mut book in books_to_move {
            let change = book.move_to_group(target_group_id.clone())?;
            tx.apply_book_change(change).await?;
            moved_book_ids.push(book.id().clone());
        }
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BooksGroupChanged {
                book_ids: moved_book_ids,
            });
        Ok(())
    }

    async fn mark_book_cloud_synced(&self, id: String) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut book = tx.find_by_id(&id).await?;
        let change = book.mark_cloud_synced()?;
        if change.is_empty() {
            return Ok(());
        }
        tx.apply_book_change(change).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookSyncStateChanged { book_id: id });
        Ok(())
    }

    async fn mark_book_local_only(&self, id: String) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut book = tx.find_by_id(&id).await?;
        let change = book.mark_local_only();
        if change.is_empty() {
            return Ok(());
        }
        tx.apply_book_change(change).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookSyncStateChanged { book_id: id });
        Ok(())
    }

    async fn archive_books(&self, raw_ids: Vec<String>) -> Result<(), LibraryApplicationError> {
        let ids = raw_ids
            .iter()
            .map(BookId::parse)
            .collect::<Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Ok(());
        }

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut books = tx
            .find_by_ids(&ids)
            .await?
            .into_iter()
            .map(|book| (book.id().clone(), book))
            .collect::<HashMap<_, _>>();
        for id in &ids {
            let Some(book) = books.get(id) else {
                return Err(BookApplicationError::NotFound.into());
            };
            if book.status() != BookStatus::Active {
                return Err(BookDomainError::AlreadyArchived.into());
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
            if binding.status() == BookTagStatus::Active {
                let change = binding.archive()?;
                tx.apply_tag_binding_change(change).await?;
            }
        }
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BooksArchived { book_ids: ids });
        Ok(())
    }

    async fn restore_book(&self, id: String) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut book = tx.find_by_id(&id).await?;
        if book.status() == BookStatus::Active {
            return Err(BookDomainError::NotArchived.into());
        }
        if book.archived_root_group_id().is_some() {
            return Err(BookDomainError::ArchivedWithGroup.into());
        }
        let target_group_id = if let Some(group_id) = book.group_id() {
            if matches!(tx.group_status(group_id).await?, Some(GroupStatus::Active)) {
                Some(group_id.clone())
            } else {
                None
            }
        } else {
            None
        };
        let occupied = tx
            .list_active_titles_in_group(target_group_id.as_ref())
            .await?;
        let restored_title = available_restore_title(&occupied, book.title())?;
        let change = book.restore(restored_title, target_group_id)?;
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
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookRestored { book_id: id });
        Ok(())
    }

    async fn purge_archived_books(
        &self,
        raw_ids: Vec<String>,
    ) -> Result<(), LibraryApplicationError> {
        let mut seen = HashSet::with_capacity(raw_ids.len());
        let mut ids = Vec::with_capacity(raw_ids.len());
        for raw in &raw_ids {
            let id = BookId::parse(raw)?;
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Ok(());
        }

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let books = tx.find_by_ids(&ids).await?;
        if books.len() != ids.len() {
            return Err(BookApplicationError::NotFound.into());
        }
        if books.iter().any(|book| book.status() == BookStatus::Active) {
            return Err(BookApplicationError::NotFound.into());
        }
        if books
            .iter()
            .any(|book| book.archived_root_group_id().is_some())
        {
            return Err(BookDomainError::ArchivedWithGroup.into());
        }
        tx.delete_books(books).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::ArchivedBooksPurged { book_ids: ids });
        Ok(())
    }

    async fn rename_book(&self, id: String, title: String) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(id)?;
        let new_title = BookTitle::parse(title)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut book = tx.find_by_id(&id).await?;
        let change = book.rename(new_title)?;
        tx.apply_book_change(change).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookRenamed { book_id: id });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn edit_book_metadata(
        &self,
        id: String,
        subtitle: String,
        authors: Vec<String>,
        publisher: String,
        published_date: String,
        language: String,
        description: String,
        identifier: String,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(id)?;
        let subtitle = parse_optional_metadata(subtitle, BookSubtitle::parse)?;
        let authors = if authors.is_empty() {
            Vec::new()
        } else {
            BookAuthor::parse_list(authors)?
        };
        let publisher = parse_optional_metadata(publisher, BookPublisher::parse)?;
        let published_date =
            parse_optional_metadata(published_date, BookPublishedDate::parse)?;
        let language = parse_optional_metadata(language, BookLanguage::parse)?;
        let description = parse_optional_metadata(description, BookDescription::parse)?;
        let identifier = parse_optional_metadata(identifier, BookIdentifier::parse)?;

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut metadata = tx.find_metadata_by_book_id(&id).await?;
        let changed = if let Some(change) = metadata.edit(
            subtitle,
            authors,
            publisher,
            published_date,
            language,
            description,
            identifier,
        )? {
            tx.apply_metadata_change(change).await?;
            true
        } else {
            false
        };
        tx.commit().await?;
        if changed {
            self.invalidation_sink
                .invalidate(LibraryInvalidation::BookMetadataEdited { book_id: id });
        }
        Ok(())
    }

    async fn add_bookmark(
        &self,
        id: String,
        book_id: String,
        locator: BookmarkLocatorDto,
        progression: Option<f64>,
        label: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookmarkId::parse(id)?;
        let book_id = BookId::parse(book_id)?;
        let locator = locator.try_into_domain()?;
        let progression = progression.map(BookProgression::new).transpose()?;
        let label = label.map(BookmarkLabel::parse).transpose()?;

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(&book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }
        if locator.book_type() != guard.book_type {
            return Err(BookApplicationError::LocatorFormatMismatch.into());
        }
        if let BookAnchor::Pdf(pdf) = &locator
            && guard.page_count.is_some_and(|count| pdf.page_index >= count)
        {
            return Err(BookApplicationError::InvalidPdfDestination.into());
        }

        let existing = tx
            .list_bookmarks_by_book_and_section(&book_id, &locator.section_key())
            .await?;
        if existing.iter().any(|item| item.locator() == &locator) {
            return Err(BookmarkApplicationError::AlreadyExists.into());
        }

        let bookmark = Bookmark::new(id, book_id.clone(), locator, progression, label)?;
        tx.create_bookmark(bookmark).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookBookmarksChanged { book_id });
        Ok(())
    }

    async fn change_bookmark_label(
        &self,
        book_id: String,
        bookmark_id: String,
        label: String,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(book_id)?;
        let bookmark_id = BookmarkId::parse(bookmark_id)?;
        let label = BookmarkLabel::parse(label)?;
        self.mutate_bookmark_label(book_id, &bookmark_id, Some(label))
            .await
    }

    async fn clear_bookmark_label(
        &self,
        book_id: String,
        bookmark_id: String,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(book_id)?;
        let bookmark_id = BookmarkId::parse(bookmark_id)?;
        self.mutate_bookmark_label(book_id, &bookmark_id, None).await
    }

    async fn remove_bookmark(
        &self,
        book_id: String,
        bookmark_id: String,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(book_id)?;
        let bookmark_id = BookmarkId::parse(bookmark_id)?;

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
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
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookBookmarksChanged { book_id });
        Ok(())
    }

    async fn mutate_bookmark_label(
        &self,
        book_id: BookId,
        bookmark_id: &BookmarkId,
        label: Option<BookmarkLabel>,
    ) -> Result<(), LibraryApplicationError> {
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(&book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }

        let mut bookmark = tx.find_bookmark_by_id(bookmark_id).await?;
        if bookmark.book_id() != &book_id {
            return Err(BookmarkApplicationError::NotFound.into());
        }
        let change = bookmark.set_label(label)?;
        tx.apply_bookmark_change(change).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookBookmarksChanged { book_id });
        Ok(())
    }

    async fn add_highlight(
        &self,
        id: String,
        book_id: String,
        locator: HighlightLocatorDto,
        progression: Option<f64>,
        quote: String,
        appearance: HighlightAppearanceDto,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookSpanId::parse(id)?;
        let book_id = BookId::parse(book_id)?;
        let locator = locator.try_into_domain()?;
        let progression = progression.map(BookProgression::new).transpose()?;
        let quote = SpanQuote::parse(quote)?;
        let appearance = appearance.try_into_domain()?;

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let guard = tx.find_book_write_guard(&book_id).await?;
        if guard.is_archived {
            return Err(BookApplicationError::AlreadyArchived.into());
        }
        if locator.book_type() != guard.book_type {
            return Err(BookApplicationError::LocatorFormatMismatch.into());
        }
        if let BookAnchor::Pdf(pdf) = &locator
            && let Some(count) = guard.page_count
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
        if existing
            .iter()
            .any(|span| span.locator() == &locator && span.appearance() == Some(&appearance))
        {
            return Err(HighlightApplicationError::AlreadyExists.into());
        }

        let span = BookSpan::new_highlight(
            id,
            book_id.clone(),
            locator,
            progression,
            quote,
            appearance,
        )?;
        tx.create_span(span).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookHighlightsChanged { book_id });
        Ok(())
    }

    async fn restyle_highlight(
        &self,
        book_id: String,
        highlight_id: String,
        appearance: HighlightAppearanceDto,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(book_id)?;
        let span_id = BookSpanId::parse(highlight_id)?;
        let new_appearance = appearance.try_into_domain()?;

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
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
        for target in existing.into_iter().filter(|other| {
            other.id() != span.id()
                && other.locator() == span.locator()
                && other.appearance() == Some(&new_appearance)
        }) {
            tx.delete_span(target.id()).await?;
        }

        let change = span.restyle(new_appearance)?;
        tx.apply_span_change(change).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookHighlightsChanged { book_id });
        Ok(())
    }

    async fn remove_highlight(
        &self,
        book_id: String,
        highlight_id: String,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(book_id)?;
        let span_id = BookSpanId::parse(highlight_id)?;

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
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
        self.invalidation_sink
            .invalidate(LibraryInvalidation::BookHighlightsChanged { book_id });
        Ok(())
    }
}

pub struct BookQueryService<F, S = NoopInvalidationSink> {
    db: toasty::Db,
    bookfile: Arc<BookFileService<F, S>>,
}

impl<F, S> Clone for BookQueryService<F, S> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            bookfile: Arc::clone(&self.bookfile),
        }
    }
}

impl<F, S> BookQueryService<F, S> {
    pub fn new(db: toasty::Db, bookfile: Arc<BookFileService<F, S>>) -> Self {
        Self { db, bookfile }
    }
}

impl<F, S> BookQueryService<F, S>
where
    F: BookFileStore,
{
    pub async fn project_bookshelf(&self) -> Result<Vec<BookSummaryDto>, LibraryApplicationError> {
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let mut rows = BookRecord::filter(bf.archived_at().is_none())
            .select((
                (bf.id(), bf.title(), bf.file_hash(), bf.book_type(), bf.group_id()),
                (
                    bf.file_size(),
                    bf.sync_state(),
                    bf.created_at(),
                    bf.updated_at(),
                ),
            ))
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?;
        rows.sort_by_key(|a| a.0.0);

        rows.into_iter()
            .map(
                |(
                    (id, title, file_hash, DbBookType(book_type), group_id),
                    (
                        DbFileSize(file_size),
                        DbBookSyncState(sync_state),
                        DbTimestamp(created_at),
                        DbTimestamp(updated_at),
                    ),
                )| {
                    let hash = decode_stored_file_hash(&file_hash)?;
                    let has_local_file = self.bookfile.has_book_file(&hash);
                    Ok(BookSummaryDto {
                        id: id.to_string(),
                        title,
                        file_hash,
                        book_type: book_type.to_string(),
                        file_size,
                        sync_state,
                        has_local_file,
                        group_id: group_id.map(|gid| gid.to_string()),
                        created_at: created_at.to_string(),
                        updated_at: updated_at.to_string(),
                    })
                },
            )
            .collect()
    }

    pub async fn project_archived_items(
        &self,
    ) -> Result<Vec<ArchivedItemDto>, LibraryApplicationError> {
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let book_rows = BookRecord::filter(
            bf.archived_at()
                .is_some()
                .and(bf.archived_root_group_id().is_none()),
        )
        .select((
            (bf.id(), bf.title(), bf.file_hash(), bf.book_type(), bf.group_id()),
            (
                bf.file_size(),
                bf.sync_state(),
                bf.created_at(),
                bf.updated_at(),
                bf.archived_at(),
            ),
        ))
        .exec(&mut db)
        .await
        .map_err(map_query_db_err)?;

        let gf = BookGroupRecord::fields();
        let group_rows = BookGroupRecord::filter(
            gf.archived_at()
                .is_some()
                .and(gf.archived_root_group_id().is_none()),
        )
        .select((
            (gf.id(), gf.name(), gf.parent_id()),
            (gf.created_at(), gf.updated_at(), gf.archived_at()),
        ))
        .exec(&mut db)
        .await
        .map_err(map_query_db_err)?;

        type ArchivedGroupBookRow = ((Uuid, Option<Uuid>, Option<Uuid>), (String, DbTimestamp));
        struct PreviewCandidate {
            depth_rank: u8,
            updated_at: Reverse<jiff::Timestamp>,
            book_id: Uuid,
            dto: ArchivedGroupPreviewBookDto,
        }

        let mut child_group_counts: HashMap<Uuid, u64> = HashMap::new();
        let mut book_counts: HashMap<Uuid, u64> = HashMap::new();
        let mut preview_candidates: HashMap<Uuid, Vec<PreviewCandidate>> = HashMap::new();
        if !group_rows.is_empty() {
            let child_group_roots: Vec<(Uuid, Option<Uuid>)> =
                BookGroupRecord::filter(gf.archived_root_group_id().is_some())
                    .select((gf.id(), gf.archived_root_group_id()))
                    .exec(&mut db)
                    .await
                    .map_err(map_query_db_err)?;
            for (_, root_id) in child_group_roots {
                if let Some(root_id) = root_id {
                    *child_group_counts.entry(root_id).or_default() += 1;
                }
            }

            let grouped_books: Vec<ArchivedGroupBookRow> =
                BookRecord::filter(bf.archived_root_group_id().is_some())
                    .select((
                        (bf.id(), bf.group_id(), bf.archived_root_group_id()),
                        (bf.file_hash(), bf.updated_at()),
                    ))
                    .exec(&mut db)
                    .await
                    .map_err(map_query_db_err)?;
            for ((book_id, group_id, root_id), (file_hash, DbTimestamp(updated_at))) in
                grouped_books
            {
                let Some(root_id) = root_id else {
                    continue;
                };
                *book_counts.entry(root_id).or_default() += 1;
                let hash = decode_stored_file_hash(&file_hash)?;
                let has_local_file = self.bookfile.has_book_file(&hash);
                let depth_rank = u8::from(group_id != Some(root_id));
                preview_candidates
                    .entry(root_id)
                    .or_default()
                    .push(PreviewCandidate {
                        depth_rank,
                        updated_at: Reverse(updated_at),
                        book_id,
                        dto: ArchivedGroupPreviewBookDto {
                            id: book_id.to_string(),
                            has_local_file,
                        },
                    });
            }
        }

        let mut items: Vec<(jiff::Timestamp, u8, Uuid, ArchivedItemDto)> =
            Vec::with_capacity(book_rows.len() + group_rows.len());

        for (
            (id, title, file_hash, DbBookType(book_type), group_id),
            (
                DbFileSize(file_size),
                DbBookSyncState(sync_state),
                DbTimestamp(created_at),
                DbTimestamp(updated_at),
                archived_at,
            ),
        ) in book_rows
        {
            let Some(DbTimestamp(archived_at)) = archived_at else {
                return Err(BookApplicationError::NotArchived.into());
            };
            let hash = decode_stored_file_hash(&file_hash)?;
            let has_local_file = self.bookfile.has_book_file(&hash);
            items.push((
                archived_at,
                1,
                id,
                ArchivedItemDto::Book(ArchivedBookDto {
                    book: BookSummaryDto {
                        id: id.to_string(),
                        title,
                        file_hash,
                        book_type: book_type.to_string(),
                        file_size,
                        sync_state,
                        has_local_file,
                        group_id: group_id.map(|gid| gid.to_string()),
                        created_at: created_at.to_string(),
                        updated_at: updated_at.to_string(),
                    },
                    archived_at: archived_at.to_string(),
                }),
            ));
        }

        for ((id, name, parent_id), (DbTimestamp(created_at), DbTimestamp(updated_at), archived_at)) in
            group_rows
        {
            let Some(DbTimestamp(archived_at)) = archived_at else {
                return Err(BookApplicationError::NotArchived.into());
            };
            let mut previews = preview_candidates.remove(&id).unwrap_or_default();
            previews.sort_by_key(|item| (item.depth_rank, item.updated_at, item.book_id));
            let preview_books = previews.into_iter().take(4).map(|item| item.dto).collect();
            items.push((
                archived_at,
                0,
                id,
                ArchivedItemDto::Group(ArchivedGroupDto {
                    id: id.to_string(),
                    name,
                    parent_id: parent_id.map(|pid| pid.to_string()),
                    created_at: created_at.to_string(),
                    updated_at: updated_at.to_string(),
                    archived_at: archived_at.to_string(),
                    child_group_count: child_group_counts.get(&id).copied().unwrap_or(0),
                    book_count: book_counts.get(&id).copied().unwrap_or(0),
                    preview_books,
                }),
            ));
        }

        items.sort_by_key(|(ts, kind_rank, id, _)| (*ts, *kind_rank, *id));
        Ok(items.into_iter().map(|(_, _, _, item)| item).collect())
    }

    pub async fn project_book_detail(
        &self,
        book_id: BookId,
    ) -> Result<Option<BookDetailDto>, LibraryApplicationError> {
        let book_uuid = book_id.as_uuid();
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let Some((
            (title, file_hash, DbBookType(book_type), DbFileSize(file_size), group_id),
            (
                DbBookSyncState(sync_state),
                DbTimestamp(book_created_at),
                DbTimestamp(book_updated_at),
            ),
        )) = BookRecord::filter(bf.id().eq(book_uuid).and(bf.archived_at().is_none()))
            .select((
                (
                    bf.title(),
                    bf.file_hash(),
                    bf.book_type(),
                    bf.file_size(),
                    bf.group_id(),
                ),
                (bf.sync_state(), bf.created_at(), bf.updated_at()),
            ))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
        else {
            return Ok(None);
        };

        let mf = BookMetadataRecord::fields();
        let Some((
            (subtitle, DbBookAuthors(authors), publisher, published_date),
            (language, description, identifier, page_count, DbTimestamp(meta_updated_at)),
        )) = BookMetadataRecord::filter(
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
                mf.page_count(),
                mf.updated_at(),
            ),
        ))
        .first()
        .exec(&mut db)
        .await
        .map_err(map_query_db_err)?
        else {
            return Ok(None);
        };

        let tf = BookTagRecord::fields();
        let mut tag_rows: Vec<(Uuid, Option<String>)> = BookTagRecord::filter(
            tf.book_id()
                .eq(book_uuid)
                .and(tf.archived_at().is_none()),
        )
        .order_by(tf.tag_id().asc())
        .select((tf.tag_id(), tf.value()))
        .exec(&mut db)
        .await
        .map_err(map_query_db_err)?;
        tag_rows.sort_by_key(|a| a.0);

        let hash = decode_stored_file_hash(&file_hash)?;
        let has_local_file = self.bookfile.has_book_file(&hash);

        let metadata = BookMetadataOutput {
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
            page_count: page_count.map(| DbPageCount(pc) | pc),
            created_at: book_created_at.to_string(),
            updated_at: book_updated_at.max(meta_updated_at).to_string(),
        };
        let tags = tag_rows
            .into_iter()
            .map(|(tag_id, value)| BookTagOutput {
                tag_id: tag_id.to_string(),
                value,
            })
            .collect();

        Ok(Some(BookDetailDto {
            title,
            file_hash,
            group_id: group_id.map(|gid| gid.to_string()),
            metadata,
            tags,
            sync_state,
            has_local_file,
        }))
    }

    pub async fn project_book_bookmarks(
        &self,
        book_id: BookId,
    ) -> Result<Vec<BookmarkOutput>, LibraryApplicationError> {
        let book_uuid = book_id.as_uuid();
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        if BookRecord::filter(bf.id().eq(book_uuid).and(bf.archived_at().is_none()))
            .select(bf.id())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
            .is_none()
        {
            return Ok(Vec::new());
        }

        let bmf = BookBookmarkRecord::fields();
        let mut rows = BookBookmarkRecord::filter(bmf.book_id().eq(book_uuid))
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

    pub async fn project_book_highlights(
        &self,
        book_id: BookId,
    ) -> Result<Vec<HighlightOutput>, LibraryApplicationError> {
        let book_uuid = book_id.as_uuid();
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        if BookRecord::filter(bf.id().eq(book_uuid).and(bf.archived_at().is_none()))
            .select(bf.id())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
            .is_none()
        {
            return Ok(Vec::new());
        }

        let sf = BookSpanRecord::fields();
        let mut rows = BookSpanRecord::filter(sf.book_id().eq(book_uuid).and(sf.style().is_some()))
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

    pub async fn get_cover(
        &self,
        query: GetBookCoverQuery,
    ) -> Result<(CoverByteStream, String), LibraryApplicationError> {
        let (file_hash, sync_state) = self.find_book_file_hash_and_sync_state(&query.id).await?;
        if !self.bookfile.has_book_file(&file_hash) {
            return Err(missing_local_file_error(sync_state).into());
        }
        self.bookfile.download_book_cover_file(file_hash).await
    }

    pub async fn get_book_navigation(
        &self,
        query: GetBookNavigationQuery,
    ) -> Result<BookNavigationOutput, LibraryApplicationError> {
        let (file_hash, sync_state) = self.find_book_file_hash_and_sync_state(&query.id).await?;
        if !self.bookfile.has_book_file(&file_hash) {
            return Err(missing_local_file_error(sync_state).into());
        }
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
        let book_uuid = parse_book_uuid(&query.id)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let (
            (title, raw_hash, DbBookType(book_type)),
            (DbFileSize(file_size), DbBookSyncState(sync_state), archived_at),
        ) = BookRecord::filter(bf.id().eq(book_uuid))
            .select((
                (bf.title(), bf.file_hash(), bf.book_type()),
                (bf.file_size(), bf.sync_state(), bf.archived_at()),
            ))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
            .ok_or(BookApplicationError::NotFound)?;

        let file_hash = decode_stored_file_hash(&raw_hash)?;
        let has_local_file = self.bookfile.has_book_file(&file_hash);

        Ok(BookFileDescriptor {
            title,
            file_hash,
            book_type,
            file_size,
            sync_state,
            is_archived: archived_at.is_some(),
            has_local_file,
        })
    }

    pub async fn open_book_file_range(
        &self,
        query: OpenBookFileRangeQuery,
    ) -> Result<(BookFileDescriptor, OpenedBookFile<F::Reader>), LibraryApplicationError> {
        let descriptor = self
            .get_book_file_descriptor(GetBookFileDescriptorQuery { id: query.id })
            .await?;
        if !descriptor.has_local_file {
            return Err(missing_local_file_error(descriptor.sync_state).into());
        }
        let opened = match self
            .bookfile
            .open_book_file_range(&descriptor.file_hash, query.offset, query.length)
            .await
        {
            Ok(opened) => opened,
            Err(LibraryApplicationError::BookFile(BookFileApplicationError::NotFound))
                if descriptor.sync_state == BookSyncState::CloudSynced =>
            {
                return Err(BookFileApplicationError::NotDownloaded.into());
            }
            Err(err) => return Err(err),
        };
        Ok((descriptor, opened))
    }

    async fn find_book_file_hash_and_sync_state(
        &self,
        raw_id: &str,
    ) -> Result<(Hash, BookSyncState), LibraryApplicationError> {
        let book_uuid = parse_book_uuid(raw_id)?;
        let mut db = self.db.clone();
        let bf = BookRecord::fields();
        let (raw_hash, DbBookSyncState(sync_state)) = BookRecord::filter(bf.id().eq(book_uuid))
            .select((bf.file_hash(), bf.sync_state()))
            .first()
            .exec(&mut db)
            .await
            .map_err(map_query_db_err)?
            .ok_or(BookApplicationError::NotFound)?;
        let file_hash = decode_stored_file_hash(&raw_hash)?;
        Ok((file_hash, sync_state))
    }
}

fn missing_local_file_error(sync_state: BookSyncState) -> BookFileApplicationError {
    match sync_state {
        BookSyncState::CloudSynced => BookFileApplicationError::NotDownloaded,
        BookSyncState::LocalOnly => BookFileApplicationError::NotFound,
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
