use std::collections::HashSet;

use toasty::{Db, Transaction};
use uuid::Uuid;

use crate::{
    application::library::ports::{GroupRepository, GroupRepositoryError, GroupTransaction},
    domain::library::{
        book::{
            entity::{Book, BookChange, BookMetadata, BookMetadataChange},
            value_objects::BookId,
        },
        group::{
            entity::{BookGroup, BookGroupChange, BookGroupFields},
            value_objects::{GroupId, GroupStatus},
        },
        tag::entity::{BookTag, BookTagChange},
    },
    infrastructure::{
        db::{
            models::{
                BookGroupRecord, BookRecord, book_group_to_record, record_to_book,
                record_to_book_group,
            },
            scalars::DbTimestamp,
            sqlite::sqlite_error,
        },
        repositories::book_repository::{
            apply_book_change_exec, apply_book_metadata_change_exec, apply_book_tag_change,
            delete_books_exec, find_metadata_by_book_ids_exec, group_status_exec,
            list_active_titles_in_group_exec, list_tag_bindings_exec,
        },
    },
};

#[derive(Clone)]
pub struct SqliteGroupRepository {
    db: Db,
}

impl SqliteGroupRepository {
    pub fn new(db: Db) -> Self {
        Self { db }
    }
}

impl GroupRepository for SqliteGroupRepository {
    type Tx<'a> = SqliteGroupTransaction<'a>;

    async fn begin_transaction(
        &mut self,
    ) -> Result<SqliteGroupTransaction<'_>, GroupRepositoryError> {
        let tx = self.db.transaction().await.map_err(map_group_db_error)?;
        Ok(SqliteGroupTransaction { tx })
    }
}

pub struct SqliteGroupTransaction<'a> {
    tx: Transaction<'a>,
}

impl GroupTransaction for SqliteGroupTransaction<'_> {
    async fn create_group(&mut self, group: BookGroup) -> Result<(), GroupRepositoryError> {
        let _ = book_group_to_record(group)
            .into_create()
            .exec(&mut self.tx)
            .await
            .map_err(map_group_parent_write_db_error)?;
        Ok(())
    }

    async fn find_group_by_id(&mut self, id: &GroupId) -> Result<BookGroup, GroupRepositoryError> {
        let record = BookGroupRecord::get_by_id(&mut self.tx, id.as_uuid())
            .await
            .map_err(map_group_db_error)?;
        record_to_book_group(record).map_err(GroupRepositoryError::Storage)
    }

    async fn find_groups_by_ids(
        &mut self,
        ids: &[GroupId],
    ) -> Result<Vec<BookGroup>, GroupRepositoryError> {
        let records = match ids {
            [] => Vec::new(),
            [id] => BookGroupRecord::filter(BookGroupRecord::fields().id().eq(id.as_uuid()))
                .exec(&mut self.tx)
                .await
                .map_err(map_group_db_error)?,
            ids => BookGroupRecord::filter(
                BookGroupRecord::fields()
                    .id()
                    .in_list(group_uuid_list(ids)),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
        };
        records
            .into_iter()
            .map(record_to_book_group)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GroupRepositoryError::Storage)
    }

    async fn group_status(
        &mut self,
        id: &GroupId,
    ) -> Result<Option<GroupStatus>, GroupRepositoryError> {
        group_status_exec(&mut self.tx, id)
            .await
            .map_err(map_group_db_error)
    }

    async fn list_active_groups(&mut self) -> Result<Vec<BookGroup>, GroupRepositoryError> {
        let gf = BookGroupRecord::fields();
        BookGroupRecord::filter(gf.archived_at().is_none())
            .order_by(gf.id().asc())
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?
            .into_iter()
            .map(record_to_book_group)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GroupRepositoryError::Storage)
    }

    async fn list_active_group_names_under(
        &mut self,
        parent_id: Option<&GroupId>,
    ) -> Result<HashSet<String>, GroupRepositoryError> {
        let gf = BookGroupRecord::fields();
        let filter = match parent_id {
            None => gf.archived_at().is_none().and(gf.parent_id().is_none()),
            Some(pid) => gf.archived_at().is_none().and(gf.parent_id().eq(pid.as_uuid())),
        };
        let rows = BookGroupRecord::filter(filter)
            .select(gf.name())
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?;
        Ok(rows.into_iter().collect())
    }

    async fn list_independent_archived_child_groups(
        &mut self,
        parent_ids: &[GroupId],
    ) -> Result<Vec<BookGroup>, GroupRepositoryError> {
        let gf = BookGroupRecord::fields();
        let records = match parent_ids {
            [] => Vec::new(),
            [id] => BookGroupRecord::filter(
                gf.parent_id()
                    .eq(id.as_uuid())
                    .and(gf.archived_at().is_some())
                    .and(gf.archived_root_group_id().is_none()),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
            ids => BookGroupRecord::filter(
                gf.parent_id()
                    .in_list(group_uuid_list(ids))
                    .and(gf.archived_at().is_some())
                    .and(gf.archived_root_group_id().is_none()),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
        };
        records
            .into_iter()
            .map(record_to_book_group)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GroupRepositoryError::Storage)
    }

    async fn list_groups_archived_under_roots(
        &mut self,
        root_ids: &[GroupId],
    ) -> Result<Vec<BookGroup>, GroupRepositoryError> {
        let gf = BookGroupRecord::fields();
        let records = match root_ids {
            [] => Vec::new(),
            [id] => BookGroupRecord::filter(gf.archived_root_group_id().eq(id.as_uuid()))
                .exec(&mut self.tx)
                .await
                .map_err(map_group_db_error)?,
            ids => BookGroupRecord::filter(
                gf.archived_root_group_id()
                    .in_list(group_uuid_list(ids)),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
        };
        records
            .into_iter()
            .map(record_to_book_group)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GroupRepositoryError::Storage)
    }

    async fn apply_group_change(
        &mut self,
        change: BookGroupChange<'_>,
    ) -> Result<(), GroupRepositoryError> {
        if change.is_empty() {
            return Ok(());
        }
        let entity = change.entity();
        let fields = change.fields();
        let mut update =
            BookGroupRecord::filter(BookGroupRecord::fields().id().eq(entity.id().as_uuid()))
                .update();
        if fields.contains(BookGroupFields::NAME) {
            update.set_name(entity.name().as_str().to_owned());
        }
        if fields.contains(BookGroupFields::PARENT_ID) {
            update.set_parent_id(entity.parent_id().map(GroupId::as_uuid));
        }
        if fields.contains(BookGroupFields::UPDATED_AT) {
            update.set_updated_at(DbTimestamp(entity.updated_at()));
        }
        if fields.contains(BookGroupFields::ARCHIVED_AT) {
            update.set_archived_at(entity.archived_at().map(DbTimestamp));
        }
        if fields.contains(BookGroupFields::ARCHIVED_ROOT_GROUP_ID) {
            update.set_archived_root_group_id(
                entity.archived_root_group_id().map(GroupId::as_uuid),
            );
        }
        update
            .exec(&mut self.tx)
            .await
            .map_err(map_group_parent_write_db_error)
    }

    async fn delete_groups(&mut self, groups: Vec<BookGroup>) -> Result<(), GroupRepositoryError> {
        for group in groups {
            BookGroupRecord::filter(BookGroupRecord::fields().id().eq(group.id().as_uuid()))
                .delete()
                .exec(&mut self.tx)
                .await
                .map_err(map_group_db_error)?;
        }
        Ok(())
    }

    async fn list_active_books_in_groups(
        &mut self,
        group_ids: &[GroupId],
    ) -> Result<Vec<Book>, GroupRepositoryError> {
        let bf = BookRecord::fields();
        let records = match group_ids {
            [] => Vec::new(),
            [id] => BookRecord::filter(
                bf.group_id()
                    .eq(id.as_uuid())
                    .and(bf.archived_at().is_none()),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
            ids => BookRecord::filter(
                bf.group_id()
                    .in_list(group_uuid_list(ids))
                    .and(bf.archived_at().is_none()),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
        };
        records
            .into_iter()
            .map(record_to_book)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GroupRepositoryError::Storage)
    }

    async fn list_independent_archived_books_in_groups(
        &mut self,
        group_ids: &[GroupId],
    ) -> Result<Vec<Book>, GroupRepositoryError> {
        let bf = BookRecord::fields();
        let records = match group_ids {
            [] => Vec::new(),
            [id] => BookRecord::filter(
                bf.group_id()
                    .eq(id.as_uuid())
                    .and(bf.archived_at().is_some())
                    .and(bf.archived_root_group_id().is_none()),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
            ids => BookRecord::filter(
                bf.group_id()
                    .in_list(group_uuid_list(ids))
                    .and(bf.archived_at().is_some())
                    .and(bf.archived_root_group_id().is_none()),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
        };
        records
            .into_iter()
            .map(record_to_book)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GroupRepositoryError::Storage)
    }

    async fn list_books_archived_under_roots(
        &mut self,
        root_ids: &[GroupId],
    ) -> Result<Vec<Book>, GroupRepositoryError> {
        let bf = BookRecord::fields();
        let records = match root_ids {
            [] => Vec::new(),
            [id] => BookRecord::filter(bf.archived_root_group_id().eq(id.as_uuid()))
                .exec(&mut self.tx)
                .await
                .map_err(map_group_db_error)?,
            ids => BookRecord::filter(
                bf.archived_root_group_id()
                    .in_list(group_uuid_list(ids)),
            )
            .exec(&mut self.tx)
            .await
            .map_err(map_group_db_error)?,
        };
        records
            .into_iter()
            .map(record_to_book)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GroupRepositoryError::Storage)
    }

    async fn list_active_titles_in_group(
        &mut self,
        group_id: Option<&GroupId>,
    ) -> Result<HashSet<String>, GroupRepositoryError> {
        list_active_titles_in_group_exec(&mut self.tx, group_id)
            .await
            .map_err(map_group_db_error)
    }

    async fn apply_book_change(
        &mut self,
        change: BookChange<'_>,
    ) -> Result<(), GroupRepositoryError> {
        apply_book_change_exec(
            &mut self.tx,
            change,
            map_group_db_error,
            GroupRepositoryError::Storage,
        )
        .await
    }

    async fn delete_books(&mut self, books: Vec<Book>) -> Result<(), GroupRepositoryError> {
        delete_books_exec(&mut self.tx, books)
            .await
            .map_err(map_group_db_error)
    }

    async fn find_metadata_by_book_ids(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookMetadata>, GroupRepositoryError> {
        find_metadata_by_book_ids_exec(
            &mut self.tx,
            book_ids,
            map_group_db_error,
            GroupRepositoryError::Storage,
        )
        .await
    }

    async fn apply_metadata_change(
        &mut self,
        change: BookMetadataChange<'_>,
    ) -> Result<(), GroupRepositoryError> {
        apply_book_metadata_change_exec(&mut self.tx, change)
            .await
            .map_err(map_group_db_error)
    }

    async fn list_tag_bindings(
        &mut self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookTag>, GroupRepositoryError> {
        list_tag_bindings_exec(&mut self.tx, book_ids)
            .await
            .map_err(map_group_db_error)
    }

    async fn apply_tag_binding_change(
        &mut self,
        change: BookTagChange<'_>,
    ) -> Result<(), GroupRepositoryError> {
        apply_book_tag_change(&mut self.tx, change)
            .await
            .map_err(map_group_db_error)
    }

    async fn commit(self) -> Result<(), GroupRepositoryError> {
        self.tx.commit().await.map_err(map_group_db_error)
    }
}

fn group_uuid_list(ids: &[GroupId]) -> Vec<Uuid> {
    ids.iter().map(GroupId::as_uuid).collect()
}

fn map_group_parent_write_db_error(error: toasty::Error) -> GroupRepositoryError {
    if let Some(rusqlite::Error::SqliteFailure(code, _)) = sqlite_error(&error)
        && code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
    {
        return GroupRepositoryError::ParentNotFound;
    }
    map_group_db_error(error)
}

fn map_group_db_error(error: toasty::Error) -> GroupRepositoryError {
    if error.is_record_not_found() {
        return GroupRepositoryError::NotFound;
    }
    if let Some(rusqlite::Error::SqliteFailure(code, message)) = sqlite_error(&error) {
        match (code.extended_code, message.as_deref()) {
            (rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE, Some(msg))
                if msg.contains("book_groups.name") =>
            {
                return GroupRepositoryError::SiblingNameConflict;
            }
            (rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE, Some(msg))
                if msg.contains("books.title") =>
            {
                return GroupRepositoryError::BookTitleConflict;
            }
            _ => {}
        }
    }
    GroupRepositoryError::Storage(error.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::library::group::value_objects::GroupName,
        infrastructure::db::pool::connect_library,
    };

    #[tokio::test]
    async fn foreign_key_mapping_distinguishes_parent_write_from_delete_restrict() {
        let dir = tempfile::tempdir().unwrap();
        let db = connect_library(&dir.path().join("library.db")).await.unwrap();
        let mut repo = SqliteGroupRepository::new(db);

        // create_group referencing a nonexistent parent_id -> ParentNotFound.
        let missing_parent = GroupId::from_uuid(Uuid::now_v7());
        let orphan = BookGroup::new(
            GroupId::from_uuid(Uuid::now_v7()),
            GroupName::parse("Orphan").unwrap(),
            Some(missing_parent),
        )
        .unwrap();
        {
            let mut tx = repo.begin_transaction().await.unwrap();
            let err = tx.create_group(orphan).await.unwrap_err();
            assert!(matches!(err, GroupRepositoryError::ParentNotFound));
        }

        // delete_groups on a parent with an active child (ON DELETE RESTRICT) -> Storage, not ParentNotFound.
        let parent = BookGroup::new(
            GroupId::from_uuid(Uuid::now_v7()),
            GroupName::parse("Parent").unwrap(),
            None,
        )
        .unwrap();
        let child = BookGroup::new(
            GroupId::from_uuid(Uuid::now_v7()),
            GroupName::parse("Child").unwrap(),
            Some(parent.id().clone()),
        )
        .unwrap();
        {
            let mut tx = repo.begin_transaction().await.unwrap();
            tx.create_group(parent.clone()).await.unwrap();
            tx.create_group(child).await.unwrap();
            tx.commit().await.unwrap();
        }
        {
            let mut tx = repo.begin_transaction().await.unwrap();
            let err = tx.delete_groups(vec![parent]).await.unwrap_err();
            assert!(matches!(err, GroupRepositoryError::Storage(_)));
        }
    }
}
