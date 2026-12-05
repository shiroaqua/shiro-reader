use crate::application::library::book::dto::{
    BookmarkLocatorDto, HighlightAppearanceDto, HighlightLocatorDto,
};

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum BookCommand {
    Add { id: String, title: String, file_hash: String, group_id: Option<String> },
    MoveToGroup { book_ids: Vec<String>, group_id: Option<String> },
    Archive { ids: Vec<String> },
    Restore { id: String },
    PurgeArchived { ids: Vec<String> },
    Rename { id: String, title: String },
    EditMetadata { id: String, subtitle: String, authors: Vec<String>, publisher: String, published_date: String, language: String, description: String, identifier: String },
    AddBookmark { id: String, book_id: String, locator: BookmarkLocatorDto, progression: Option<f64>, label: Option<String> },
    ChangeBookmarkLabel { book_id: String, bookmark_id: String, label: String },
    ClearBookmarkLabel { book_id: String, bookmark_id: String },
    RemoveBookmark { book_id: String, bookmark_id: String },
    AddHighlight { id: String, book_id: String, locator: HighlightLocatorDto, progression: Option<f64>, quote: String, appearance: HighlightAppearanceDto },
    RestyleHighlight { book_id: String, highlight_id: String, appearance: HighlightAppearanceDto },
    RemoveHighlight { book_id: String, highlight_id: String },
}
