#[derive(Debug)]
pub struct GetBooksQuery {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GetBookNavigationQuery {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct GetBookFileInfoQuery {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct GetBookMetadataQuery {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct GetBookmarkQuery {
    pub book_id: String,
    pub bookmark_id: String,
}

#[derive(Debug, Clone)]
pub struct ListBookmarksQuery {
    pub book_id: String,
    pub href: Option<String>,
    pub page_index: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct GetHighlightQuery {
    pub book_id: String,
    pub highlight_id: String,
}

#[derive(Debug, Clone)]
pub struct ListHighlightsQuery {
    pub book_id: String,
    pub href: Option<String>,
    pub page_index: Option<u32>,
}
