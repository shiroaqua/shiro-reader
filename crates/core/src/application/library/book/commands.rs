use uuid::Uuid;

use crate::application::library::book::dto::{
    BookmarkLocatorDto, HighlightAppearanceDto, HighlightLocatorDto,
};

#[derive(Debug)]
pub struct AddBookCommand {
    pub(crate) id: String,
    pub title: String,
    pub file_hash: String,
}

impl AddBookCommand {
    pub fn new(title: String, file_hash: String) -> Self {
        Self::new_with_id(Uuid::now_v7().to_string(), title, file_hash)
    }

    pub fn new_with_id(id: String, title: String, file_hash: String) -> Self {
        Self {
            id,
            title,
            file_hash,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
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
    pub(crate) id: String,
    pub book_id: String,
    pub locator: BookmarkLocatorDto,
    pub progression: Option<f64>,
    pub label: Option<String>,
}

impl AddBookmarkCommand {
    pub fn new(
        book_id: String,
        locator: BookmarkLocatorDto,
        progression: Option<f64>,
        label: Option<String>,
    ) -> Self {
        Self::new_with_id(
            Uuid::now_v7().to_string(),
            book_id,
            locator,
            progression,
            label,
        )
    }

    pub fn new_with_id(
        id: String,
        book_id: String,
        locator: BookmarkLocatorDto,
        progression: Option<f64>,
        label: Option<String>,
    ) -> Self {
        Self {
            id,
            book_id,
            locator,
            progression,
            label,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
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
    pub(crate) id: String,
    pub book_id: String,
    pub locator: HighlightLocatorDto,
    pub progression: Option<f64>,
    pub quote: String,
    pub appearance: HighlightAppearanceDto,
}

impl AddHighlightCommand {
    pub fn new(
        book_id: String,
        locator: HighlightLocatorDto,
        progression: Option<f64>,
        quote: String,
        appearance: HighlightAppearanceDto,
    ) -> Self {
        Self::new_with_id(
            Uuid::now_v7().to_string(),
            book_id,
            locator,
            progression,
            quote,
            appearance,
        )
    }

    pub fn new_with_id(
        id: String,
        book_id: String,
        locator: HighlightLocatorDto,
        progression: Option<f64>,
        quote: String,
        appearance: HighlightAppearanceDto,
    ) -> Self {
        Self {
            id,
            book_id,
            locator,
            progression,
            quote,
            appearance,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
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
