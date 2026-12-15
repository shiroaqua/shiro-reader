//! Four-phase sentinel primary-key writeback planning for `Server Projection DB`.
//!
//! Translates an authoritative [`SliceMutation`] into chunked, FK-safe write phases using
//! [`shiro_domain::temp_sentinel_name`] without duplicating reserved prefix literals.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use shiro_domain::{BookId, EntityRef, GroupId, TagId, temp_sentinel_name};
use shiro_protocol::ValidatedRuntimeConfig;
use shiro_sync_kernel::{DomainSliceSnapshot, SliceMutation};

/// Deterministic four-phase writeback plan for applying a [`SliceMutation`] to `proj_models::*`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ServerFourPhasePlan {
    pub sentinel_renames: Vec<(EntityRef, String)>,
    pub leaf_to_root_group_deletes: Vec<Vec<GroupId>>,
    pub leaf_to_root_tag_deletes: Vec<Vec<TagId>>,
    pub root_to_leaf_group_inserts: Vec<Vec<GroupId>>,
    pub root_to_leaf_tag_inserts: Vec<Vec<TagId>>,
    pub affected_live_catalog_book_ids: Vec<BookId>,
}

impl ServerFourPhasePlan {
    /// Plans chunked sentinel renames, leaf-to-root deletes, and root-to-leaf inserts bounded by
    /// [`ValidatedRuntimeConfig::relational_batch_chunk_size`].
    pub(crate) fn plan(
        before: &DomainSliceSnapshot,
        mutation: &SliceMutation,
        cfg: &ValidatedRuntimeConfig,
    ) -> Self {
        let chunk_sz = cfg.relational_batch_chunk_size().get().max(1);
        let del_groups: BTreeSet<GroupId> = mutation.delete_groups.iter().copied().collect();
        let del_tags: BTreeSet<TagId> = mutation.delete_tags.iter().copied().collect();
        let del_books: BTreeSet<BookId> = mutation.delete_books.iter().copied().collect();

        let sentinel_renames =
            plan_sentinel_renames(before, mutation, &del_groups, &del_tags, &del_books);
        let leaf_to_root_group_deletes = chunk_by_depth(
            del_groups.iter().copied(),
            |id| before.groups.get(&id).and_then(|g| g.parent_id),
            DepthOrder::LeafToRoot,
            chunk_sz,
        );
        let leaf_to_root_tag_deletes = chunk_by_depth(
            del_tags.iter().copied(),
            |id| before.tags.get(&id).and_then(|t| t.parent_id),
            DepthOrder::LeafToRoot,
            chunk_sz,
        );
        let root_to_leaf_group_inserts = plan_new_inserts(
            mutation.upsert_groups.iter().map(|g| (g.id, g.parent_id)),
            &del_groups,
            |id| before.groups.contains_key(id),
            |id| before.groups.get(&id).and_then(|g| g.parent_id),
            chunk_sz,
        );
        let root_to_leaf_tag_inserts = plan_new_inserts(
            mutation.upsert_tags.iter().map(|t| (t.id, t.parent_id)),
            &del_tags,
            |id| before.tags.contains_key(id),
            |id| before.tags.get(&id).and_then(|t| t.parent_id),
            chunk_sz,
        );
        let affected_live_catalog_book_ids = mutation
            .upsert_books
            .iter()
            .map(|b| b.id)
            .chain(mutation.upsert_book_metadata.iter().map(|(id, _)| *id))
            .chain(mutation.rename_books_title_only.iter().map(|(id, _)| *id))
            .filter(|id| !del_books.contains(id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        Self {
            sentinel_renames,
            leaf_to_root_group_deletes,
            leaf_to_root_tag_deletes,
            root_to_leaf_group_inserts,
            root_to_leaf_tag_inserts,
            affected_live_catalog_book_ids,
        }
    }
}

#[derive(Copy, Clone)]
enum DepthOrder {
    LeafToRoot,
    RootToLeaf,
}

fn plan_sentinel_renames(
    before: &DomainSliceSnapshot,
    mutation: &SliceMutation,
    del_groups: &BTreeSet<GroupId>,
    del_tags: &BTreeSet<TagId>,
    del_books: &BTreeSet<BookId>,
) -> Vec<(EntityRef, String)> {
    let groups: BTreeSet<GroupId> = mutation
        .upsert_groups
        .iter()
        .filter(|g| {
            !del_groups.contains(&g.id)
                && before.groups.get(&g.id).is_some_and(|old| {
                    old.name != g.name || old.parent_id != g.parent_id
                })
        })
        .map(|g| g.id)
        .collect();
    let tags: BTreeSet<TagId> = mutation
        .upsert_tags
        .iter()
        .filter(|t| {
            !del_tags.contains(&t.id)
                && before.tags.get(&t.id).is_some_and(|old| {
                    old.name != t.name || old.parent_id != t.parent_id
                })
        })
        .map(|t| t.id)
        .collect();
    let up_book_ids: BTreeSet<BookId> = mutation
        .upsert_books
        .iter()
        .filter(|b| !del_books.contains(&b.id))
        .map(|b| b.id)
        .collect();
    let books: BTreeSet<BookId> = mutation
        .upsert_books
        .iter()
        .filter(|b| {
            !del_books.contains(&b.id)
                && before
                    .books
                    .get(&b.id)
                    .map(|old| (old.group_id, &old.title))
                    .or_else(|| before.book_directory.get(&b.id).map(|(g, t)| (*g, t)))
                    .is_some_and(|(og, ot)| *ot != b.title || og != b.group_id)
        })
        .map(|b| b.id)
        .chain(
            mutation
                .rename_books_title_only
                .iter()
                .filter(|(id, new_title)| {
                    if del_books.contains(id) || up_book_ids.contains(id) {
                        return false;
                    }
                    let old_title = before
                        .books
                        .get(id)
                        .map(|b| &b.title)
                        .or_else(|| before.book_directory.get(id).map(|(_, t)| t));
                    old_title != Some(new_title)
                })
                .map(|(id, _)| *id),
        )
        .collect();

    groups
        .into_iter()
        .map(EntityRef::Group)
        .chain(tags.into_iter().map(EntityRef::Tag))
        .chain(books.into_iter().map(EntityRef::Book))
        .map(|entity| (entity, temp_sentinel_name(entity)))
        .collect()
}

fn plan_new_inserts<Id: Copy + Ord>(
    upserts: impl IntoIterator<Item = (Id, Option<Id>)>,
    deleted: &BTreeSet<Id>,
    exists_before: impl Fn(&Id) -> bool,
    before_parent: impl Fn(Id) -> Option<Id>,
    chunk_sz: usize,
) -> Vec<Vec<Id>> {
    let target_parents: BTreeMap<Id, Option<Id>> =
        upserts.into_iter().filter(|(id, _)| !deleted.contains(id)).collect();
    let new_ids = target_parents.keys().copied().filter(|id| !exists_before(id));
    chunk_by_depth(
        new_ids,
        |id| match (!deleted.contains(&id), target_parents.get(&id)) {
            (false, _) => None,
            (true, Some(&parent)) => parent,
            (true, None) => before_parent(id),
        },
        DepthOrder::RootToLeaf,
        chunk_sz,
    )
}

fn chunk_by_depth<Id: Copy + Ord>(
    ids: impl IntoIterator<Item = Id>,
    parent_of: impl Fn(Id) -> Option<Id>,
    order: DepthOrder,
    chunk_sz: usize,
) -> Vec<Vec<Id>> {
    let mut keyed: Vec<(usize, Id)> = ids
        .into_iter()
        .map(|id| {
            let (mut depth, mut cur) = (0usize, id);
            let mut visited = BTreeSet::from([cur]);
            while let Some(parent) = parent_of(cur) {
                if !visited.insert(parent) {
                    break;
                }
                depth = depth.saturating_add(1);
                cur = parent;
            }
            (depth, id)
        })
        .collect();
    match order {
        DepthOrder::LeafToRoot => keyed.sort_unstable_by_key(|&(d, id)| (Reverse(d), id)),
        DepthOrder::RootToLeaf => keyed.sort_unstable_by_key(|&(d, id)| (d, id)),
    }
    let ordered: Vec<Id> = keyed.into_iter().map(|(_, id)| id).collect();
    ordered.chunks(chunk_sz).map(<[Id]>::to_vec).collect()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use super::*;
    use shiro_domain::{
        ArchiveState, BookMetadataSnapshot, BookSnapshot, BookTitle, BookType, ContentHash,
        FileSize, GroupName, GroupSnapshot, PageCount, TagColor, TagName, TagSnapshot,
        TagValueRule, Timestamp,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn gid(n: u128) -> GroupId {
        GroupId::from_uuid(uuid::Uuid::from_u128(n))
    }

    fn tid(n: u128) -> TagId {
        TagId::from_uuid(uuid::Uuid::from_u128(n))
    }

    fn bid(n: u128) -> BookId {
        BookId::from_uuid(uuid::Uuid::from_u128(n))
    }

    fn group(id: GroupId, name: &str, parent_id: Option<GroupId>) -> Result<GroupSnapshot, Box<dyn std::error::Error>> {
        Ok(GroupSnapshot {
            id,
            name: GroupName::parse(name.to_owned())?,
            parent_id,
            archive_state: ArchiveState::Active,
            created_at: Timestamp::from_millis(1),
            updated_at: Timestamp::from_millis(1),
        })
    }

    fn tag(id: TagId, name: &str, parent_id: Option<TagId>) -> Result<TagSnapshot, Box<dyn std::error::Error>> {
        Ok(TagSnapshot {
            id,
            name: TagName::parse(name.to_owned())?,
            parent_id,
            color: TagColor::parse("#336699".to_owned())?,
            value_rule: TagValueRule::FlagOnly,
            created_at: Timestamp::from_millis(1),
            updated_at: Timestamp::from_millis(1),
        })
    }

    fn book(id: BookId, title: &str, group_id: Option<GroupId>) -> Result<BookSnapshot, Box<dyn std::error::Error>> {
        Ok(BookSnapshot {
            id,
            title: BookTitle::parse(title.to_owned())?,
            group_id,
            archive_state: ArchiveState::Active,
            book_type: BookType::Pdf,
            file_hash: ContentHash::from_bytes([7u8; 32]),
            file_size: FileSize::try_new(1024)?,
            page_count: PageCount::new(10),
            created_at: Timestamp::from_millis(1),
            updated_at: Timestamp::from_millis(1),
        })
    }

    fn test_cfg(max_cols_per_model: usize) -> Result<ValidatedRuntimeConfig, Box<dyn std::error::Error>> {
        let cols = NonZeroUsize::new(max_cols_per_model)
            .ok_or("max_cols_per_model must be non-zero")?;
        Ok(ValidatedRuntimeConfig::recommended_defaults(cols)?)
    }

    #[test]
    fn cyclic_swap_pure_fk_move_and_bystander_catalog_tracking() -> TestResult {
        let (g1, g2, g3, g4) = (gid(1), gid(2), gid(3), gid(4));
        let (t1, t2) = (tid(11), tid(12));
        let (b_move, b_new, b_bystander, b_meta, b_deleted) =
            (bid(101), bid(102), bid(103), bid(104), bid(105));

        let mut before = DomainSliceSnapshot::default();
        before.groups.insert(g1, group(g1, "Alpha", None)?);
        before.groups.insert(g2, group(g2, "Beta", None)?);
        before.groups.insert(g3, group(g3, "MoveOnly", Some(g1))?);
        before.groups.insert(g4, group(g4, "Unchanged", None)?);
        before.tags.insert(t1, tag(t1, "TagMove", None)?);
        before.tags.insert(t2, tag(t2, "TagParent", None)?);
        before.books.insert(b_move, book(b_move, "SameTitle", Some(g1))?);
        before.books.insert(b_deleted, book(b_deleted, "Doomed", Some(g1))?);
        before.book_directory.insert(
            b_bystander,
            (Some(g2), BookTitle::parse("Bystander".to_owned())?),
        );

        let mutation = SliceMutation {
            upsert_groups: vec![
                group(g1, "Beta", None)?,
                group(g2, "Alpha", None)?,
                group(g3, "MoveOnly", Some(g2))?,
                group(g4, "Unchanged", None)?,
            ],
            upsert_tags: vec![tag(t1, "TagMove", Some(t2))?],
            upsert_books: vec![
                book(b_move, "SameTitle", Some(g2))?,
                book(b_new, "BrandNew", Some(g1))?,
                book(b_deleted, "RenamedBeforeDelete", Some(g2))?,
            ],
            upsert_book_metadata: vec![
                (b_meta, BookMetadataSnapshot::default()),
                (b_deleted, BookMetadataSnapshot::default()),
            ],
            rename_books_title_only: vec![
                (b_bystander, BookTitle::parse("Bystander (2)".to_owned())?),
                (b_deleted, BookTitle::parse("DeletedBystander".to_owned())?),
            ],
            delete_books: vec![b_deleted],
            ..SliceMutation::default()
        };

        let cfg = test_cfg(16)?;
        let plan = ServerFourPhasePlan::plan(&before, &mutation, &cfg);

        let expected_sentinels = vec![
            EntityRef::Group(g1),
            EntityRef::Group(g2),
            EntityRef::Group(g3),
            EntityRef::Tag(t1),
            EntityRef::Book(b_move),
            EntityRef::Book(b_bystander),
        ]
        .into_iter()
        .map(|entity| (entity, temp_sentinel_name(entity)))
        .collect::<Vec<_>>();
        assert_eq!(plan.sentinel_renames, expected_sentinels);
        assert!(plan.root_to_leaf_group_inserts.is_empty());
        assert!(plan.root_to_leaf_tag_inserts.is_empty());
        assert_eq!(
            plan.affected_live_catalog_book_ids,
            vec![b_move, b_new, b_bystander, b_meta]
        );
        Ok(())
    }

    #[test]
    fn topological_delete_insert_chunking_and_cycle_guard() -> TestResult {
        let (root, mid, leaf_a, leaf_b, cyc_a, cyc_b, self_g) =
            (gid(1), gid(2), gid(3), gid(4), gid(5), gid(6), gid(7));
        let (new_root, new_mid, new_leaf) = (gid(20), gid(21), gid(22));
        let (t_root, t_leaf, t_new_root, t_new_leaf) = (tid(30), tid(31), tid(32), tid(33));

        let mut before = DomainSliceSnapshot::default();
        before.groups.insert(root, group(root, "R", None)?);
        before.groups.insert(mid, group(mid, "M", Some(root))?);
        before.groups.insert(leaf_a, group(leaf_a, "LA", Some(mid))?);
        before.groups.insert(leaf_b, group(leaf_b, "LB", Some(mid))?);
        before.groups.insert(cyc_a, group(cyc_a, "CA", Some(cyc_b))?);
        before.groups.insert(cyc_b, group(cyc_b, "CB", Some(cyc_a))?);
        before.groups.insert(self_g, group(self_g, "SG", Some(self_g))?);
        before.tags.insert(t_root, tag(t_root, "TR", None)?);
        before.tags.insert(t_leaf, tag(t_leaf, "TL", Some(t_root))?);

        let mutation = SliceMutation {
            delete_groups: vec![root, mid, leaf_b, leaf_a, cyc_a, cyc_b, self_g],
            delete_tags: vec![t_root, t_leaf],
            upsert_groups: vec![
                group(new_leaf, "NL", Some(new_mid))?,
                group(new_mid, "NM", Some(new_root))?,
                group(new_root, "NR", None)?,
            ],
            upsert_tags: vec![
                tag(t_new_leaf, "TNL", Some(t_new_root))?,
                tag(t_new_root, "TNR", None)?,
            ],
            ..SliceMutation::default()
        };

        let cfg = test_cfg(16)?;
        let chunk_sz = cfg.relational_batch_chunk_size().get();
        let plan = ServerFourPhasePlan::plan(&before, &mutation, &cfg);

        assert!(plan.leaf_to_root_group_deletes.iter().all(|c| !c.is_empty() && c.len() <= chunk_sz));
        assert!(plan.root_to_leaf_group_inserts.iter().all(|c| !c.is_empty() && c.len() <= chunk_sz));
        assert!(plan.leaf_to_root_tag_deletes.iter().all(|c| !c.is_empty() && c.len() <= chunk_sz));
        assert!(plan.root_to_leaf_tag_inserts.iter().all(|c| !c.is_empty() && c.len() <= chunk_sz));

        let del_groups: Vec<GroupId> = plan
            .leaf_to_root_group_deletes
            .iter()
            .flatten()
            .copied()
            .collect();
        let pos = |id: GroupId| del_groups.iter().position(|&x| x == id);
        assert!(pos(leaf_a) < pos(mid));
        assert!(pos(leaf_b) < pos(mid));
        assert!(pos(mid) < pos(root));
        assert_eq!(del_groups.len(), 7);

        let ins_groups: Vec<GroupId> = plan
            .root_to_leaf_group_inserts
            .iter()
            .flatten()
            .copied()
            .collect();
        assert_eq!(ins_groups, vec![new_root, new_mid, new_leaf]);

        let del_tags: Vec<TagId> = plan.leaf_to_root_tag_deletes.iter().flatten().copied().collect();
        assert_eq!(del_tags, vec![t_leaf, t_root]);

        let ins_tags: Vec<TagId> = plan.root_to_leaf_tag_inserts.iter().flatten().copied().collect();
        assert_eq!(ins_tags, vec![t_new_root, t_new_leaf]);
        Ok(())
    }

    #[test]
    fn orders_new_groups_across_reparented_existing_ancestor() -> TestResult {
        let (existing_root, existing_mid, new_root, new_leaf) =
            (gid(10), gid(11), gid(90), gid(5));
        let mut before = DomainSliceSnapshot::default();
        before.groups.insert(existing_root, group(existing_root, "ER", None)?);
        before.groups.insert(existing_mid, group(existing_mid, "EM", None)?);

        // existing_root -> new_root (id=90) -> existing_mid -> new_leaf (id=5)
        let mutation = SliceMutation {
            upsert_groups: vec![
                group(new_leaf, "NL", Some(existing_mid))?,
                group(existing_mid, "EM", Some(new_root))?,
                group(new_root, "NR", Some(existing_root))?,
            ],
            ..SliceMutation::default()
        };

        let cfg = test_cfg(16)?;
        let plan = ServerFourPhasePlan::plan(&before, &mutation, &cfg);
        let inserted: Vec<GroupId> = plan
            .root_to_leaf_group_inserts
            .iter()
            .flatten()
            .copied()
            .collect();
        assert_eq!(inserted, vec![new_root, new_leaf]);
        assert_eq!(
            plan.sentinel_renames,
            vec![(
                EntityRef::Group(existing_mid),
                temp_sentinel_name(EntityRef::Group(existing_mid))
            )]
        );
        Ok(())
    }

    #[test]
    fn enforces_chunk_size_across_multi_chunk_deletes_and_inserts() -> TestResult {
        let cfg = test_cfg(16)?;
        let chunk_sz = cfg.relational_batch_chunk_size().get();
        let total = chunk_sz.saturating_add(3);

        let mut before = DomainSliceSnapshot::default();
        let mut mutation = SliceMutation::default();
        for idx in 0..total {
            let idx_u128 = u128::try_from(idx)?;
            let id = gid(1_000 + idx_u128);
            let parent = idx_u128.checked_sub(1).map(|p| gid(1_000 + p));
            before
                .groups
                .insert(id, group(id, &format!("del-{idx}"), parent)?);
            mutation.delete_groups.push(id);

            let new_id = gid(2_000 + idx_u128);
            let new_parent = idx_u128.checked_sub(1).map(|p| gid(2_000 + p));
            mutation
                .upsert_groups
                .push(group(new_id, &format!("ins-{idx}"), new_parent)?);
        }

        let plan = ServerFourPhasePlan::plan(&before, &mutation, &cfg);
        assert_eq!(plan.leaf_to_root_group_deletes.len(), 2);
        assert_eq!(plan.leaf_to_root_group_deletes.first().map(Vec::len), Some(chunk_sz));
        assert_eq!(plan.leaf_to_root_group_deletes.get(1).map(Vec::len), Some(3));
        assert_eq!(plan.root_to_leaf_group_inserts.len(), 2);
        assert_eq!(plan.root_to_leaf_group_inserts.first().map(Vec::len), Some(chunk_sz));
        assert_eq!(plan.root_to_leaf_group_inserts.get(1).map(Vec::len), Some(3));

        let deepest_del = gid(1_000 + u128::try_from(total - 1)?);
        let root_del = gid(1_000);
        assert_eq!(
            plan.leaf_to_root_group_deletes.first().and_then(|c| c.first()),
            Some(&deepest_del)
        );
        assert_eq!(
            plan.leaf_to_root_group_deletes.last().and_then(|c| c.last()),
            Some(&root_del)
        );

        let root_ins = gid(2_000);
        let deepest_ins = gid(2_000 + u128::try_from(total - 1)?);
        assert_eq!(
            plan.root_to_leaf_group_inserts.first().and_then(|c| c.first()),
            Some(&root_ins)
        );
        assert_eq!(
            plan.root_to_leaf_group_inserts.last().and_then(|c| c.last()),
            Some(&deepest_ins)
        );
        Ok(())
    }

    #[test]
    fn empty_mutation_produces_empty_plan() -> TestResult {
        let cfg = test_cfg(16)?;
        let plan = ServerFourPhasePlan::plan(
            &DomainSliceSnapshot::default(),
            &SliceMutation::default(),
            &cfg,
        );
        assert_eq!(plan, ServerFourPhasePlan::default());
        Ok(())
    }
}
