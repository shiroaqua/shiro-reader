use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use shiro_domain::library::{
    book::{
        entity::{Book, BookMetadata, Bookmark},
        errors::{BookDomainError, BookMetadataDomainError},
        locator::{BookAnchor, BookProgression, EpubResourcePath, SectionKey},
        value_objects::{
            BookAuthor, BookDescription, BookType, BookHash, BookId, BookIdentifier,
            BookLanguage, BookPublishedDate, BookPublisher, BookStatus, BookSubtitle, BookTitle,
            BookmarkId, BookmarkLabel,
        },
    },
    span::{
        entity::BookSpan,
        errors::BookSpanDomainError,
        value_objects::{BookSpanId, SpanQuote},
    },
    tag::value_objects::BookTagStatus,
};

use crate::library::{
    book::{
        commands::{
            ChangeBookmarkLabelCommand, ChangeHighlightAppearanceCommand,
            ClearBookmarkLabelCommand, CreateBookCommand, CreateBookmarkCommand,
            CreateHighlightCommand, DeleteBookCommand,
            DeleteBookmarkCommand, DeleteBooksCommand, DeleteHighlightCommand, GetBookCoverCommand,
            EditBookMetadataCommand, OpenBookFileRangeCommand, PermanentlyDeleteBooksCommand,
            RenameBookCommand, RestoreBookIdCommand,
        },
        dto::{
            BookFileDescriptor, BookMetadataOutput, BookNavigationOutput, BookmarkOutput,
            CreateBookOutput, GetBookOutput, HighlightOutput, TrashedBookOutput,
        },
        errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
        file::{errors::BookFileApplicationError, service::BookFileService},
        queries::{
            GetBookFileInfoQuery, GetBookMetadataQuery, GetBookNavigationQuery, GetBookmarkQuery,
            GetBooksQuery, GetHighlightQuery, ListBookmarksQuery, ListHighlightsQuery,
        },
    },
    errors::LibraryApplicationError,
    ports::{
        BookFileMetadata, BookFileStore, BookRepository, BookTransaction, CoverByteStream,
        OpenedBookFile,
    },
};

pub struct BookService<R, F> {
    repository: R,
    bookfile: Arc<BookFileService<F>>,
}

impl<R, F> BookService<R, F> {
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

impl<R, F> BookService<R, F>
where
    R: BookRepository,
    F: BookFileStore,
{
    pub async fn create_book(
        &mut self,
        command: CreateBookCommand,
    ) -> Result<CreateBookOutput, LibraryApplicationError> {
        let title = BookTitle::parse(command.title)?;
        let hash = self.bookfile.parse_existing_hash(&command.hash)?;
        let file_metadata = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::Unsupported)?;
        let book_type = file_metadata.book_type();
        let book = Book::new(BookId::new(), title, BookHash::new(hash));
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

    pub async fn delete_book(
        &mut self,
        command: DeleteBookCommand,
    ) -> Result<(), LibraryApplicationError> {
        self.delete_books(DeleteBooksCommand {
            ids: vec![command.id],
        })
        .await
    }

    pub async fn delete_books(
        &mut self,
        command: DeleteBooksCommand,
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
                .mark_deleted()?;
            tx.apply_book_change(change).await?;
        }
        for mut metadata in tx.find_metadata_by_book_ids(&ids).await? {
            let change = metadata.mark_deleted()?;
            tx.apply_metadata_change(change).await?;
        }
        for mut binding in tx.list_tag_bindings(&ids).await? {
            let change = binding.mark_deleted()?;
            tx.apply_tag_binding_change(change).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn restore_book(
        &mut self,
        command: RestoreBookIdCommand,
    ) -> Result<(), LibraryApplicationError> {
        let id = BookId::parse(command.id)?;
        let mut tx = self.repository.begin_transaction().await?;
        let mut book = tx.find_by_id(&id).await?;
        if book.status() == BookStatus::Active {
            return Err(BookDomainError::NotDeleted.into());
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

    pub async fn permanently_delete_books(
        &mut self,
        command: PermanentlyDeleteBooksCommand,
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

    pub async fn list_trashed_book(&mut self) -> Result<Vec<TrashedBookOutput>, LibraryApplicationError> {
        self.repository
            .list_trashed()
            .await?
            .into_iter()
            .map(|book| {
                let BookStatus::Deleted { deleted_at } = book.status() else {
                    return Err(BookApplicationError::NotDeleted.into());
                };
                let book_type = self
                    .bookfile
                    .get_book_type(book.hash())
                    .ok_or(BookFileApplicationError::Unsupported)?;
                Ok(TrashedBookOutput {
                    book: (book, book_type).into(),
                    deleted_at: deleted_at.to_string(),
                })
            })
            .collect()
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

    pub async fn list_books(
        &mut self,
        query: GetBooksQuery,
    ) -> Result<Vec<GetBookOutput>, LibraryApplicationError> {
        let ids = query
            .ids
            .iter()
            .map(BookId::parse)
            .collect::<Result<Vec<_>, _>>()?;
        self.repository
            .list_active(&ids)
            .await?
            .into_iter()
            .map(|book| {
                let book_type = self
                    .bookfile
                    .get_book_type(book.hash())
                    .ok_or(BookFileApplicationError::Unsupported)?;
                Ok((book, book_type).into())
            })
            .collect()
    }

    pub async fn get_cover(
        &mut self,
        command: GetBookCoverCommand,
    ) -> Result<(CoverByteStream, String), LibraryApplicationError> {
        let id = BookId::parse(command.id)?;
        let book = self.repository.find_by_id(&id).await?;
        self.bookfile.download_book_cover_file(*book.hash()).await
    }
    
    pub async fn get_book_navigation(
        &mut self,
        query: GetBookNavigationQuery,
    ) -> Result<BookNavigationOutput, LibraryApplicationError> {
        let id = BookId::parse(query.id)?;
        let book = self.repository.find_by_id(&id).await?;
        if book.status() != BookStatus::Active {
            return Err(BookApplicationError::AlreadyDeleted.into());
        }
        let hash = *book.hash();
        if self.bookfile.get_book_file_metadata(&hash).is_none() {
            return Err(BookFileApplicationError::NotFound.into());
        }
        let navigation = self.bookfile.extract_book_navigation(&hash).await;
        Ok(navigation.into())
    }

    pub async fn get_book_file_info(
        &mut self,
        query: GetBookFileInfoQuery,
    ) -> Result<BookFileDescriptor, LibraryApplicationError> {
        let id = BookId::parse(query.id)?;
        let book = self.repository.find_by_id(&id).await?;
        if book.status() != BookStatus::Active {
            return Err(BookApplicationError::AlreadyDeleted.into());
        }
        let hash = *book.hash();
        let file_meta = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::NotFound)?;
        Ok(BookFileDescriptor {
            hash,
            book_type: file_meta.book_type(),
            size: file_meta.file_size(),
        })
    }

    pub async fn get_book_metadata(
        &mut self,
        query: GetBookMetadataQuery,
    ) -> Result<BookMetadataOutput, LibraryApplicationError> {
        let id = BookId::parse(query.id)?;
        let book = self.repository.find_by_id(&id).await?;
        if book.status() != BookStatus::Active {
            return Err(BookApplicationError::AlreadyDeleted.into());
        }
        let file_meta = self
            .bookfile
            .get_book_file_metadata(book.hash())
            .ok_or(BookFileApplicationError::NotFound)?;
        let book_type = file_meta.book_type();
        let file_size = file_meta.file_size();
        let page_count = file_meta.page_count().await;
        let metadata = self.repository.find_metadata_by_book_id(&id).await?;
        Ok((book, metadata, book_type, file_size, page_count).into())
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

    pub async fn open_book_file_range(
        &mut self,
        command: OpenBookFileRangeCommand,
    ) -> Result<(BookFileDescriptor, OpenedBookFile<F::Reader>), LibraryApplicationError> {
        let id = BookId::parse(command.id)?;
        let book = self.repository.find_by_id(&id).await?;
        if book.status() != BookStatus::Active {
            return Err(BookApplicationError::AlreadyDeleted.into());
        }
        let hash = *book.hash();
        let file_meta = self
            .bookfile
            .get_book_file_metadata(&hash)
            .ok_or(BookFileApplicationError::NotFound)?;
        let opened = self
            .bookfile
            .open_book_file_range(&hash, command.offset, command.length)
            .await?;
        Ok((
            BookFileDescriptor {
                hash,
                book_type: file_meta.book_type(),
                size: file_meta.file_size(),
            },
            opened,
        ))
    }

    pub async fn create_bookmark(
        &mut self,
        command: CreateBookmarkCommand,
    ) -> Result<BookmarkOutput, LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let locator = command.locator.try_into_domain()?;
        let progression = command.progression.map(BookProgression::new).transpose()?;
        let label = command.label.map(BookmarkLabel::parse).transpose()?;

        let mut tx = self.repository.begin_transaction().await?;
        let book = tx.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

        let file_meta = self
            .bookfile
            .get_book_file_metadata(book.hash())
            .ok_or(BookFileApplicationError::Unsupported)?;
        if locator.book_type() != file_meta.book_type() {
            return Err(BookApplicationError::LocatorFormatMismatch.into());
        }
        if let BookAnchor::Pdf(pdf) = &locator {
            if file_meta
                .page_count()
                .await
                .is_some_and(|count| pdf.page_index >= count)
            {
                return Err(BookApplicationError::InvalidPdfDestination.into());
            }
        }

        let existing = tx
            .list_bookmarks_by_book_and_section(&book_id, &locator.section_key())
            .await?;
        if existing.iter().any(|item| item.locator() == &locator) {
            return Err(BookmarkApplicationError::AlreadyExists.into());
        }

        let bookmark = Bookmark::new(book_id, locator, progression, label)?;
        let created = tx.create_bookmark(bookmark).await?;
        tx.commit().await?;
        Ok(created.into())
    }

    pub async fn get_bookmark(
        &mut self,
        query: GetBookmarkQuery,
    ) -> Result<BookmarkOutput, LibraryApplicationError> {
        let book_id = BookId::parse(query.book_id)?;
        let bookmark_id = BookmarkId::parse(query.bookmark_id)?;

        let book = self.repository.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

        let bookmark = self.repository.find_bookmark_by_id(&bookmark_id).await?;
        if bookmark.book_id() != &book_id {
            return Err(BookmarkApplicationError::NotFound.into());
        }
        Ok(bookmark.into())
    }

    pub async fn list_bookmarks(
        &mut self,
        query: ListBookmarksQuery,
    ) -> Result<Vec<BookmarkOutput>, LibraryApplicationError> {
        let book_id = BookId::parse(query.book_id)?;
        let section = parse_section_filter(query.href, query.page_index)?;

        let book = self.repository.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

        let file_meta = self
            .bookfile
            .get_book_file_metadata(book.hash())
            .ok_or(BookFileApplicationError::Unsupported)?;
        if let Some(section_key) = &section {
            ensure_section_matches_book_type(section_key, file_meta.book_type())?;
        }

        let mut bookmarks = match section {
            Some(section_key) => {
                self.repository
                    .list_bookmarks_by_book_and_section(&book_id, &section_key)
                    .await?
            }
            None => self.repository.list_bookmarks_by_book(&book_id).await?,
        };
        bookmarks.sort_by(|a, b| {
            (a.created_at(), a.id().as_uuid()).cmp(&(b.created_at(), b.id().as_uuid()))
        });
        Ok(bookmarks.into_iter().map(Into::into).collect())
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

    pub async fn delete_bookmark(
        &mut self,
        command: DeleteBookmarkCommand,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let bookmark_id = BookmarkId::parse(command.bookmark_id)?;

        let mut tx = self.repository.begin_transaction().await?;
        let book = tx.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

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
        let book = tx.find_by_id(book_id).await?;
        ensure_active_book(&book)?;

        let mut bookmark = tx.find_bookmark_by_id(bookmark_id).await?;
        if bookmark.book_id() != book_id {
            return Err(BookmarkApplicationError::NotFound.into());
        }
        let change = bookmark.set_label(label)?;
        tx.apply_bookmark_change(change).await?;
        tx.commit().await?;
        Ok(bookmark.into())
    }

    pub async fn create_highlight(
        &mut self,
        command: CreateHighlightCommand,
    ) -> Result<HighlightOutput, LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let locator = command.locator.try_into_domain()?;
        let progression = command.progression.map(BookProgression::new).transpose()?;
        let quote = SpanQuote::parse(command.quote)?;
        let appearance = command.appearance.try_into_domain()?;

        let mut tx = self.repository.begin_transaction().await?;
        let book = tx.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

        let file_meta = self
            .bookfile
            .get_book_file_metadata(book.hash())
            .ok_or(BookFileApplicationError::Unsupported)?;
        if locator.book_type() != file_meta.book_type() {
            return Err(BookApplicationError::LocatorFormatMismatch.into());
        }
        if let BookAnchor::Pdf(pdf) = &locator {
            if let Some(count) = file_meta.page_count().await
                && (pdf.page_index >= count
                    || pdf
                        .target
                        .extra_pages()
                        .iter()
                        .any(|extra| extra.page_index() >= count))
            {
                return Err(BookApplicationError::InvalidPdfSelection.into());
            }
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

        let span = BookSpan::new_highlight(book_id, locator, progression, quote, appearance)?;
        let created = tx.create_span(span).await?;
        tx.commit().await?;
        Ok(HighlightOutput::try_from_span(created).expect("created highlight has appearance"))
    }

    pub async fn get_highlight(
        &mut self,
        query: GetHighlightQuery,
    ) -> Result<HighlightOutput, LibraryApplicationError> {
        let book_id = BookId::parse(query.book_id)?;
        let span_id = BookSpanId::parse(query.highlight_id)?;

        let book = self.repository.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

        let span = self.repository.find_span_by_id(&span_id).await?;
        if span.book_id() != &book_id {
            return Err(HighlightApplicationError::NotFound.into());
        }
        HighlightOutput::try_from_span(span)
            .ok_or_else(|| HighlightApplicationError::NotFound.into())
    }

    pub async fn list_highlights(
        &mut self,
        query: ListHighlightsQuery,
    ) -> Result<Vec<HighlightOutput>, LibraryApplicationError> {
        let book_id = BookId::parse(query.book_id)?;
        let section = parse_section_filter(query.href, query.page_index)?;

        let book = self.repository.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

        let file_meta = self
            .bookfile
            .get_book_file_metadata(book.hash())
            .ok_or(BookFileApplicationError::Unsupported)?;
        if let Some(section_key) = &section {
            ensure_section_matches_book_type(section_key, file_meta.book_type())?;
        }

        let mut spans = match section {
            Some(section_key) => {
                self.repository
                    .list_spans_by_book_and_section(&book_id, &section_key)
                    .await?
            }
            None => self.repository.list_spans_by_book(&book_id).await?,
        };
        spans.sort_by(|a, b| {
            (a.created_at(), a.id().as_uuid()).cmp(&(b.created_at(), b.id().as_uuid()))
        });
        Ok(spans
            .into_iter()
            .filter_map(HighlightOutput::try_from_span)
            .collect())
    }

    pub async fn change_highlight_appearance(
        &mut self,
        command: ChangeHighlightAppearanceCommand,
    ) -> Result<HighlightOutput, LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let span_id = BookSpanId::parse(command.highlight_id)?;
        let new_appearance = command.appearance.try_into_domain()?;

        let mut tx = self.repository.begin_transaction().await?;
        let book = tx.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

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

        let change = span.change_appearance(new_appearance)?;
        tx.apply_span_change(change).await?;
        tx.commit().await?;
        Ok(HighlightOutput::try_from_span(span).expect("updated highlight has appearance"))
    }

    pub async fn delete_highlight(
        &mut self,
        command: DeleteHighlightCommand,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let span_id = BookSpanId::parse(command.highlight_id)?;

        let mut tx = self.repository.begin_transaction().await?;
        let book = tx.find_by_id(&book_id).await?;
        ensure_active_book(&book)?;

        let span = tx.find_span_by_id(&span_id).await?;
        if span.book_id() != &book_id || !span.is_highlight() {
            return Err(HighlightApplicationError::NotFound.into());
        }

        tx.delete_span(span.id()).await?;
        tx.commit().await?;
        Ok(())
    }
}

fn ensure_active_book(book: &Book) -> Result<(), LibraryApplicationError> {
    if book.status() != BookStatus::Active {
        return Err(BookApplicationError::AlreadyDeleted.into());
    }
    Ok(())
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
