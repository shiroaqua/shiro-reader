use std::sync::Arc;

use crate::application::library::{
    book::{
        file::service::BookFileService,
        service::{BookCommandService, BookQueryService},
    },
    group::service::{GroupCommandService, GroupQueryService},
    ports::{
        BookFileStore, BookRepository, GroupRepository, InvalidationSink, NoopInvalidationSink,
        TagRepository,
    },
    tag::service::{TagCommandService, TagQueryService},
};

/// Transport-neutral library facade combining book, group, tag, and book-file services.
///
/// Both the standalone local client runtime and the multi-user server runtime
/// assemble a `LibraryContext` without depending on HTTP extractors or IPC details.
pub struct LibraryContext<B, G, T, F, S = NoopInvalidationSink> {
    db: toasty::Db,
    books: B,
    groups: G,
    tags: T,
    book_files: Arc<BookFileService<F, S>>,
    invalidation_sink: S,
}

impl<B: Clone, G: Clone, T: Clone, F, S: Clone> Clone for LibraryContext<B, G, T, F, S> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            books: self.books.clone(),
            groups: self.groups.clone(),
            tags: self.tags.clone(),
            book_files: Arc::clone(&self.book_files),
            invalidation_sink: self.invalidation_sink.clone(),
        }
    }
}

impl<B, G, T, F> LibraryContext<B, G, T, F, NoopInvalidationSink>
where
    B: BookRepository,
    G: GroupRepository,
    T: TagRepository,
    F: BookFileStore,
{
    pub fn new(
        db: toasty::Db,
        books: B,
        groups: G,
        tags: T,
        book_files: Arc<BookFileService<F, NoopInvalidationSink>>,
    ) -> Self {
        Self::with_invalidation_sink(db, books, groups, tags, book_files, NoopInvalidationSink)
    }
}

impl<B, G, T, F, S> LibraryContext<B, G, T, F, S>
where
    B: BookRepository,
    G: GroupRepository,
    T: TagRepository,
    F: BookFileStore,
    S: InvalidationSink,
{
    pub fn with_invalidation_sink(
        db: toasty::Db,
        books: B,
        groups: G,
        tags: T,
        book_files: Arc<BookFileService<F, S>>,
        invalidation_sink: S,
    ) -> Self {
        Self {
            db,
            books,
            groups,
            tags,
            book_files,
            invalidation_sink,
        }
    }

    pub fn book_command_service(&self) -> BookCommandService<'_, B, F, S> {
        BookCommandService::with_invalidation_sink(
            &self.books,
            &self.book_files,
            &self.invalidation_sink,
        )
    }

    pub fn book_query_service(&self) -> BookQueryService<F, S> {
        BookQueryService::new(self.db.clone(), Arc::clone(&self.book_files))
    }

    pub fn group_command_service(&self) -> GroupCommandService<'_, G, S> {
        GroupCommandService::with_invalidation_sink(&self.groups, &self.invalidation_sink)
    }

    pub fn group_query_service(&self) -> GroupQueryService {
        GroupQueryService::new(self.db.clone())
    }

    pub fn tag_command_service(&self) -> TagCommandService<'_, T, S> {
        TagCommandService::with_invalidation_sink(&self.tags, &self.invalidation_sink)
    }

    pub fn tag_query_service(&self) -> TagQueryService {
        TagQueryService::new(self.db.clone())
    }

    pub fn book_file_service(&self) -> &Arc<BookFileService<F, S>> {
        &self.book_files
    }

    pub fn invalidation_sink(&self) -> &S {
        &self.invalidation_sink
    }
}
