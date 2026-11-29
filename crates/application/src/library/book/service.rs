use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use shiro_domain::library::{
    book::{
        entity::{Book, BookMetadata, BookMetadataChange, Bookmark},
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
            ChangeBookAuthorsCommand, ChangeBookDescriptionCommand, ChangeBookIdentifierCommand,
            ChangeBookLanguageCommand, ChangeBookPublishedDateCommand, ChangeBookPublisherCommand,
            ChangeBookSubtitleCommand, ChangeBookmarkLabelCommand,
            ChangeHighlightAppearanceCommand, ClearBookAuthorsCommand, ClearBookDescriptionCommand,
            ClearBookIdentifierCommand, ClearBookLanguageCommand, ClearBookPublishedDateCommand,
            ClearBookPublisherCommand, ClearBookSubtitleCommand, ClearBookmarkLabelCommand,
            CreateBookCommand, CreateBookmarkCommand, CreateHighlightCommand, DeleteBookCommand,
            DeleteBookmarkCommand, DeleteBooksCommand, DeleteHighlightCommand, GetBookCoverCommand,
            OpenBookFileRangeCommand, PermanentlyDeleteBooksCommand,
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
    ports::{BookFileStore, BookRepository, BookTransaction, CoverByteStream, OpenedBookFile},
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

macro_rules! book_metadata_mutations {
    (
        $(
            $field:ident : {
                change: $change_fn:ident($change_cmd:ty) via $parse:path => $domain_change:ident,
                clear: $clear_fn:ident($clear_cmd:ty) => $domain_clear:ident $(,)?
            }
        ),* $(,)?
    ) => {
        $(
            pub async fn $change_fn(
                &mut self,
                command: $change_cmd,
            ) -> Result<(), LibraryApplicationError> {
                let id = BookId::parse(command.id)?;
                let value = $parse(command.$field)?;
                self.mutate_book_metadata(id, |metadata| metadata.$domain_change(value))
                    .await
            }

            pub async fn $clear_fn(
                &mut self,
                command: $clear_cmd,
            ) -> Result<(), LibraryApplicationError> {
                let id = BookId::parse(command.id)?;
                self.mutate_book_metadata(id, BookMetadata::$domain_clear)
                    .await
            }
        )*
    };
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
        let file_type = self
            .bookfile
            .get_book_type(&hash)
            .ok_or(BookFileApplicationError::Unsupported)?;
        let file_metadata = self.bookfile.extract_book_file_metadata(&hash).await;
        let book = Book::new(BookId::new(), title, BookHash::new(hash));
        let metadata = BookMetadata::new(
            book.id().clone(),
            file_metadata.subtitle,
            file_metadata.authors,
            file_metadata.publisher,
            file_metadata.published_date,
            file_metadata.language,
            file_metadata.description,
            file_metadata.identifier,
        );
        let mut tx = self.repository.begin_transaction().await?;
        let book = tx.create_book(book).await?;
        let _ = tx.create_metadata(metadata).await?;
        tx.commit().await?;

        Ok((book, file_type).into())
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
                let file_type = self
                    .bookfile
                    .get_book_type(book.hash())
                    .ok_or(BookFileApplicationError::Unsupported)?;
                Ok(TrashedBookOutput {
                    book: (book, file_type).into(),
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
                let file_type = self
                    .bookfile
                    .get_book_type(book.hash())
                    .ok_or(BookFileApplicationError::Unsupported)?;
                Ok((book, file_type).into())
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
        if self.bookfile.get_book_file_info(&hash).is_none() {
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
        let file_info = self
            .bookfile
            .get_book_file_info(&hash)
            .ok_or(BookFileApplicationError::NotFound)?;
        Ok(BookFileDescriptor {
            hash,
            file_type: file_info.book_type,
            size: file_info.file_size,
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
        let file_info = self
            .bookfile
            .get_book_file_info(book.hash())
            .ok_or(BookFileApplicationError::NotFound)?;
        let file_metadata = self.bookfile.extract_book_file_metadata(book.hash()).await;
        let metadata = self.repository.find_metadata_by_book_id(&id).await?;
        Ok((book, metadata, file_info, file_metadata).into())
    }

    async fn mutate_book_metadata(
        &mut self,
        id: BookId,
        mutate: impl for<'a> FnOnce(
            &'a mut BookMetadata,
        ) -> Result<BookMetadataChange<'a>, BookMetadataDomainError>,
    ) -> Result<(), LibraryApplicationError> {
        let mut tx = self.repository.begin_transaction().await?;
        let mut metadata = tx.find_metadata_by_book_id(&id).await?;
        let change = mutate(&mut metadata)?;
        tx.apply_metadata_change(change).await?;
        tx.commit().await?;
        Ok(())
    }

    book_metadata_mutations! {
        subtitle: {
            change: change_book_subtitle(ChangeBookSubtitleCommand)
                via BookSubtitle::parse => change_subtitle,
            clear: clear_book_subtitle(ClearBookSubtitleCommand) => clear_subtitle,
        },
        authors: {
            change: change_book_authors(ChangeBookAuthorsCommand)
                via BookAuthor::parse_list => change_authors,
            clear: clear_book_authors(ClearBookAuthorsCommand) => clear_authors,
        },
        publisher: {
            change: change_book_publisher(ChangeBookPublisherCommand)
                via BookPublisher::parse => change_publisher,
            clear: clear_book_publisher(ClearBookPublisherCommand) => clear_publisher,
        },
        published_date: {
            change: change_book_published_date(ChangeBookPublishedDateCommand)
                via BookPublishedDate::parse => change_published_date,
            clear: clear_book_published_date(ClearBookPublishedDateCommand)
                => clear_published_date,
        },
        language: {
            change: change_book_language(ChangeBookLanguageCommand)
                via BookLanguage::parse => change_language,
            clear: clear_book_language(ClearBookLanguageCommand) => clear_language,
        },
        description: {
            change: change_book_description(ChangeBookDescriptionCommand)
                via BookDescription::parse => change_description,
            clear: clear_book_description(ClearBookDescriptionCommand) => clear_description,
        },
        identifier: {
            change: change_book_identifier(ChangeBookIdentifierCommand)
                via BookIdentifier::parse => change_identifier,
            clear: clear_book_identifier(ClearBookIdentifierCommand) => clear_identifier,
        },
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
        let file_info = self
            .bookfile
            .get_book_file_info(&hash)
            .ok_or(BookFileApplicationError::NotFound)?;
        let opened = self
            .bookfile
            .open_book_file_range(&hash, command.offset, command.length)
            .await?;
        Ok((
            BookFileDescriptor {
                hash,
                file_type: file_info.book_type,
                size: file_info.file_size,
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

        let file_info = self
            .bookfile
            .get_book_file_info(book.hash())
            .ok_or(BookFileApplicationError::Unsupported)?;
        if locator.file_type() != file_info.book_type {
            return Err(BookApplicationError::LocatorFormatMismatch.into());
        }
        if let BookAnchor::Pdf(pdf) = &locator {
            let file_metadata = self.bookfile.extract_book_file_metadata(book.hash()).await;
            if file_metadata
                .page_count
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

        let file_info = self
            .bookfile
            .get_book_file_info(book.hash())
            .ok_or(BookFileApplicationError::Unsupported)?;
        if let Some(section_key) = &section {
            ensure_section_matches_file_type(section_key, file_info.book_type)?;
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

        let file_info = self
            .bookfile
            .get_book_file_info(book.hash())
            .ok_or(BookFileApplicationError::Unsupported)?;
        if locator.file_type() != file_info.book_type {
            return Err(BookApplicationError::LocatorFormatMismatch.into());
        }
        if let BookAnchor::Pdf(pdf) = &locator {
            let file_metadata = self.bookfile.extract_book_file_metadata(book.hash()).await;
            if let Some(count) = file_metadata.page_count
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

        let file_info = self
            .bookfile
            .get_book_file_info(book.hash())
            .ok_or(BookFileApplicationError::Unsupported)?;
        if let Some(section_key) = &section {
            ensure_section_matches_file_type(section_key, file_info.book_type)?;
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

fn ensure_section_matches_file_type(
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
