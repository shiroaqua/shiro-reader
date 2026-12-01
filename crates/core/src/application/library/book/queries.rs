#[derive(Debug)]
pub struct GetBooksQuery {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GetBookCoverQuery {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct GetBookNavigationQuery {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct GetBookFileDescriptorQuery {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct OpenBookFileRangeQuery {
    pub id: String,
    pub offset: u64,
    pub length: Option<u64>,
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
