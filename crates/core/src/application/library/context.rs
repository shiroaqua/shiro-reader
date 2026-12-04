use std::sync::Arc;

use crate::application::library::{
    book::{
        file::service::BookFileService,
        service::{BookCommandService, BookQueryService},
    },
    ports::{BookFileStore, BookRepository, InvalidationSink, NoopInvalidationSink, TagRepository},
    scheduler::{LibrarySchedulerHandle, SchedulerActor},
    tag::service::{TagCommandService, TagQueryService},
};

/// Transport-neutral library facade combining book, tag, and book-file services.
///
/// Both the standalone local client runtime and the multi-user server runtime
/// assemble a `LibraryContext` without depending on HTTP extractors or IPC details.
pub struct LibraryContext<B, T, F, S = NoopInvalidationSink> {
    db: toasty::Db,
    books: B,
    tags: T,
    book_files: Arc<BookFileService<F, S>>,
    invalidation_sink: S,
}

impl<B: Clone, T: Clone, F, S: Clone> Clone for LibraryContext<B, T, F, S> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            books: self.books.clone(),
            tags: self.tags.clone(),
            book_files: Arc::clone(&self.book_files),
            invalidation_sink: self.invalidation_sink.clone(),
        }
    }
}

impl<B, T, F> LibraryContext<B, T, F, NoopInvalidationSink>
where
    B: BookRepository,
    T: TagRepository,
    F: BookFileStore,
{
    pub fn new(
        db: toasty::Db,
        books: B,
        tags: T,
        book_files: Arc<BookFileService<F, NoopInvalidationSink>>,
    ) -> Self {
        Self::with_invalidation_sink(db, books, tags, book_files, NoopInvalidationSink)
    }
}

impl<B, T, F> LibraryContext<B, T, F, LibrarySchedulerHandle>
where
    B: BookRepository,
    T: TagRepository,
    F: BookFileStore + Send + Sync + 'static,
{
    /// Assembles a `LibraryContext` wired to a newly spawned background `SchedulerActor`.
    pub fn with_scheduler(
        db: toasty::Db,
        books: B,
        tags: T,
        storage: F,
    ) -> (Self, tokio::task::JoinHandle<()>) {
        let (scheduler, command_rx) = LibrarySchedulerHandle::channel();
        let book_files = Arc::new(BookFileService::with_invalidation_sink(
            storage,
            scheduler.weak_clone(),
        ));
        let actor = SchedulerActor::new(
            command_rx,
            BookQueryService::new(db.clone(), Arc::clone(&book_files)),
            TagQueryService::new(db.clone()),
        );
        let scheduler_task = tokio::spawn(actor.run());
        let context = Self::with_invalidation_sink(db, books, tags, book_files, scheduler);
        (context, scheduler_task)
    }

    pub fn scheduler(&self) -> &LibrarySchedulerHandle {
        &self.invalidation_sink
    }
}

impl<B, T, F, S> LibraryContext<B, T, F, S>
where
    B: BookRepository,
    T: TagRepository,
    F: BookFileStore,
    S: InvalidationSink,
{
    pub fn with_invalidation_sink(
        db: toasty::Db,
        books: B,
        tags: T,
        book_files: Arc<BookFileService<F, S>>,
        invalidation_sink: S,
    ) -> Self {
        Self {
            db,
            books,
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
