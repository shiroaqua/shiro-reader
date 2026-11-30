use crate::library::book::dto::{
    BookmarkLocatorDto, HighlightAppearanceDto, HighlightLocatorDto,
};

#[derive(Debug)]
pub struct CreateBookCommand {
    pub title: String,
    pub hash: String,
}

#[derive(Debug)]
pub struct DeleteBookCommand {
    pub id: String,
}

#[derive(Debug)]
pub struct DeleteBooksCommand {
    pub ids: Vec<String>,
}

#[derive(Debug)]
pub struct RestoreBookIdCommand {
    pub id: String,
}

#[derive(Debug)]
pub struct PermanentlyDeleteBooksCommand {
    pub ids: Vec<String>,
}

#[derive(Debug)]
pub struct RenameBookCommand {
    pub id: String,
    pub title: String,
}

#[derive(Debug)]
pub struct GetBookCoverCommand {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct OpenBookFileRangeCommand {
    pub id: String,
    pub offset: u64,
    pub length: Option<u64>,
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
pub struct CreateBookmarkCommand {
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
pub struct DeleteBookmarkCommand {
    pub book_id: String,
    pub bookmark_id: String,
}

#[derive(Debug, Clone)]
pub struct CreateHighlightCommand {
    pub book_id: String,
    pub locator: HighlightLocatorDto,
    pub progression: Option<f64>,
    pub quote: String,
    pub appearance: HighlightAppearanceDto,
}

#[derive(Debug, Clone)]
pub struct ChangeHighlightAppearanceCommand {
    pub book_id: String,
    pub highlight_id: String,
    pub appearance: HighlightAppearanceDto,
}

#[derive(Debug, Clone)]
pub struct DeleteHighlightCommand {
    pub book_id: String,
    pub highlight_id: String,
}
