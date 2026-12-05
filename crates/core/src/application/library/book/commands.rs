use crate::{
    application::library::book::dto::{
        BookmarkLocatorDto, HighlightAppearanceDto, HighlightLocatorDto,
    },
    domain::library::book::value_objects::BookType,
};

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum BookCommand {
    Add { id: String, title: String, file_hash: String, group_id: Option<String> },
    RegisterCloud { id: String, title: String, file_hash: String, book_type: BookType, file_size: u64, page_count: Option<u32>, group_id: Option<String>, subtitle: Option<String>, authors: Vec<String>, publisher: Option<String>, published_date: Option<String>, language: Option<String>, description: Option<String>, identifier: Option<String> },
    MoveToGroup { book_ids: Vec<String>, group_id: Option<String> },
    MarkCloudSynced { id: String },
    MarkLocalOnly { id: String },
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
