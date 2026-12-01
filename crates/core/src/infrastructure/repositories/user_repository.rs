use toasty::{Db, Transaction};

use crate::{
    application::identity::ports::{
        UserRepository, UserRepositoryError, UserSession, UserTransaction,
    },
    domain::identity::user::{
        entity::{User, UserChange, UserFields},
        value_objects::{UserId, UserName},
    },
    infrastructure::db::{
        models::{UserRecord, record_to_user, user_to_record},
        scalars::DbTimestamp,
        sqlite::sqlite_error,
    },
};

#[derive(Clone)]
pub struct SqliteUserRepository {
    db: Db,
}

impl SqliteUserRepository {
    pub fn new(db: Db) -> Self {
        Self { db }
    }
}

impl UserRepository for SqliteUserRepository {
    type Session = SqliteUserSession;

    fn session(&self) -> Self::Session {
        SqliteUserSession {
            db: self.db.clone(),
        }
    }

    async fn create(&self, user: User) -> Result<User, UserRepositoryError> {
        let record = user_to_record(user)
            .into_create()
            .exec(&mut self.db.clone())
            .await
            .map_err(map_user_db_error)?;
        record_to_user(record).map_err(UserRepositoryError::Storage)
    }

    async fn delete_by_id(&self, id: &UserId) -> Result<(), UserRepositoryError> {
        let mut db = self.db.clone();
        let mut tx = db.transaction().await.map_err(map_user_db_error)?;
        let exists = UserRecord::filter(UserRecord::fields().id().eq(id.as_uuid()))
            .select(UserRecord::fields().id())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_user_db_error)?;
        if exists.is_none() {
            return Err(UserRepositoryError::NotFound);
        }
        UserRecord::filter(UserRecord::fields().id().eq(id.as_uuid()))
            .delete()
            .exec(&mut tx)
            .await
            .map_err(map_user_db_error)?;
        tx.commit().await.map_err(map_user_db_error)
    }

    async fn find_by_name(&self, name: UserName) -> Result<Option<User>, UserRepositoryError> {
        let record = UserRecord::filter(UserRecord::fields().name().eq(name.into_inner()))
            .first()
            .exec(&mut self.db.clone())
            .await
            .map_err(map_user_db_error)?;
        record
            .map(record_to_user)
            .transpose()
            .map_err(UserRepositoryError::Storage)
    }
}

pub struct SqliteUserSession {
    db: Db,
}

impl UserSession for SqliteUserSession {
    type Tx<'a> = SqliteUserTransaction<'a>;

    async fn begin_transaction(
        &mut self,
    ) -> Result<SqliteUserTransaction<'_>, UserRepositoryError> {
        let tx = self.db.transaction().await.map_err(map_user_db_error)?;
        Ok(SqliteUserTransaction { tx })
    }
}

pub struct SqliteUserTransaction<'a> {
    tx: Transaction<'a>,
}

impl UserTransaction for SqliteUserTransaction<'_> {
    async fn find_by_id(&mut self, id: &UserId) -> Result<User, UserRepositoryError> {
        let record = UserRecord::get_by_id(&mut self.tx, id.as_uuid())
            .await
            .map_err(map_user_db_error)?;
        record_to_user(record).map_err(UserRepositoryError::Storage)
    }

    async fn apply_user_change(
        &mut self,
        change: UserChange<'_>,
    ) -> Result<(), UserRepositoryError> {
        if change.is_empty() {
            return Ok(());
        }
        let entity = change.entity();
        let fields = change.fields();
        let mut update =
            UserRecord::filter(UserRecord::fields().id().eq(entity.id().as_uuid())).update();
        if fields.contains(UserFields::NAME) {
            update.set_name(entity.name().as_str().to_owned());
        }
        if fields.contains(UserFields::PASSWORD_HASH) {
            update.set_password_hash(entity.password_hash().as_str().to_owned());
        }
        if fields.contains(UserFields::UPDATED_AT) {
            update.set_updated_at(DbTimestamp(entity.updated_at()));
        }
        update.exec(&mut self.tx).await.map_err(map_user_db_error)
    }

    async fn commit(self) -> Result<(), UserRepositoryError> {
        self.tx.commit().await.map_err(map_user_db_error)
    }
}

fn map_user_db_error(error: toasty::Error) -> UserRepositoryError {
    if error.is_record_not_found() {
        return UserRepositoryError::NotFound;
    }
    if let Some(rusqlite::Error::SqliteFailure(code, message)) = sqlite_error(&error)
        && code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
        && message
            .as_deref()
            .is_some_and(|msg| msg.contains("users.name"))
    {
        return UserRepositoryError::NameConflict;
    }
    UserRepositoryError::Storage(error.into())
}
