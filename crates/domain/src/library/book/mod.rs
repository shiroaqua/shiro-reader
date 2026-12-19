//! Book aggregate (`L1: domain::library::book`).

pub mod entity;
pub mod metadata;
pub mod published_date;
pub mod value_objects;

pub use entity::{BookMetadataSnapshot, BookSnapshot};
pub use metadata::{
    BookAuthor, BookDescription, BookIdentifier, BookLanguage, BookPublisher, BookSubtitle,
    MAX_BOOK_AUTHORS,
};
pub use published_date::BookPublishedDate;
pub use value_objects::{BookId, BookTitle, BookType, FileSize, PageCount};
