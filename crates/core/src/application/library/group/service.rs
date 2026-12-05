use std::collections::{HashMap, HashSet, VecDeque};

use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    application::library::{
        book::errors::BookApplicationError,
        errors::LibraryApplicationError,
        group::{
            commands::GroupCommand,
            dto::{GroupOutput, GroupTreeNodeOutput},
            errors::GroupApplicationError,
        },
        ports::{
            GroupRepository, GroupTransaction, InvalidationSink, LibraryInvalidation,
            NoopInvalidationSink,
        },
    },
    domain::library::{
        book::value_objects::{BookId, BookStatus},
        group::{
            entity::BookGroup,
            errors::GroupDomainError,
            tree::GroupTree,
            value_objects::{GroupId, GroupName, GroupStatus},
        },
        tag::value_objects::BookTagStatus,
    },
    infrastructure::db::{models::BookGroupRecord, scalars::DbTimestamp},
};

pub struct GroupCommandService<'a, R, S = NoopInvalidationSink> {
    repository: &'a R,
    invalidation_sink: &'a S,
}

impl<R, S> Clone for GroupCommandService<'_, R, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<R, S> Copy for GroupCommandService<'_, R, S> {}

impl<'a, R> GroupCommandService<'a, R, NoopInvalidationSink> {
    pub const fn new(repository: &'a R) -> Self {
        Self {
            repository,
            invalidation_sink: &NoopInvalidationSink,
        }
    }
}

impl<'a, R, S> GroupCommandService<'a, R, S> {
    pub const fn with_invalidation_sink(
        repository: &'a R,
        invalidation_sink: &'a S,
    ) -> Self {
        Self {
            repository,
            invalidation_sink,
        }
    }
}

fn available_restore_group_name(
    occupied: &HashSet<String>,
    original: &GroupName,
) -> Result<GroupName, LibraryApplicationError> {
    let original_name: &String = original.as_ref();
    if !occupied.contains(original_name) {
        return Ok(original.clone());
    }
    for suffix in 1..=1024 {
        let candidate = format!("{original_name} ({suffix})");
        if !occupied.contains(&candidate) {
            return Ok(GroupName::parse(candidate)?);
        }
    }
    Err(GroupApplicationError::SiblingNameConflict.into())
}

fn deduplicate_group_ids(ids: &[String]) -> Result<Vec<GroupId>, GroupDomainError> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut result = Vec::with_capacity(ids.len());
    for raw in ids {
        let id = GroupId::parse(raw)?;
        if seen.insert(id.clone()) {
            result.push(id);
        }
    }
    Ok(result)
}

/// Orders `groups` so every child/descendant is deleted before any group referencing it via
/// `parent_id` or `archived_root_group_id` (`ON DELETE RESTRICT`).
fn order_groups_for_deletion(groups: Vec<BookGroup>) -> Vec<BookGroup> {
    let n = groups.len();
    if n <= 1 {
        return groups;
    }

    let id_to_idx: HashMap<GroupId, usize> = groups
        .iter()
        .enumerate()
        .map(|(idx, g)| (g.id().clone(), idx))
        .collect();
    let mut dependent_count = vec![0usize; n];
    let mut parents_of: Vec<Vec<usize>> = vec![Vec::new(); n];

    for (idx, group) in groups.iter().enumerate() {
        let mut refs = [None, None];
        if let Some(pid) = group.parent_id()
            && let Some(&p_idx) = id_to_idx.get(pid)
            && p_idx != idx
        {
            refs[0] = Some(p_idx);
        }
        if let Some(rid) = group.archived_root_group_id()
            && let Some(&r_idx) = id_to_idx.get(rid)
            && r_idx != idx
            && refs[0] != Some(r_idx)
        {
            refs[1] = Some(r_idx);
        }
        for target_idx in refs.into_iter().flatten() {
            dependent_count[target_idx] += 1;
            parents_of[idx].push(target_idx);
        }
    }

    let mut queue: VecDeque<usize> = dependent_count
        .iter()
        .enumerate()
        .filter_map(|(idx, &cnt)| (cnt == 0).then_some(idx))
        .collect();
    let mut slots: Vec<Option<BookGroup>> = groups.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(n);

    while let Some(idx) = queue.pop_front() {
        if let Some(group) = slots[idx].take() {
            ordered.push(group);
        }
        for &target_idx in &parents_of[idx] {
            dependent_count[target_idx] = dependent_count[target_idx].saturating_sub(1);
            if dependent_count[target_idx] == 0 {
                queue.push_back(target_idx);
            }
        }
    }

    for slot in slots.into_iter().flatten() {
        ordered.push(slot);
    }

    ordered
}

impl<R, S> GroupCommandService<'_, R, S>
where
    R: GroupRepository,
    S: InvalidationSink,
{
    pub async fn execute(&self, command: GroupCommand) -> Result<(), LibraryApplicationError> {
        match command {
            GroupCommand::Create { id, name, parent_id } => self.create_group(id, name, parent_id).await,
            GroupCommand::Rename { id, name } => self.rename_group(id, name).await,
            GroupCommand::Move { id, parent_id } => self.move_group(id, parent_id).await,
            GroupCommand::Dissolve { id } => self.dissolve_group(id).await,
            GroupCommand::Archive { id } => self.archive_group(id).await,
            GroupCommand::Restore { id } => self.restore_group(id).await,
            GroupCommand::PurgeArchived { ids } => self.purge_archived_groups(ids).await,
        }
    }

    async fn create_group(
        &self,
        id: String,
        name: String,
        parent_id: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let id = GroupId::parse(id)?;
        let name = GroupName::parse(name)?;
        let parent_id = parent_id.map(GroupId::parse).transpose()?;
        let group = BookGroup::new(id, name, parent_id)?;

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        if let Some(parent_id) = group.parent_id()
            && !matches!(tx.group_status(parent_id).await?, Some(GroupStatus::Active))
        {
            return Err(GroupApplicationError::ParentNotFound.into());
        }
        tx.create_group(group).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::GroupTreeChanged);
        Ok(())
    }

    async fn rename_group(&self, id: String, name: String) -> Result<(), LibraryApplicationError> {
        let id = GroupId::parse(id)?;
        let name = GroupName::parse(name)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut group = tx.find_group_by_id(&id).await?;
        let patch = group.rename(name)?;
        tx.apply_group_change(patch).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::GroupTreeChanged);
        Ok(())
    }

    async fn move_group(
        &self,
        id: String,
        parent_id: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let id = GroupId::parse(id)?;
        let parent_id = parent_id.map(GroupId::parse).transpose()?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;

        match tx.group_status(&id).await? {
            None => return Err(GroupDomainError::NotFound.into()),
            Some(GroupStatus::Archived { .. }) => {
                return Err(GroupDomainError::AlreadyArchived.into());
            }
            Some(GroupStatus::Active) => {}
        }
        if let Some(ref pid) = parent_id {
            if pid == &id {
                return Err(GroupDomainError::InvalidMove.into());
            }
            if !matches!(tx.group_status(pid).await?, Some(GroupStatus::Active)) {
                return Err(GroupApplicationError::ParentNotFound.into());
            }
        }

        let mut tree = GroupTree::new(tx.list_active_groups().await?)?;
        let change = tree.plan_move(&id, parent_id.as_ref())?;
        let group_name = tree.group(&id).ok_or(GroupDomainError::NotFound)?.name();
        if tree.has_sibling_name(change.parent_id(), group_name, Some(&id)) {
            return Err(GroupApplicationError::SiblingNameConflict.into());
        }
        let (group_id, new_parent_id) = change.into_parts();
        let group = tree
            .group_mut(&group_id)
            .ok_or(GroupDomainError::NotFound)?;
        let patch = group.change_parent(new_parent_id)?;
        tx.apply_group_change(patch).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::GroupTreeChanged);
        Ok(())
    }

    async fn dissolve_group(&self, id: String) -> Result<(), LibraryApplicationError> {
        let id = GroupId::parse(id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;

        match tx.group_status(&id).await? {
            None => return Err(GroupDomainError::NotFound.into()),
            Some(GroupStatus::Archived { .. }) => {
                return Err(GroupDomainError::AlreadyArchived.into());
            }
            Some(GroupStatus::Active) => {}
        }

        let mut tree = GroupTree::new(tx.list_active_groups().await?)?;
        let dissolve_plan = tree.plan_dissolve(&id)?;
        for (index, change) in dissolve_plan.promoted_children().iter().enumerate() {
            let child = tree
                .group(change.id())
                .ok_or(GroupDomainError::NotFound)?;
            if tree.has_sibling_name(change.parent_id(), child.name(), Some(&id)) {
                return Err(GroupApplicationError::SiblingNameConflict.into());
            }
            for previous in &dissolve_plan.promoted_children()[..index] {
                let previous = tree
                    .group(previous.id())
                    .ok_or(GroupDomainError::NotFound)?;
                if previous.name() == child.name() {
                    return Err(GroupApplicationError::SiblingNameConflict.into());
                }
            }
        }

        let mut active_books = tx
            .list_active_books_in_groups(std::slice::from_ref(&id))
            .await?;
        if !active_books.is_empty() {
            let mut occupied_titles = tx
                .list_active_titles_in_group(dissolve_plan.target_parent_id())
                .await?;
            for book in &active_books {
                if !occupied_titles.insert(book.title().as_str().to_owned()) {
                    return Err(BookApplicationError::TitleConflict.into());
                }
            }
        }

        let collides_with_removed_parent = {
            let target_name = tree.group(&id).ok_or(GroupDomainError::NotFound)?.name();
            dissolve_plan.promoted_children().iter().any(|change| {
                tree.group(change.id())
                    .is_some_and(|child| child.name() == target_name)
            })
        };

        let (_, target_parent_id, promoted_children) = dissolve_plan.into_parts();
        if collides_with_removed_parent {
            // `book_groups.parent_id` uses `ON DELETE RESTRICT`, so children must be re-parented
            // before deleting the parent. Vacate the parent's active unique-index slot inside this
            // transaction so a same-named child can be promoted without constraint errors.
            let temp_name = {
                let target = tree.group(&id).ok_or(GroupDomainError::NotFound)?;
                let target_name = target.name();
                let target_parent = target.parent_id();
                loop {
                    let candidate =
                        GroupName::parse(format!("dissolved.{}", Uuid::now_v7().simple()))
                            .expect("temporary group name is valid");
                    if &candidate != target_name
                        && !tree.has_sibling_name(target_parent, &candidate, Some(&id))
                        && !promoted_children.iter().any(|change| {
                            tree.group(change.id())
                                .is_some_and(|child| child.name() == &candidate)
                        })
                    {
                        break candidate;
                    }
                }
            };
            let target = tree.group_mut(&id).ok_or(GroupDomainError::NotFound)?;
            let patch = target.rename(temp_name)?;
            tx.apply_group_change(patch).await?;
        }

        for change in promoted_children {
            let (child_id, new_parent_id) = change.into_parts();
            let child = tree
                .group_mut(&child_id)
                .ok_or(GroupDomainError::NotFound)?;
            let patch = child.change_parent(new_parent_id)?;
            tx.apply_group_change(patch).await?;
        }

        let mut moved_book_ids = Vec::with_capacity(active_books.len());
        for book in &mut active_books {
            let change = book.move_to_group(target_parent_id.clone())?;
            tx.apply_book_change(change).await?;
            moved_book_ids.push(book.id().clone());
        }

        let mut archived_children = tx
            .list_independent_archived_child_groups(std::slice::from_ref(&id))
            .await?;
        for child in &mut archived_children {
            let patch = child.reparent_while_archived(target_parent_id.clone())?;
            tx.apply_group_change(patch).await?;
        }

        let mut archived_books = tx
            .list_independent_archived_books_in_groups(std::slice::from_ref(&id))
            .await?;
        for book in &mut archived_books {
            let patch = book.reparent_while_archived(target_parent_id.clone())?;
            tx.apply_book_change(patch).await?;
        }

        let archived_items_affected = !archived_children.is_empty() || !archived_books.is_empty();
        let removed_groups = tree.take_groups(std::slice::from_ref(&id))?;
        tx.delete_groups(removed_groups).await?;
        tx.commit().await?;

        self.invalidation_sink
            .invalidate(LibraryInvalidation::GroupDissolved {
                moved_book_ids,
                archived_items_affected,
            });
        Ok(())
    }

    async fn archive_group(&self, id: String) -> Result<(), LibraryApplicationError> {
        let id = GroupId::parse(id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;

        match tx.group_status(&id).await? {
            None => return Err(GroupDomainError::NotFound.into()),
            Some(GroupStatus::Archived { .. }) => {
                return Err(GroupDomainError::AlreadyArchived.into());
            }
            Some(GroupStatus::Active) => {}
        }

        let mut tree = GroupTree::new(tx.list_active_groups().await?)?;
        let subtree_ids = tree.collect_subtree_ids(&id)?;
        let mut active_books = tx.list_active_books_in_groups(&subtree_ids).await?;

        let now = Timestamp::now();
        for (idx, group_id) in subtree_ids.iter().enumerate() {
            let root_ref = if idx == 0 { None } else { Some(id.clone()) };
            let group = tree
                .group_mut(group_id)
                .ok_or(GroupDomainError::NotFound)?;
            let patch = group.archive(now, root_ref)?;
            tx.apply_group_change(patch).await?;
        }

        let mut book_ids = Vec::with_capacity(active_books.len());
        for book in &mut active_books {
            let patch = book.archive_with_group(id.clone(), now)?;
            tx.apply_book_change(patch).await?;
            book_ids.push(book.id().clone());
        }

        if !book_ids.is_empty() {
            for mut metadata in tx.find_metadata_by_book_ids(&book_ids).await? {
                if metadata.status() == BookStatus::Active {
                    let patch = metadata.archive()?;
                    tx.apply_metadata_change(patch).await?;
                }
            }
            for mut binding in tx.list_tag_bindings(&book_ids).await? {
                if binding.status() == BookTagStatus::Active {
                    let patch = binding.archive()?;
                    tx.apply_tag_binding_change(patch).await?;
                }
            }
        }

        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::GroupArchived { book_ids });
        Ok(())
    }

    async fn restore_group(&self, id: String) -> Result<(), LibraryApplicationError> {
        let id = GroupId::parse(id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut root_group = tx.find_group_by_id(&id).await?;

        match root_group.status() {
            GroupStatus::Active => return Err(GroupDomainError::NotArchived.into()),
            GroupStatus::Archived {
                archived_root_group_id: Some(_),
                ..
            } => return Err(GroupDomainError::ArchivedWithParent.into()),
            GroupStatus::Archived {
                archived_root_group_id: None,
                ..
            } => {}
        }

        let target_parent_id = if let Some(parent_id) = root_group.parent_id() {
            if matches!(tx.group_status(parent_id).await?, Some(GroupStatus::Active)) {
                Some(parent_id.clone())
            } else {
                None
            }
        } else {
            None
        };

        let occupied_names = tx
            .list_active_group_names_under(target_parent_id.as_ref())
            .await?;
        let restored_name = available_restore_group_name(&occupied_names, root_group.name())?;
        let now = Timestamp::now();

        let patch = root_group.restore(restored_name, target_parent_id, now)?;
        tx.apply_group_change(patch).await?;

        let mut descendant_groups = tx
            .list_groups_archived_under_roots(std::slice::from_ref(&id))
            .await?;
        for group in &mut descendant_groups {
            let patch = group.restore_with_root(&id, now)?;
            tx.apply_group_change(patch).await?;
        }

        let mut books = tx
            .list_books_archived_under_roots(std::slice::from_ref(&id))
            .await?;
        let mut book_ids = Vec::with_capacity(books.len());
        for book in &mut books {
            let patch = book.restore_with_group(&id, now)?;
            tx.apply_book_change(patch).await?;
            book_ids.push(book.id().clone());
        }

        if !book_ids.is_empty() {
            for mut metadata in tx.find_metadata_by_book_ids(&book_ids).await? {
                if metadata.status() != BookStatus::Active {
                    let patch = metadata.restore()?;
                    tx.apply_metadata_change(patch).await?;
                }
            }
            for mut binding in tx.list_tag_bindings(&book_ids).await? {
                if binding.status() != BookTagStatus::Active {
                    let patch = binding.restore()?;
                    tx.apply_tag_binding_change(patch).await?;
                }
            }
        }

        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::GroupRestored { book_ids });
        Ok(())
    }

    async fn purge_archived_groups(&self, ids: Vec<String>) -> Result<(), LibraryApplicationError> {
        let unique_ids = deduplicate_group_ids(&ids)?;
        if unique_ids.is_empty() {
            return Ok(());
        }

        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let root_groups = tx.find_groups_by_ids(&unique_ids).await?;
        let mut root_by_id: HashMap<GroupId, BookGroup> = root_groups
            .into_iter()
            .map(|group| (group.id().clone(), group))
            .collect();

        let mut all_removed_groups = Vec::new();
        let mut removed_set = HashSet::new();
        for id in &unique_ids {
            let Some(group) = root_by_id.remove(id) else {
                return Err(GroupDomainError::NotFound.into());
            };
            match group.status() {
                GroupStatus::Active => return Err(GroupDomainError::NotArchived.into()),
                GroupStatus::Archived {
                    archived_root_group_id: Some(_),
                    ..
                } => return Err(GroupDomainError::ArchivedWithParent.into()),
                GroupStatus::Archived {
                    archived_root_group_id: None,
                    ..
                } => {}
            }
            if removed_set.insert(group.id().clone()) {
                all_removed_groups.push(group);
            }
        }

        for group in tx.list_groups_archived_under_roots(&unique_ids).await? {
            if removed_set.insert(group.id().clone()) {
                all_removed_groups.push(group);
            }
        }
        let removed_group_ids: Vec<GroupId> = all_removed_groups
            .iter()
            .map(|group| group.id().clone())
            .collect();

        let purged_books = tx.list_books_archived_under_roots(&unique_ids).await?;
        let purged_book_ids: Vec<BookId> =
            purged_books.iter().map(|book| book.id().clone()).collect();
        tx.delete_books(purged_books).await?;

        let mut orphan_books = tx
            .list_independent_archived_books_in_groups(&removed_group_ids)
            .await?;
        for book in &mut orphan_books {
            let patch = book.reparent_while_archived(None)?;
            tx.apply_book_change(patch).await?;
        }

        let mut orphan_groups = tx
            .list_independent_archived_child_groups(&removed_group_ids)
            .await?;
        for group in &mut orphan_groups {
            if !removed_set.contains(group.id()) {
                let patch = group.reparent_while_archived(None)?;
                tx.apply_group_change(patch).await?;
            }
        }

        let ordered_removed_groups = order_groups_for_deletion(all_removed_groups);
        tx.delete_groups(ordered_removed_groups).await?;
        tx.commit().await?;

        self.invalidation_sink
            .invalidate(LibraryInvalidation::ArchivedGroupsPurged {
                group_ids: unique_ids,
                book_ids: purged_book_ids,
            });
        Ok(())
    }
}

#[derive(Clone)]
pub struct GroupQueryService {
    db: toasty::Db,
}

impl GroupQueryService {
    pub fn new(db: toasty::Db) -> Self {
        Self { db }
    }

    pub async fn project_group_tree(
        &self,
    ) -> Result<Vec<GroupTreeNodeOutput>, LibraryApplicationError> {
        type GroupRow = (
            Uuid,
            String,
            Option<Uuid>,
            DbTimestamp,
            DbTimestamp,
        );
        let mut db = self.db.clone();
        let gf = BookGroupRecord::fields();
        let rows: Vec<GroupRow> = BookGroupRecord::filter(gf.archived_at().is_none())
            .order_by(gf.name().asc())
            .order_by(gf.id().asc())
            .select((
                gf.id(),
                gf.name(),
                gf.parent_id(),
                gf.created_at(),
                gf.updated_at(),
            ))
            .exec(&mut db)
            .await
            .map_err(|e| GroupApplicationError::Storage(e.into()))?;

        let mut children_by_parent: HashMap<Option<Uuid>, Vec<(Uuid, GroupOutput)>> =
            HashMap::new();
        for (id, name, parent_id, created_at, updated_at) in rows {
            let output = GroupOutput {
                id: id.to_string(),
                name,
                parent_id: parent_id.map(|pid| pid.to_string()),
                created_at: created_at.0.to_string(),
                updated_at: updated_at.0.to_string(),
            };
            children_by_parent
                .entry(parent_id)
                .or_default()
                .push((id, output));
        }

        fn build_nodes(
            parent_id: Option<Uuid>,
            children_by_parent: &mut HashMap<Option<Uuid>, Vec<(Uuid, GroupOutput)>>,
        ) -> Vec<GroupTreeNodeOutput> {
            let Some(entries) = children_by_parent.remove(&parent_id) else {
                return Vec::new();
            };
            entries
                .into_iter()
                .map(|(id, group)| GroupTreeNodeOutput {
                    group,
                    children: build_nodes(Some(id), children_by_parent),
                })
                .collect()
        }

        Ok(build_nodes(None, &mut children_by_parent))
    }
}
