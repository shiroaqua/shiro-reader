//! Four-phase sentinel primary-key differential writeback plan (`Rule D-5(3)(c)`).
//!
//! Avoids whole-table `delete + create_many` on `GroupTree` / `TagTree` by planning:
//! 1. Atomic sentinel staging and foreign-key unbinding via `sqlite_models::temp_sentinel_name`
//!    (including passive `SliceMutation::rename_books_title_only` bystander live books);
//! 2. Child-before-parent and leaf-to-root (descending depth) primary-key deletions;
//! 3. Parent-before-child and root-to-leaf (ascending depth) chunked `create_many` insertions
//!    bounded by `RELATIONAL_BATCH_CHUNK_SIZE`;
//! 4. Final-state updates (`group_id`/`parent_id`/`title`/`name`, bystander title-only renames,
//!    `attr_hlc`, `tombstones`, and derived `book_span_sections`).

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;

use domain::{BookId, BookTitle, GroupId, TagId};
use sync_kernel::EntityRef;
use sqlite_models::temp_sentinel_name;
use sqlite_models::RELATIONAL_BATCH_CHUNK_SIZE;
use sync_kernel::{DomainSliceSnapshot, SliceMutation};

/// Phase ① sentinel staging entry generated exclusively via `sqlite_models::temp_sentinel_name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentinelStagedRow {
    pub entity: EntityRef,
    pub sentinel_name: String,
}

/// Deterministic four-phase differential writeback plan shared by `base_*` and `work_*` mutations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FourPhaseWritePlan {
    pub phase1_sentinel_unbinds: Vec<SentinelStagedRow>,
    pub phase2_leaf_to_root_group_deletes: Vec<Vec<GroupId>>,
    pub phase2_leaf_to_root_tag_deletes: Vec<Vec<TagId>>,
    pub phase3_root_to_leaf_group_inserts: Vec<Vec<GroupId>>,
    pub phase3_root_to_leaf_tag_inserts: Vec<Vec<TagId>>,
    pub phase4_bystander_title_only_renames: Vec<(BookId, BookTitle)>,
    pub chunk_size: Option<NonZeroUsize>,
}

impl FourPhaseWritePlan {
    /// Builds the four-phase writeback plan from the pre-mutation slice snapshot and `SliceMutation`,
    /// bounded by [`RELATIONAL_BATCH_CHUNK_SIZE`].
    pub fn build_for_mutation(
        before: &DomainSliceSnapshot,
        mutation: &SliceMutation,
    ) -> Self {
        Self::build_for_mutation_with_chunk_size(before, mutation, RELATIONAL_BATCH_CHUNK_SIZE)
    }

    /// Builds the four-phase writeback plan bounded by an explicit non-zero chunk size.
    pub fn build_for_mutation_with_chunk_size(
        before: &DomainSliceSnapshot,
        mutation: &SliceMutation,
        chunk_size: NonZeroUsize,
    ) -> Self {
        let chunk_sz = chunk_size.get();

        let deleted_groups: BTreeSet<GroupId> = mutation.delete_groups.iter().copied().collect();
        let deleted_tags: BTreeSet<TagId> = mutation.delete_tags.iter().copied().collect();
        let deleted_books: BTreeSet<BookId> = mutation.delete_books.iter().copied().collect();

        let final_groups = collect_surviving(&mutation.upsert_groups, &deleted_groups, |g| g.id);
        let final_tags = collect_surviving(&mutation.upsert_tags, &deleted_tags, |t| t.id);
        let final_books = collect_surviving(&mutation.upsert_books, &deleted_books, |b| b.id);

        let mut staged_groups = BTreeSet::new();
        let mut new_group_parents: BTreeMap<GroupId, Option<GroupId>> = BTreeMap::new();
        for (&id, group) in &final_groups {
            if let Some(old) = before.groups.get(&id) {
                if old.name != group.name || old.parent_id != group.parent_id {
                    staged_groups.insert(id);
                }
            } else {
                new_group_parents.insert(id, group.parent_id);
            }
        }

        let mut staged_tags = BTreeSet::new();
        let mut new_tag_parents: BTreeMap<TagId, Option<TagId>> = BTreeMap::new();
        for (&id, tag) in &final_tags {
            if let Some(old) = before.tags.get(&id) {
                if old.name != tag.name || old.parent_id != tag.parent_id {
                    staged_tags.insert(id);
                }
            } else {
                new_tag_parents.insert(id, tag.parent_id);
            }
        }

        let mut staged_books = BTreeSet::new();
        for (&id, book) in &final_books {
            let key_changed = if let Some(old) = before.books.get(&id) {
                old.title != book.title || old.group_id != book.group_id
            } else if let Some((old_group_id, old_title)) = before.book_directory.get(&id) {
                *old_title != book.title || *old_group_id != book.group_id
            } else {
                false
            };
            if key_changed {
                staged_books.insert(id);
            }
        }

        let mut bystander_renames: BTreeMap<BookId, BookTitle> = BTreeMap::new();
        for (book_id, new_title) in &mutation.rename_books_title_only {
            if deleted_books.contains(book_id) || final_books.contains_key(book_id) {
                continue;
            }
            let old_title = before
                .books
                .get(book_id)
                .map(|book| &book.title)
                .or_else(|| before.book_directory.get(book_id).map(|(_, title)| title));
            if old_title == Some(new_title) {
                continue;
            }
            staged_books.insert(*book_id);
            bystander_renames.insert(*book_id, new_title.clone());
        }

        let phase1_sentinel_unbinds = staged_books
            .into_iter()
            .map(EntityRef::Book)
            .chain(staged_groups.into_iter().map(EntityRef::Group))
            .chain(staged_tags.into_iter().map(EntityRef::Tag))
            .map(|entity| SentinelStagedRow {
                entity,
                sentinel_name: temp_sentinel_name(entity),
            })
            .collect();

        let phase2_leaf_to_root_group_deletes = chunk_by_topo_depth(
            deleted_groups.iter().copied(),
            |id| before.groups.get(&id).and_then(|group| group.parent_id),
            chunk_sz,
            true,
        );
        let phase2_leaf_to_root_tag_deletes = chunk_by_topo_depth(
            deleted_tags.iter().copied(),
            |id| before.tags.get(&id).and_then(|tag| tag.parent_id),
            chunk_sz,
            true,
        );

        let phase3_root_to_leaf_group_inserts = chunk_new_inserts(&new_group_parents, chunk_sz);
        let phase3_root_to_leaf_tag_inserts = chunk_new_inserts(&new_tag_parents, chunk_sz);

        let phase4_bystander_title_only_renames = bystander_renames.into_iter().collect();

        Self {
            phase1_sentinel_unbinds,
            phase2_leaf_to_root_group_deletes,
            phase2_leaf_to_root_tag_deletes,
            phase3_root_to_leaf_group_inserts,
            phase3_root_to_leaf_tag_inserts,
            phase4_bystander_title_only_renames,
            chunk_size: Some(chunk_size),
        }
    }
}

fn collect_surviving<'a, T, Id, F>(
    upserts: &'a [T],
    deleted: &BTreeSet<Id>,
    id_of: F,
) -> BTreeMap<Id, &'a T>
where
    Id: Copy + Ord,
    F: Fn(&T) -> Id,
{
    let mut map = BTreeMap::new();
    for item in upserts {
        let id = id_of(item);
        if !deleted.contains(&id) {
            map.insert(id, item);
        }
    }
    map
}

fn chunk_new_inserts<Id: Copy + Ord>(
    new_parents: &BTreeMap<Id, Option<Id>>,
    chunk_sz: usize,
) -> Vec<Vec<Id>> {
    chunk_by_topo_depth(
        new_parents.keys().copied(),
        |id| {
            new_parents
                .get(&id)
                .copied()
                .flatten()
                .filter(|parent_id| new_parents.contains_key(parent_id))
        },
        chunk_sz,
        false,
    )
}

fn chunk_by_topo_depth<Id, I, F>(
    ids: I,
    parent_of: F,
    chunk_sz: usize,
    descending: bool,
) -> Vec<Vec<Id>>
where
    Id: Copy + Ord,
    I: IntoIterator<Item = Id>,
    F: Fn(Id) -> Option<Id>,
{
    let mut by_depth: BTreeMap<usize, Vec<Id>> = BTreeMap::new();
    for id in ids {
        let depth = compute_depth(id, &parent_of);
        by_depth.entry(depth).or_default().push(id);
    }

    let mut chunks = Vec::new();
    let mut push_level = |level_ids: Vec<Id>| {
        chunks.extend(level_ids.chunks(chunk_sz).map(<[Id]>::to_vec));
    };
    if descending {
        by_depth.into_values().rev().for_each(&mut push_level);
    } else {
        by_depth.into_values().for_each(&mut push_level);
    }
    chunks
}

fn compute_depth<Id, F>(id: Id, parent_of: &F) -> usize
where
    Id: Copy + Ord,
    F: Fn(Id) -> Option<Id>,
{
    let mut depth = 0usize;
    let mut current = id;
    let mut visited = BTreeSet::new();
    visited.insert(id);
    while let Some(parent) = parent_of(current) {
        if !visited.insert(parent) {
            break;
        }
        depth = depth.saturating_add(1);
        current = parent;
    }
    depth
}
