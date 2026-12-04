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
