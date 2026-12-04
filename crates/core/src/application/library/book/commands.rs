use uuid::Uuid;

use crate::{
    application::library::book::dto::{
        BookmarkLocatorDto, HighlightAppearanceDto, HighlightLocatorDto,
    },
    domain::library::book::value_objects::BookType,
};

#[derive(Debug, Clone)]
pub struct AddBookCommand {
    pub id: String,
    pub title: String,
    pub file_hash: String,
    pub group_id: Option<String>,
}

impl AddBookCommand {
    pub fn new(title: String, file_hash: String) -> Self {
        Self::with_id(Uuid::now_v7().to_string(), title, file_hash)
    }

    pub fn with_id(id: String, title: String, file_hash: String) -> Self {
        Self {
            id,
            title,
            file_hash,
            group_id: None,
        }
    }

    pub fn with_group_id(mut self, group_id: Option<String>) -> Self {
        self.group_id = group_id;
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Debug, Clone)]
pub struct RegisterCloudBookCommand {
    pub id: String,
    pub title: String,
    pub file_hash: String,
    pub book_type: BookType,
    pub file_size: u64,
    pub page_count: Option<u32>,
    pub group_id: Option<String>,
    pub subtitle: Option<String>,
    pub authors: Vec<String>,
    pub publisher: Option<String>,
    pub published_date: Option<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub identifier: Option<String>,
}

impl RegisterCloudBookCommand {
    pub fn new(
        title: String,
        file_hash: String,
        book_type: BookType,
        file_size: u64,
        page_count: Option<u32>,
    ) -> Self {
        Self::with_id(
            Uuid::now_v7().to_string(),
            title,
            file_hash,
            book_type,
            file_size,
            page_count,
        )
    }

    pub fn with_id(
        id: String,
        title: String,
        file_hash: String,
        book_type: BookType,
        file_size: u64,
        page_count: Option<u32>,
    ) -> Self {
        Self {
            id,
            title,
            file_hash,
            book_type,
            file_size,
            page_count,
            group_id: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        }
    }

    pub fn with_group_id(mut self, group_id: Option<String>) -> Self {
        self.group_id = group_id;
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Debug, Clone)]
pub struct MoveBooksToGroupCommand {
    pub book_ids: Vec<String>,
    pub group_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MarkBookCloudSyncedCommand {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct MarkBookLocalOnlyCommand {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct ArchiveBookCommand {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct ArchiveBooksCommand {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RestoreBookCommand {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct PurgeArchivedBooksCommand {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone)]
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
    pub id: String,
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
        Self::with_id(
            Uuid::now_v7().to_string(),
            book_id,
            locator,
            progression,
            label,
        )
    }

    pub fn with_id(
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
    pub id: String,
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
        Self::with_id(
            Uuid::now_v7().to_string(),
            book_id,
            locator,
            progression,
            quote,
            appearance,
        )
    }

    pub fn with_id(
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
