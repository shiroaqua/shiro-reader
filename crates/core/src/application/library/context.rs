use std::sync::Arc;

use crate::application::library::{
    book::{
        file::service::BookFileService,
        service::{BookCommandService, BookQueryService},
    },
    ports::{BookFileStore, BookRepository, TagRepository},
    tag::service::{TagCommandService, TagQueryService},
};

/// Transport-neutral library facade combining book, tag, and book-file services.
///
/// Both the standalone local client runtime and the multi-user server runtime
/// assemble a `LibraryContext` without depending on HTTP extractors or IPC details.
pub struct LibraryContext<B, T, F> {
    db: toasty::Db,
    books: B,
    tags: T,
    book_files: Arc<BookFileService<F>>,
}

impl<B: Clone, T: Clone, F> Clone for LibraryContext<B, T, F> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            books: self.books.clone(),
            tags: self.tags.clone(),
            book_files: Arc::clone(&self.book_files),
        }
    }
}

impl<B, T, F> LibraryContext<B, T, F>
where
    B: BookRepository,
    T: TagRepository,
    F: BookFileStore,
{
    pub fn new(db: toasty::Db, books: B, tags: T, book_files: Arc<BookFileService<F>>) -> Self {
        Self {
            db,
            books,
            tags,
            book_files,
        }
    }

    pub fn book_command_service(&self) -> BookCommandService<B, F> {
        BookCommandService::new(self.books.clone(), Arc::clone(&self.book_files))
    }

    pub fn book_query_service(&self) -> BookQueryService<F> {
        BookQueryService::new(self.db.clone(), Arc::clone(&self.book_files))
    }

    pub fn tag_command_service(&self) -> TagCommandService<T> {
        TagCommandService::new(self.tags.clone())
    }

    pub fn tag_query_service(&self) -> TagQueryService {
        TagQueryService::new(self.db.clone())
    }

    pub fn book_file_service(&self) -> &Arc<BookFileService<F>> {
        &self.book_files
    }
}
