use std::collections::HashMap;

use uuid::Uuid;

use crate::{
    application::library::{
        book::errors::BookApplicationError,
        errors::LibraryApplicationError,
        ports::{TagRepository, TagTransaction},
        tag::{
            commands::{
                BindBookTagCommand, DefineTagCommand, MoveTagCommand, RecolorTagCommand,
                RenameTagCommand, UnbindBookTagCommand, UndefineTagCommand,
            },
            dto::{BookTagOutput, TagDefinitionOutput, TagTreeNodeOutput},
            errors::TagApplicationError,
            queries::GetBookTagsQuery,
        },
    },
    domain::library::{
        book::value_objects::BookId,
        tag::{
            entity::{BookTag, TagDefinition},
            errors::TagDomainError,
            tree::TagTree,
            value_objects::{BookTagStatus, TagColor, TagId, TagName, TagValueRule},
        },
    },
    infrastructure::db::{
        models::{BookRecord, BookTagRecord, TagDefinitionRecord},
        scalars::{DbTagValueRule, DbTimestamp},
    },
};

#[derive(Clone)]
pub struct TagCommandService<R> {
    repository: R,
}

impl<R> TagCommandService<R> {
    pub fn new(repository: R) -> Self {
        Self { repository }
    }
}

impl<R: TagRepository> TagCommandService<R> {
    pub async fn define_tag(
        &mut self,
        command: DefineTagCommand,
    ) -> Result<TagDefinitionOutput, LibraryApplicationError> {
        let id = TagId::parse(command.id)?;
        let name = TagName::parse(command.name)?;
        let parent_id = command.parent_id.map(TagId::parse).transpose()?;
        let color = TagColor::parse(command.color)?;
        let value_rule = TagValueRule::new(command.allows_value, command.value_regex)?;
        let tag_def = self
            .repository
            .create(TagDefinition::new(id, name, parent_id, color, value_rule)?)
            .await?;
        Ok(tag_def.into())
    }

    pub async fn undefine_tag(
        &mut self,
        command: UndefineTagCommand,
    ) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(command.id)?;
        let mut tx = self.repository.begin_transaction().await?;
        let mut tree = TagTree::new(tx.list_definitions().await?)?;
        let undefine_plan = tree.plan_undefine(&id, command.strategy)?;
        for (index, change) in undefine_plan.promoted_children().iter().enumerate() {
            let child = tree
                .definition(change.id())
                .ok_or(TagDomainError::NotFound)?;
            if tree.has_sibling_name(change.parent_id(), child.name(), Some(&id)) {
                return Err(TagApplicationError::SiblingNameConflict.into());
            }
            for previous in &undefine_plan.promoted_children()[..index] {
                let previous = tree
                    .definition(previous.id())
                    .ok_or(TagDomainError::NotFound)?;
                if previous.name() == child.name() {
                    return Err(TagApplicationError::SiblingNameConflict.into());
                }
            }
        }
        let collides_with_removed_parent = {
            let target_name = tree.definition(&id).ok_or(TagDomainError::NotFound)?.name();
            undefine_plan.promoted_children().iter().any(|change| {
                tree.definition(change.id())
                    .is_some_and(|child| child.name() == target_name)
            })
        };
        let (removed_ids, promoted_children) = undefine_plan.into_parts();
        if collides_with_removed_parent {
            // `tag_definitions.parent_id` uses `ON DELETE RESTRICT`, so children must be re-parented
            // before deleting the parent. Vacate the parent's `(parent_id, name)` unique-index slot
            // inside this transaction so a same-named child can be promoted without a constraint error.
            let temp_name = {
                let target = tree.definition(&id).ok_or(TagDomainError::NotFound)?;
                let target_name = target.name();
                let target_parent_id = target.parent_id();
                loop {
                    let candidate =
                        TagName::parse(format!("removed.{}", Uuid::now_v7().simple()))
                            .expect("temporary tag name is valid");
                    if &candidate != target_name
                        && !tree.has_sibling_name(target_parent_id, &candidate, Some(&id))
                        && !promoted_children.iter().any(|change| {
                            tree.definition(change.id())
                                .is_some_and(|child| child.name() == &candidate)
                        })
                    {
                        break candidate;
                    }
                }
            };
            let target = tree.definition_mut(&id).ok_or(TagDomainError::NotFound)?;
            let patch = target.rename(temp_name)?;
            tx.apply_definition_change(patch).await?;
        }
        for change in promoted_children {
            let (child_id, parent_id) = change.into_parts();
            let definition = tree
                .definition_mut(&child_id)
                .ok_or(TagDomainError::NotFound)?;
            let patch = definition.change_parent(parent_id)?;
            tx.apply_definition_change(patch).await?;
        }
        let removed_definitions = tree.take_definitions(&removed_ids)?;
        tx.delete_definitions(removed_definitions).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn rename_tag(
        &mut self,
        command: RenameTagCommand,
    ) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(command.id)?;
        let name = TagName::parse(command.name)?;
        let mut tx = self.repository.begin_transaction().await?;
        let mut definition = tx.find_definition_by_id(&id).await?;
        let patch = definition.rename(name)?;
        tx.apply_definition_change(patch).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn recolor_tag(
        &mut self,
        command: RecolorTagCommand,
    ) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(command.id)?;
        let color = TagColor::parse(command.color)?;
        let mut tx = self.repository.begin_transaction().await?;
        let mut definition = tx.find_definition_by_id(&id).await?;
        let patch = definition.recolor(color)?;
        tx.apply_definition_change(patch).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn move_tag(
        &mut self,
        command: MoveTagCommand,
    ) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(command.id)?;
        let parent_id = command.parent_id.map(TagId::parse).transpose()?;
        let mut tx = self.repository.begin_transaction().await?;
        let mut tree = TagTree::new(tx.list_definitions().await?)?;
        let change = tree.plan_move(&id, parent_id.as_ref())?;
        let tag_name = tree.definition(&id).ok_or(TagDomainError::NotFound)?.name();
        if tree.has_sibling_name(change.parent_id(), tag_name, Some(&id)) {
            return Err(TagApplicationError::SiblingNameConflict.into());
        }
        let (tag_id, new_parent_id) = change.into_parts();
        let definition = tree
            .definition_mut(&tag_id)
            .ok_or(TagDomainError::NotFound)?;
        let patch = definition.change_parent(new_parent_id)?;
        tx.apply_definition_change(patch).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn bind_book_tag(
        &mut self,
        command: BindBookTagCommand,
    ) -> Result<(), LibraryApplicationError> {
        let tag_id = TagId::parse(command.tag_id)?;
        let book_id = BookId::parse(command.book_id)?;
        let mut tx = self.repository.begin_transaction().await?;
        let definition = tx.find_definition_by_id(&tag_id).await?;
        let binding = BookTag::new(&definition, book_id, command.value)?;
        if !tx.active_book_exists(binding.book_id()).await? {
            return Err(BookApplicationError::NotFound.into());
        }
        if let Some(mut existing) = tx.find_binding(binding.book_id(), binding.tag_id()).await? {
            let patch = existing.rebind(&definition, binding.into_inner().value)?;
            tx.apply_binding_change(patch).await?;
        } else {
            tx.create_binding(binding).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn unbind_book_tag(
        &mut self,
        command: UnbindBookTagCommand,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(command.book_id)?;
        let tag_id = TagId::parse(command.tag_id)?;
        let mut tx = self.repository.begin_transaction().await?;
        if let Some(binding) = tx.find_binding(&book_id, &tag_id).await? {
            if binding.status() != BookTagStatus::Active {
                if !tx.active_book_exists(&book_id).await? {
                    return Err(BookApplicationError::NotFound.into());
                }
            } else {
                tx.delete_binding(binding).await?;
            }
        } else {
            if !tx.definition_exists(&tag_id).await? {
                return Err(TagDomainError::NotFound.into());
            }
            if !tx.active_book_exists(&book_id).await? {
                return Err(BookApplicationError::NotFound.into());
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct TagQueryService {
    db: toasty::Db,
}

impl TagQueryService {
    pub fn new(db: toasty::Db) -> Self {
        Self { db }
    }

    pub async fn get_tree(&self) -> Result<Vec<TagTreeNodeOutput>, LibraryApplicationError> {
        type TagDefinitionRow = (
            Uuid,
            String,
            Option<Uuid>,
            String,
            DbTagValueRule,
            DbTimestamp,
            DbTimestamp,
        );
        let mut db = self.db.clone();
        let f = TagDefinitionRecord::fields();
        let rows: Vec<TagDefinitionRow> = TagDefinitionRecord::all()
            .order_by(f.name().asc())
            .order_by(f.id().asc())
            .select((
                f.id(),
                f.name(),
                f.parent_id(),
                f.color(),
                f.value_rule(),
                f.created_at(),
                f.updated_at(),
            ))
            .exec(&mut db)
            .await
            .map_err(|e| TagApplicationError::Storage(e.into()))?;

        let mut children_by_parent: HashMap<Option<Uuid>, Vec<(Uuid, TagDefinitionOutput)>> =
            HashMap::new();
        for (
            id,
            name,
            parent_id,
            color,
            DbTagValueRule(allows_value, value_regex),
            created_at,
            updated_at,
        ) in rows
        {
            let output = TagDefinitionOutput {
                id: id.to_string(),
                name,
                parent_id: parent_id.map(|pid| pid.to_string()),
                color,
                allows_value,
                value_regex,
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
            children_by_parent: &mut HashMap<Option<Uuid>, Vec<(Uuid, TagDefinitionOutput)>>,
        ) -> Vec<TagTreeNodeOutput> {
            let Some(entries) = children_by_parent.remove(&parent_id) else {
                return Vec::new();
            };
            entries
                .into_iter()
                .map(|(id, tag)| TagTreeNodeOutput {
                    tag,
                    children: build_nodes(Some(id), children_by_parent),
                })
                .collect()
        }

        Ok(build_nodes(None, &mut children_by_parent))
    }

    pub async fn get_book_tags(
        &self,
        query: GetBookTagsQuery,
    ) -> Result<Vec<BookTagOutput>, LibraryApplicationError> {
        self.query_book_tags(query, false).await
    }

    pub async fn get_archived_book_tags(
        &self,
        query: GetBookTagsQuery,
    ) -> Result<Vec<BookTagOutput>, LibraryApplicationError> {
        self.query_book_tags(query, true).await
    }

    async fn query_book_tags(
        &self,
        query: GetBookTagsQuery,
        archived: bool,
    ) -> Result<Vec<BookTagOutput>, LibraryApplicationError> {
        let book_uuid =
            Uuid::parse_str(&query.book_id).map_err(|_| BookApplicationError::InvalidId)?;
        let mut db = self.db.clone();

        let bf = BookRecord::fields();
        let book_status_filter = if archived {
            bf.archived_at().is_some()
        } else {
            bf.archived_at().is_none()
        };
        let book_exists: Option<Uuid> =
            BookRecord::filter(bf.id().eq(book_uuid).and(book_status_filter))
                .select(bf.id())
                .first()
                .exec(&mut db)
                .await
                .map_err(|e| TagApplicationError::Storage(e.into()))?;
        if book_exists.is_none() {
            return Err(BookApplicationError::NotFound.into());
        }

        let tf = BookTagRecord::fields();
        let tag_status_filter = if archived {
            tf.archived_at().is_some()
        } else {
            tf.archived_at().is_none()
        };
        let rows: Vec<(Uuid, Option<String>)> =
            BookTagRecord::filter(tf.book_id().eq(book_uuid).and(tag_status_filter))
                .order_by(tf.tag_id().asc())
                .select((tf.tag_id(), tf.value()))
                .exec(&mut db)
                .await
                .map_err(|e| TagApplicationError::Storage(e.into()))?;

        Ok(rows
            .into_iter()
            .map(|(tag_id, value)| BookTagOutput {
                tag_id: tag_id.to_string(),
                value,
            })
            .collect())
    }
}
