use std::collections::BTreeMap;

use shiro_domain::{
    AnnotationId, BookId, BookMetadataSnapshot, BookSnapshot, BookSpanSnapshot, BookTagSnapshot,
    BookTitle, BookmarkId, BookmarkSnapshot, GroupId, GroupSnapshot, SpanId, TagId, TagSnapshot,
};
use shiro_protocol::Hlc;

use crate::{AttrClearScope, AttrKey, RichGroupTombstone, TagTombstone, Tombstone};

/// Input business-slice snapshot for the isomorphic sync kernel
/// (flat `BTreeMap` layout, zero ORM scalars).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DomainSliceSnapshot {
    pub books: BTreeMap<BookId, BookSnapshot>,
    /// Rule D-4(1) / Rule D-5(3)(c): 3-column live book directory view
    /// `(book_id -> (group_id, title))`.
    pub book_directory: BTreeMap<BookId, (Option<GroupId>, BookTitle)>,
    pub book_metadata: BTreeMap<BookId, BookMetadataSnapshot>,
    pub groups: BTreeMap<GroupId, GroupSnapshot>,
    pub tags: BTreeMap<TagId, TagSnapshot>,
    pub book_tags: BTreeMap<(BookId, TagId), BookTagSnapshot>,
    pub bookmarks: BTreeMap<BookmarkId, BookmarkSnapshot>,
    pub spans: BTreeMap<SpanId, BookSpanSnapshot>,
}

impl DomainSliceSnapshot {
    /// Applies a `SliceMutation` in-memory to advance multi-command folds (`Q_replay`).
    pub fn apply_mutation(&mut self, mutation: &SliceMutation) {
        let _ = (self, mutation);
        todo!()
    }
}

/// Flat attribute HLC watermark map supporting deterministic `HlcDelta` folds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttrHlcMap {
    entries: BTreeMap<AttrKey, Hlc>,
}

impl AttrHlcMap {
    pub fn get(&self, key: AttrKey) -> Option<Hlc> {
        let _ = (&self.entries, key);
        todo!()
    }

    pub fn insert(&mut self, key: AttrKey, hlc: Hlc) {
        let _ = (&mut self.entries, key, hlc);
        todo!()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&AttrKey, &Hlc)> {
        let _ = &self.entries;
        std::iter::from_fn(|| todo!())
    }

    pub fn apply_delta(&mut self, delta: &HlcDelta) {
        let _ = (&mut self.entries, delta);
        todo!()
    }
}

/// Entity tombstone buckets stored in flat `BTreeMap`s.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TombstoneSet {
    pub books: BTreeMap<BookId, Hlc>,
    pub rich_groups: BTreeMap<GroupId, RichGroupTombstone>,
    pub tags: BTreeMap<TagId, TagTombstone>,
    pub annotations: BTreeMap<(BookId, AnnotationId), Hlc>,
}

impl TombstoneSet {
    pub fn apply_delta(&mut self, delta: &TombstoneDelta) {
        let _ = (self, delta);
        todo!()
    }
}

/// Row-level relational slice mutation output shared by client (`base_*`/`work_*`)
/// and server (`proj_*`) four-phase sentinel write-back paths.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SliceMutation {
    pub upsert_books: Vec<BookSnapshot>,
    /// Rule G-5(3) / Rule G-7(2) / Rule D-5(3)(c) / Rule D-9(1):
    /// Title-only renames for bystander/cascaded live books (strictly disjoint from
    /// `upsert_books` and `delete_books`); updates only `title` without touching timestamps
    /// or child tables.
    pub rename_books_title_only: Vec<(BookId, BookTitle)>,
    pub delete_books: Vec<BookId>,
    pub upsert_book_metadata: Vec<(BookId, BookMetadataSnapshot)>,
    pub upsert_groups: Vec<GroupSnapshot>,
    pub delete_groups: Vec<GroupId>,
    pub upsert_tags: Vec<TagSnapshot>,
    pub delete_tags: Vec<TagId>,
    pub upsert_book_tags: Vec<BookTagSnapshot>,
    pub delete_book_tags: Vec<(BookId, TagId)>,
    pub upsert_bookmarks: Vec<BookmarkSnapshot>,
    pub delete_bookmarks: Vec<BookmarkId>,
    pub upsert_spans: Vec<BookSpanSnapshot>,
    pub delete_spans: Vec<SpanId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HlcDelta {
    pub upserted: Vec<(AttrKey, Hlc)>,
    pub cleared_scopes: Vec<AttrClearScope>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TombstoneDelta {
    pub upserted: Vec<Tombstone>,
    pub removed_rich_groups: Vec<GroupId>,
}
