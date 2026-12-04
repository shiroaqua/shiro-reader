use std::{
    collections::{HashMap, hash_map::Entry},
    hash::Hash,
    sync::Arc,
};

use shiro_core::{
    application::library::{
        book::dto::{
            ArchivedItemDto, BookDetailDto, BookSummaryDto, BookmarkOutput, HighlightOutput,
        },
        group::dto::GroupTreeNodeOutput,
        tag::dto::BookTagIndexEntryDto,
    },
    domain::library::book::value_objects::BookId,
};

use crate::{
    dto::TagTreeNodeDto,
    library_scheduler::protocol::{
        LibraryRegion, SharedWireFrame, WireLibraryRegion, WireLibraryRegionFrame, WireSnapshotData,
    },
};

/// Trait implemented by flat collection DTOs that support O(N) keyed diffing.
pub trait KeyedItem: Clone + PartialEq {
    type Key: Clone + Eq + Hash;

    fn item_key(&self) -> Self::Key;
}

impl KeyedItem for BookSummaryDto {
    type Key = String;

    fn item_key(&self) -> Self::Key {
        self.id.clone()
    }
}

impl KeyedItem for ArchivedItemDto {
    type Key = String;

    fn item_key(&self) -> Self::Key {
        match self {
            Self::Book(item) => format!("book:{}", item.book.id),
            Self::Group(group) => format!("group:{}", group.id),
        }
    }
}

impl KeyedItem for BookTagIndexEntryDto {
    type Key = String;

    fn item_key(&self) -> Self::Key {
        self.book_id.clone()
    }
}

impl KeyedItem for BookmarkOutput {
    type Key = String;

    fn item_key(&self) -> Self::Key {
        self.id.clone()
    }
}

impl KeyedItem for HighlightOutput {
    type Key = String;

    fn item_key(&self) -> Self::Key {
        self.id.clone()
    }
}

/// Non-empty incremental diff computed by [`KeyedCollectionCache::reconcile`].
#[derive(Debug, Clone, PartialEq)]
pub struct KeyedDiffOutput<T: KeyedItem> {
    pub base_rev: u64,
    pub rev: u64,
    pub upserts: Vec<T>,
    pub removed: Vec<T::Key>,
}

/// Generic monomorphized keyed collection cache owned exclusively by `LibrarySchedulerActor`.
#[derive(Debug)]
pub struct KeyedCollectionCache<T: KeyedItem> {
    rev: u64,
    items: HashMap<T::Key, T>,
    ordered_keys: Vec<T::Key>,
}

impl<T: KeyedItem> KeyedCollectionCache<T> {
    pub fn new(initial_items: Vec<T>) -> Self {
        let mut items = HashMap::with_capacity(initial_items.len());
        let mut ordered_keys = Vec::with_capacity(initial_items.len());
        for item in initial_items {
            let key = item.item_key();
            match items.entry(key) {
                Entry::Occupied(mut existing) => {
                    existing.insert(item);
                }
                Entry::Vacant(vacant) => {
                    ordered_keys.push(vacant.key().clone());
                    vacant.insert(item);
                }
            }
        }
        Self {
            rev: 1,
            items,
            ordered_keys,
        }
    }

    pub const fn rev(&self) -> u64 {
        self.rev
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn snapshot_items(&self) -> Vec<T> {
        self.ordered_keys
            .iter()
            .filter_map(|key| self.items.get(key).cloned())
            .collect()
    }

    /// Reconciles the cached projection with `next_items` in O(N) time.
    ///
    /// Returns `None` without advancing `rev` when no items were inserted, modified, or removed.
    pub fn reconcile(&mut self, next_items: Vec<T>) -> Option<KeyedDiffOutput<T>> {
        let mut upserts = Vec::new();
        let mut next_map = HashMap::with_capacity(next_items.len());
        let mut next_ordered_keys = Vec::with_capacity(next_items.len());

        for item in next_items {
            let key = item.item_key();
            match next_map.entry(key) {
                Entry::Occupied(mut existing) => {
                    existing.insert(item);
                }
                Entry::Vacant(vacant) => {
                    let is_changed = match self.items.get(vacant.key()) {
                        Some(existing) => existing != &item,
                        None => true,
                    };
                    if is_changed {
                        upserts.push(item.clone());
                    }
                    next_ordered_keys.push(vacant.key().clone());
                    vacant.insert(item);
                }
            }
        }

        let mut removed = Vec::new();
        for old_key in &self.ordered_keys {
            if !next_map.contains_key(old_key) {
                removed.push(old_key.clone());
            }
        }

        self.items = next_map;
        self.ordered_keys = next_ordered_keys;

        if upserts.is_empty() && removed.is_empty() {
            return None;
        }

        let base_rev = self.rev;
        let rev = base_rev + 1;
        self.rev = rev;

        Some(KeyedDiffOutput {
            base_rev,
            rev,
            upserts,
            removed,
        })
    }
}

/// Snapshot-only region cache (`TagTree` and `BookDetail`) owned by value inside `RegionCacheStore`.
#[derive(Debug)]
pub(crate) struct SnapshotRegionCache<T> {
    rev: u64,
    value: T,
}

impl<T: Clone + PartialEq> SnapshotRegionCache<T> {
    pub(crate) fn new(value: T) -> Self {
        Self { rev: 1, value }
    }

    pub(crate) const fn rev(&self) -> u64 {
        self.rev
    }

    pub(crate) fn snapshot_value(&self) -> T {
        self.value.clone()
    }

    pub(crate) fn reconcile(&mut self, next_value: T) -> Option<u64> {
        if self.value == next_value {
            return None;
        }
        self.rev += 1;
        self.value = next_value;
        Some(self.rev)
    }
}

/// Strongly-typed cache store for all active subscribed regions (zero `Box<dyn Any>`).
#[derive(Debug, Default)]
pub(crate) struct RegionCacheStore {
    pub(crate) bookshelf: Option<KeyedCollectionCache<BookSummaryDto>>,
    pub(crate) archived_items: Option<KeyedCollectionCache<ArchivedItemDto>>,
    pub(crate) group_tree: Option<SnapshotRegionCache<Vec<GroupTreeNodeOutput>>>,
    pub(crate) tag_tree: Option<SnapshotRegionCache<Vec<TagTreeNodeDto>>>,
    pub(crate) bookshelf_tag_index: Option<KeyedCollectionCache<BookTagIndexEntryDto>>,
    pub(crate) book_details: HashMap<BookId, SnapshotRegionCache<Option<Box<BookDetailDto>>>>,
    pub(crate) book_bookmarks: HashMap<BookId, KeyedCollectionCache<BookmarkOutput>>,
    pub(crate) book_highlights: HashMap<BookId, KeyedCollectionCache<HighlightOutput>>,
}

impl RegionCacheStore {
    pub(crate) fn contains(&self, region: &LibraryRegion) -> bool {
        match region {
            LibraryRegion::Bookshelf => self.bookshelf.is_some(),
            LibraryRegion::ArchivedItems => self.archived_items.is_some(),
            LibraryRegion::GroupTree => self.group_tree.is_some(),
            LibraryRegion::TagTree => self.tag_tree.is_some(),
            LibraryRegion::BookshelfTagIndex => self.bookshelf_tag_index.is_some(),
            LibraryRegion::BookDetail { book_id } => self.book_details.contains_key(book_id),
            LibraryRegion::BookBookmarks { book_id } => self.book_bookmarks.contains_key(book_id),
            LibraryRegion::BookHighlights { book_id } => self.book_highlights.contains_key(book_id),
        }
    }

    pub(crate) fn snapshot_frame(&self, region: &LibraryRegion) -> Option<SharedWireFrame> {
        match region {
            LibraryRegion::Bookshelf => {
                let cache = self.bookshelf.as_ref()?;
                Some(SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                    region: WireLibraryRegion::from(region),
                    rev: cache.rev(),
                    data: WireSnapshotData::Bookshelf(cache.snapshot_items()),
                })))
            }
            LibraryRegion::ArchivedItems => {
                let cache = self.archived_items.as_ref()?;
                Some(SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                    region: WireLibraryRegion::from(region),
                    rev: cache.rev(),
                    data: WireSnapshotData::ArchivedItems(cache.snapshot_items()),
                })))
            }
            LibraryRegion::GroupTree => {
                let cache = self.group_tree.as_ref()?;
                Some(SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                    region: WireLibraryRegion::from(region),
                    rev: cache.rev(),
                    data: WireSnapshotData::GroupTree(cache.snapshot_value()),
                })))
            }
            LibraryRegion::TagTree => {
                let cache = self.tag_tree.as_ref()?;
                Some(SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                    region: WireLibraryRegion::from(region),
                    rev: cache.rev(),
                    data: WireSnapshotData::TagTree(cache.snapshot_value()),
                })))
            }
            LibraryRegion::BookshelfTagIndex => {
                let cache = self.bookshelf_tag_index.as_ref()?;
                Some(SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                    region: WireLibraryRegion::from(region),
                    rev: cache.rev(),
                    data: WireSnapshotData::BookshelfTagIndex(cache.snapshot_items()),
                })))
            }
            LibraryRegion::BookDetail { book_id } => {
                let cache = self.book_details.get(book_id)?;
                Some(SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                    region: WireLibraryRegion::from(region),
                    rev: cache.rev(),
                    data: WireSnapshotData::BookDetail(cache.snapshot_value()),
                })))
            }
            LibraryRegion::BookBookmarks { book_id } => {
                let cache = self.book_bookmarks.get(book_id)?;
                Some(SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                    region: WireLibraryRegion::from(region),
                    rev: cache.rev(),
                    data: WireSnapshotData::BookBookmarks(cache.snapshot_items()),
                })))
            }
            LibraryRegion::BookHighlights { book_id } => {
                let cache = self.book_highlights.get(book_id)?;
                Some(SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
                    region: WireLibraryRegion::from(region),
                    rev: cache.rev(),
                    data: WireSnapshotData::BookHighlights(cache.snapshot_items()),
                })))
            }
        }
    }

    pub(crate) fn evict(&mut self, region: &LibraryRegion) {
        match region {
            LibraryRegion::Bookshelf => {
                self.bookshelf = None;
            }
            LibraryRegion::ArchivedItems => {
                self.archived_items = None;
            }
            LibraryRegion::GroupTree => {
                self.group_tree = None;
            }
            LibraryRegion::TagTree => {
                self.tag_tree = None;
            }
            LibraryRegion::BookshelfTagIndex => {
                self.bookshelf_tag_index = None;
            }
            LibraryRegion::BookDetail { book_id } => {
                self.book_details.remove(book_id);
            }
            LibraryRegion::BookBookmarks { book_id } => {
                self.book_bookmarks.remove(book_id);
            }
            LibraryRegion::BookHighlights { book_id } => {
                self.book_highlights.remove(book_id);
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.bookshelf = None;
        self.archived_items = None;
        self.group_tree = None;
        self.tag_tree = None;
        self.bookshelf_tag_index = None;
        self.book_details.clear();
        self.book_bookmarks.clear();
        self.book_highlights.clear();
    }

    pub(crate) fn cached_region_count(&self) -> usize {
        usize::from(self.bookshelf.is_some())
            + usize::from(self.archived_items.is_some())
            + usize::from(self.group_tree.is_some())
            + usize::from(self.tag_tree.is_some())
            + usize::from(self.bookshelf_tag_index.is_some())
            + self.book_details.len()
            + self.book_bookmarks.len()
            + self.book_highlights.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct DummyItem {
        id: String,
        label: String,
    }

    impl KeyedItem for DummyItem {
        type Key = String;

        fn item_key(&self) -> Self::Key {
            self.id.clone()
        }
    }

    #[test]
    fn keyed_collection_cache_skips_unchanged_and_tracks_monotonic_revs() {
        let mut cache = KeyedCollectionCache::new(vec![
            DummyItem {
                id: "1".into(),
                label: "One".into(),
            },
            DummyItem {
                id: "2".into(),
                label: "Two".into(),
            },
        ]);
        assert_eq!(cache.rev(), 1);
        assert_eq!(cache.len(), 2);

        // Identical projection emits None and keeps rev == 1.
        let noop = cache.reconcile(vec![
            DummyItem {
                id: "1".into(),
                label: "One".into(),
            },
            DummyItem {
                id: "2".into(),
                label: "Two".into(),
            },
        ]);
        assert_eq!(noop, None);
        assert_eq!(cache.rev(), 1);

        // Modify "2", remove "1", insert "3" -> base_rev: 1, rev: 2.
        let diff = cache
            .reconcile(vec![
                DummyItem {
                    id: "2".into(),
                    label: "Two Updated".into(),
                },
                DummyItem {
                    id: "3".into(),
                    label: "Three".into(),
                },
            ])
            .expect("diff expected");
        assert_eq!(diff.base_rev, 1);
        assert_eq!(diff.rev, 2);
        assert_eq!(
            diff.upserts,
            vec![
                DummyItem {
                    id: "2".into(),
                    label: "Two Updated".into(),
                },
                DummyItem {
                    id: "3".into(),
                    label: "Three".into(),
                },
            ]
        );
        assert_eq!(diff.removed, vec!["1".to_string()]);
        assert_eq!(
            cache.snapshot_items(),
            vec![
                DummyItem {
                    id: "2".into(),
                    label: "Two Updated".into(),
                },
                DummyItem {
                    id: "3".into(),
                    label: "Three".into(),
                },
            ]
        );
    }

    #[test]
    fn archived_item_keyed_collection_cache_disambiguates_book_and_group_with_same_uuid() {
        use shiro_core::application::library::{
            book::dto::{ArchivedBookDto, BookSyncState},
            group::dto::ArchivedGroupDto,
        };

        let shared_uuid = uuid::Uuid::now_v7().to_string();
        let book_item = ArchivedItemDto::Book(ArchivedBookDto {
            book: BookSummaryDto {
                id: shared_uuid.clone(),
                title: "Same UUID Book".into(),
                file_hash: "a".repeat(64),
                book_type: "EPUB".into(),
                file_size: 1024,
                sync_state: BookSyncState::LocalOnly,
                has_local_file: true,
                group_id: None,
                created_at: "2026-12-04T00:00:00Z".into(),
                updated_at: "2026-12-04T00:00:00Z".into(),
            },
            archived_at: "2026-12-04T01:00:00Z".into(),
        });
        let group_item = ArchivedItemDto::Group(ArchivedGroupDto {
            id: shared_uuid.clone(),
            name: "Same UUID Group".into(),
            parent_id: None,
            created_at: "2026-12-04T00:00:00Z".into(),
            updated_at: "2026-12-04T00:00:00Z".into(),
            archived_at: "2026-12-04T01:00:00Z".into(),
            child_group_count: 0,
            book_count: 0,
            preview_books: vec![],
        });

        let mut cache = KeyedCollectionCache::new(vec![book_item.clone(), group_item.clone()]);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.reconcile(vec![book_item, group_item.clone()]), None);

        let diff = cache.reconcile(vec![group_item]).expect("book removed");
        assert!(diff.upserts.is_empty());
        assert_eq!(diff.removed, vec![format!("book:{shared_uuid}")]);
    }
}
