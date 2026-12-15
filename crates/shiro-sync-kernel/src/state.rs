use std::collections::{BTreeMap, BTreeSet};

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
        let SliceMutation {
            upsert_books, rename_books_title_only, delete_books, upsert_book_metadata,
            upsert_groups, delete_groups, upsert_tags, delete_tags,
            upsert_book_tags, delete_book_tags, upsert_bookmarks, delete_bookmarks,
            upsert_spans, delete_spans,
        } = mutation;

        for book in upsert_books {
            self.book_directory.insert(book.id, (book.group_id, book.title.clone()));
            self.books.insert(book.id, book.clone());
        }
        for (book_id, new_title) in rename_books_title_only {
            if let Some((_, dir_title)) = self.book_directory.get_mut(book_id) {
                *dir_title = new_title.clone();
            }
            if let Some(book) = self.books.get_mut(book_id) {
                book.title = new_title.clone();
            }
        }
        if !delete_books.is_empty() {
            let deleted: BTreeSet<BookId> = delete_books.iter().copied().collect();
            for &book_id in &deleted {
                self.books.remove(&book_id);
                self.book_directory.remove(&book_id);
                self.book_metadata.remove(&book_id);
            }
            self.book_tags.retain(|&(book_id, _), _| !deleted.contains(&book_id));
            self.bookmarks.retain(|_, bm| !deleted.contains(&bm.book_id));
            self.spans.retain(|_, sp| !deleted.contains(&sp.book_id));
        }
        for (book_id, meta) in upsert_book_metadata {
            self.book_metadata.insert(*book_id, meta.clone());
        }
        for group in upsert_groups {
            self.groups.insert(group.id, group.clone());
        }
        for group_id in delete_groups {
            self.groups.remove(group_id);
        }
        for tag in upsert_tags {
            self.tags.insert(tag.id, tag.clone());
        }
        if !delete_tags.is_empty() {
            let deleted: BTreeSet<TagId> = delete_tags.iter().copied().collect();
            for &tag_id in &deleted {
                self.tags.remove(&tag_id);
            }
            self.book_tags.retain(|&(_, tag_id), _| !deleted.contains(&tag_id));
        }
        for book_tag in upsert_book_tags {
            self.book_tags.insert((book_tag.book_id, book_tag.tag_id), book_tag.clone());
        }
        for key in delete_book_tags {
            self.book_tags.remove(key);
        }
        for bookmark in upsert_bookmarks {
            self.bookmarks.insert(bookmark.id, bookmark.clone());
        }
        for bookmark_id in delete_bookmarks {
            self.bookmarks.remove(bookmark_id);
        }
        for span in upsert_spans {
            self.spans.insert(span.id, span.clone());
        }
        for span_id in delete_spans {
            self.spans.remove(span_id);
        }
    }
}

/// Flat attribute HLC watermark map supporting deterministic `HlcDelta` folds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttrHlcMap {
    entries: BTreeMap<AttrKey, Hlc>,
}

impl AttrHlcMap {
    pub fn get(&self, key: AttrKey) -> Option<Hlc> {
        self.entries.get(&key).copied()
    }

    pub fn insert(&mut self, key: AttrKey, hlc: Hlc) {
        self.entries.insert(key, hlc);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&AttrKey, &Hlc)> {
        self.entries.iter()
    }

    pub fn apply_delta(&mut self, delta: &HlcDelta) {
        if !delta.cleared_scopes.is_empty() {
            self.entries.retain(|key, _| {
                !delta.cleared_scopes.iter().any(|&scope| key_matches_clear_scope(key, scope))
            });
        }
        for &(key, hlc) in &delta.upserted {
            self.entries.insert(key, hlc);
        }
    }
}

fn key_matches_clear_scope(key: &AttrKey, scope: AttrClearScope) -> bool {
    match *key {
        AttrKey::BookCreate(book_id)
        | AttrKey::BookTitle(book_id)
        | AttrKey::BookGroup(book_id)
        | AttrKey::BookArchive(book_id)
        | AttrKey::BookSubtitle(book_id)
        | AttrKey::BookAuthors(book_id)
        | AttrKey::BookPublisher(book_id)
        | AttrKey::BookPublishedDate(book_id)
        | AttrKey::BookLanguage(book_id)
        | AttrKey::BookDescription(book_id)
        | AttrKey::BookIdentifier(book_id)
        | AttrKey::BookTagVal { book_id, .. } => match scope {
            AttrClearScope::BookSlice(target_book) => book_id == target_book,
            AttrClearScope::TagOwnAttrs(_) | AttrClearScope::Annotation { .. } => false,
        },
        AttrKey::GroupCreate(_)
        | AttrKey::GroupName(_)
        | AttrKey::GroupParent(_)
        | AttrKey::GroupArchive(_) => false,
        AttrKey::TagCreate(tag_id)
        | AttrKey::TagName(tag_id)
        | AttrKey::TagParent(tag_id)
        | AttrKey::TagColor(tag_id) => match scope {
            AttrClearScope::TagOwnAttrs(target_tag) => tag_id == target_tag,
            AttrClearScope::BookSlice(_) | AttrClearScope::Annotation { .. } => false,
        },
        AttrKey::BookmarkCreate { book_id, bookmark_id }
        | AttrKey::BookmarkLabel { book_id, bookmark_id } => match scope {
            AttrClearScope::BookSlice(target_book) => book_id == target_book,
            AttrClearScope::Annotation { book_id: target_book, annotation_id } => {
                match annotation_id {
                    AnnotationId::Bookmark(target_bm) => {
                        book_id == target_book && bookmark_id == target_bm
                    }
                    AnnotationId::Span(_) => false,
                }
            }
            AttrClearScope::TagOwnAttrs(_) => false,
        },
        AttrKey::SpanCreate { book_id, span_id }
        | AttrKey::SpanAppearance { book_id, span_id } => match scope {
            AttrClearScope::BookSlice(target_book) => book_id == target_book,
            AttrClearScope::Annotation { book_id: target_book, annotation_id } => {
                match annotation_id {
                    AnnotationId::Span(target_sp) => {
                        book_id == target_book && span_id == target_sp
                    }
                    AnnotationId::Bookmark(_) => false,
                }
            }
            AttrClearScope::TagOwnAttrs(_) => false,
        },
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
        for tombstone in &delta.upserted {
            match tombstone {
                Tombstone::Book { book_id, deleted_hlc } => {
                    self.books.insert(*book_id, *deleted_hlc);
                }
                Tombstone::RichGroup(rich) => {
                    self.rich_groups.insert(rich.group_id, rich.clone());
                }
                Tombstone::Tag(tag) => {
                    self.tags.insert(tag.tag_id, *tag);
                }
                Tombstone::Annotation { book_id, annotation_id, deleted_hlc } => {
                    self.annotations.insert((*book_id, *annotation_id), *deleted_hlc);
                }
            }
        }
        for group_id in &delta.removed_rich_groups {
            self.rich_groups.remove(group_id);
        }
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
