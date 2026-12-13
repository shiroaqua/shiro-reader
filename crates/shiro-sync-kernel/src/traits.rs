use shiro_domain::{BookId, BookTitle, BookType, ContentHash, FileSize, GroupId, TagId};

/// Zero-I/O, synchronous, statically dispatched CAS witness lookup interface
/// (clients pass `&LocalCasRegistry`, servers pass `&CasRegistry`).
pub trait CasLookup {
    fn lookup(&self, hash: ContentHash) -> Option<(BookType, FileSize)>;
}

/// Rule D-4(2): Zero-I/O dynamic cascading slice expansion lookup interface
/// (statically dispatched via `&impl FootprintTopologyLookup`).
pub trait FootprintTopologyLookup {
    /// Returns `(BookId, BookTitle)` directory tuples for all live books in `group_id`
    /// (`None` for the root layer).
    fn live_books_in_group(&self, group_id: Option<GroupId>) -> Vec<(BookId, BookTitle)>;

    /// Returns `(group_id, title)` for a live book, or `None` if not present.
    fn book_group_and_title(&self, book_id: BookId) -> Option<(Option<GroupId>, BookTitle)>;

    /// Returns all live `BookId`s bound to `tag_id` (supporting `DeleteTag` cascade).
    fn live_book_ids_with_tag(&self, tag_id: TagId) -> Vec<BookId>;
}
