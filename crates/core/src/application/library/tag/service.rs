use std::collections::HashMap;

use uuid::Uuid;

use crate::{
    application::library::{
        book::errors::BookApplicationError,
        errors::LibraryApplicationError,
        ports::{
            InvalidationSink, LibraryInvalidation, NoopInvalidationSink, TagRepository,
            TagTransaction,
        },
        tag::{
            commands::TagCommand,
            dto::{BookTagIndexEntryDto, BookTagOutput, TagDefinitionOutput, TagTreeNodeOutput},
            errors::TagApplicationError,
        },
    },
    domain::library::{
        book::value_objects::BookId,
        tag::{
            entity::{BookTag, TagDefinition},
            errors::TagDomainError,
            tree::TagTree,
            value_objects::{
                BookTagStatus, TagColor, TagId, TagName, TagUndefineStrategy, TagValueRule,
            },
        },
    },
    infrastructure::db::{
        models::{BookTagRecord, TagDefinitionRecord},
        scalars::{DbTagValueRule, DbTimestamp},
    },
};

pub struct TagCommandService<'a, R, S = NoopInvalidationSink> {
    repository: &'a R,
    invalidation_sink: &'a S,
}

impl<R, S> Clone for TagCommandService<'_, R, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<R, S> Copy for TagCommandService<'_, R, S> {}

impl<'a, R> TagCommandService<'a, R, NoopInvalidationSink> {
    pub const fn new(repository: &'a R) -> Self {
        Self {
            repository,
            invalidation_sink: &NoopInvalidationSink,
        }
    }
}

impl<'a, R, S> TagCommandService<'a, R, S> {
    pub const fn with_invalidation_sink(repository: &'a R, invalidation_sink: &'a S) -> Self {
        Self {
            repository,
            invalidation_sink,
        }
    }
}

impl<R, S> TagCommandService<'_, R, S>
where
    R: TagRepository,
    S: InvalidationSink,
{
    pub async fn execute(&self, command: TagCommand) -> Result<(), LibraryApplicationError> {
        match command {
            TagCommand::Define { id, name, parent_id, color, allows_value, value_regex } => self.define_tag(id, name, parent_id, color, allows_value, value_regex).await,
            TagCommand::Undefine { id, strategy } => self.undefine_tag(id, strategy).await,
            TagCommand::Rename { id, name } => self.rename_tag(id, name).await,
            TagCommand::Recolor { id, color } => self.recolor_tag(id, color).await,
            TagCommand::Move { id, parent_id } => self.move_tag(id, parent_id).await,
            TagCommand::BindBook { book_id, tag_id, value } => self.bind_book_tag(book_id, tag_id, value).await,
            TagCommand::UnbindBook { book_id, tag_id } => self.unbind_book_tag(book_id, tag_id).await,
        }
    }

    async fn define_tag(
        &self,
        id: String,
        name: String,
        parent_id: Option<String>,
        color: String,
        allows_value: bool,
        value_regex: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(id)?;
        let name = TagName::parse(name)?;
        let parent_id = parent_id.map(TagId::parse).transpose()?;
        let color = TagColor::parse(color)?;
        let value_rule = TagValueRule::new(allows_value, value_regex)?;
        let definition = TagDefinition::new(id, name, parent_id, color, value_rule)?;
        self.repository.create(definition).await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::TagTreeChanged);
        Ok(())
    }

    async fn undefine_tag(
        &self,
        id: String,
        strategy: TagUndefineStrategy,
    ) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut tree = TagTree::new(tx.list_definitions().await?)?;
        let undefine_plan = tree.plan_undefine(&id, strategy)?;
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
        self.invalidation_sink
            .invalidate(LibraryInvalidation::TagUndefined);
        Ok(())
    }

    async fn rename_tag(&self, id: String, name: String) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(id)?;
        let name = TagName::parse(name)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut definition = tx.find_definition_by_id(&id).await?;
        let patch = definition.rename(name)?;
        tx.apply_definition_change(patch).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::TagTreeChanged);
        Ok(())
    }

    async fn recolor_tag(&self, id: String, color: String) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(id)?;
        let color = TagColor::parse(color)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut definition = tx.find_definition_by_id(&id).await?;
        let patch = definition.recolor(color)?;
        tx.apply_definition_change(patch).await?;
        tx.commit().await?;
        self.invalidation_sink
            .invalidate(LibraryInvalidation::TagTreeChanged);
        Ok(())
    }

    async fn move_tag(
        &self,
        id: String,
        parent_id: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let id = TagId::parse(id)?;
        let parent_id = parent_id.map(TagId::parse).transpose()?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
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
        self.invalidation_sink
            .invalidate(LibraryInvalidation::TagTreeChanged);
        Ok(())
    }

    async fn bind_book_tag(
        &self,
        book_id: String,
        tag_id: String,
        value: Option<String>,
    ) -> Result<(), LibraryApplicationError> {
        let tag_id = TagId::parse(tag_id)?;
        let book_id = BookId::parse(book_id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let definition = tx.find_definition_by_id(&tag_id).await?;
        let binding = BookTag::new(&definition, book_id.clone(), value)?;
        if !tx.active_book_exists(binding.book_id()).await? {
            return Err(BookApplicationError::NotFound.into());
        }
        let mut changed = true;
        if let Some(mut existing) = tx.find_binding(binding.book_id(), binding.tag_id()).await? {
            let patch = existing.rebind(&definition, binding.into_inner().value)?;
            if patch.is_empty() {
                changed = false;
            } else {
                tx.apply_binding_change(patch).await?;
            }
        } else {
            tx.create_binding(binding).await?;
        }
        tx.commit().await?;
        if changed {
            self.invalidation_sink
                .invalidate(LibraryInvalidation::BookTagBindingsChanged { book_id });
        }
        Ok(())
    }

    async fn unbind_book_tag(
        &self,
        book_id: String,
        tag_id: String,
    ) -> Result<(), LibraryApplicationError> {
        let book_id = BookId::parse(book_id)?;
        let tag_id = TagId::parse(tag_id)?;
        let mut repository = self.repository.clone();
        let mut tx = repository.begin_transaction().await?;
        let mut changed = false;
        if let Some(binding) = tx.find_binding(&book_id, &tag_id).await? {
            if binding.status() != BookTagStatus::Active {
                if !tx.active_book_exists(&book_id).await? {
                    return Err(BookApplicationError::NotFound.into());
                }
            } else {
                tx.delete_binding(binding).await?;
                changed = true;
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
        if changed {
            self.invalidation_sink
                .invalidate(LibraryInvalidation::BookTagBindingsChanged { book_id });
        }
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

    pub async fn project_tag_tree(&self) -> Result<Vec<TagTreeNodeOutput>, LibraryApplicationError> {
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

    pub async fn project_bookshelf_tag_index(
        &self,
    ) -> Result<Vec<BookTagIndexEntryDto>, LibraryApplicationError> {
        let mut db = self.db.clone();
        let tf = BookTagRecord::fields();
        let mut rows: Vec<(Uuid, Uuid, Option<String>)> =
            BookTagRecord::filter(tf.archived_at().is_none())
                .order_by(tf.book_id().asc())
                .order_by(tf.tag_id().asc())
                .select((tf.book_id(), tf.tag_id(), tf.value()))
                .exec(&mut db)
                .await
                .map_err(|e| TagApplicationError::Storage(e.into()))?;

        rows.sort_by_key(|a| (a.0, a.1));

        let mut entries: Vec<BookTagIndexEntryDto> = Vec::new();
        let mut current_book_id: Option<Uuid> = None;
        for (book_id, tag_id, value) in rows {
            let tag_output = BookTagOutput {
                tag_id: tag_id.to_string(),
                value,
            };
            if current_book_id == Some(book_id) {
                entries
                    .last_mut()
                    .expect("current_book_id implies non-empty entries")
                    .tags
                    .push(tag_output);
            } else {
                current_book_id = Some(book_id);
                entries.push(BookTagIndexEntryDto {
                    book_id: book_id.to_string(),
                    tags: vec![tag_output],
                });
            }
        }

        Ok(entries)
    }
}
