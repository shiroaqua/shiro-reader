use crate::application::library::book::dto::{
    BookmarkLocatorDto, HighlightAppearanceDto, HighlightLocatorDto,
};

#[derive(Debug)]
pub struct AddBookCommand {
    pub title: String,
    pub file_hash: String,
}

#[derive(Debug)]
pub struct ArchiveBookCommand {
    pub id: String,
}

#[derive(Debug)]
pub struct ArchiveBooksCommand {
    pub ids: Vec<String>,
}

#[derive(Debug)]
pub struct RestoreBookCommand {
    pub id: String,
}

#[derive(Debug)]
pub struct PurgeArchivedBooksCommand {
    pub ids: Vec<String>,
}

#[derive(Debug)]
pub struct RenameBookCommand {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct EditBookMetadataCommand {
    pub id: String,
    pub subtitle: String,
    pub authors: Vec<String>,
    pub publisher: String,
    pub published_date: String,
    pub language: String,
    pub description: String,
    pub identifier: String,
}

#[derive(Debug, Clone)]
pub struct AddBookmarkCommand {
    pub book_id: String,
    pub locator: BookmarkLocatorDto,
    pub progression: Option<f64>,
    pub label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ChangeBookmarkLabelCommand {
    pub book_id: String,
    pub bookmark_id: String,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct ClearBookmarkLabelCommand {
    pub book_id: String,
    pub bookmark_id: String,
}

#[derive(Debug, Clone)]
pub struct RemoveBookmarkCommand {
    pub book_id: String,
    pub bookmark_id: String,
}

#[derive(Debug, Clone)]
pub struct AddHighlightCommand {
    pub book_id: String,
    pub locator: HighlightLocatorDto,
    pub progression: Option<f64>,
    pub quote: String,
    pub appearance: HighlightAppearanceDto,
}

#[derive(Debug, Clone)]
pub struct RestyleHighlightCommand {
    pub book_id: String,
    pub highlight_id: String,
    pub appearance: HighlightAppearanceDto,
}

#[derive(Debug, Clone)]
pub struct RemoveHighlightCommand {
    pub book_id: String,
    pub highlight_id: String,
}
