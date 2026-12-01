use toasty::Db;

use crate::{
    application::identity::ports::{SessionRepository, SessionRepositoryError},
    domain::identity::{
        session::{AuthAccessToken, AuthSession, TokenHash},
        user::value_objects::UserId,
    },
    infrastructure::db::models::{AuthSessionRecord, access_token_to_record, session_to_record},
};

#[derive(Clone)]
pub struct SqliteSessionRepository {
    db: Db,
}

impl SqliteSessionRepository {
    pub fn new(db: Db) -> Self {
        Self { db }
    }
}

impl SessionRepository for SqliteSessionRepository {
    async fn create_session(
        &self,
        session: AuthSession,
        access_token: AuthAccessToken,
    ) -> Result<(), SessionRepositoryError> {
        let mut db = self.db.clone();
        let mut tx = db.transaction().await.map_err(map_session_db_error)?;
        session_to_record(session)
            .into_create()
            .exec(&mut tx)
            .await
            .map_err(map_session_db_error)?;
        access_token_to_record(access_token)
            .into_create()
            .exec(&mut tx)
            .await
            .map_err(map_session_db_error)?;
        tx.commit().await.map_err(map_session_db_error)
    }

    async fn add_access_token(
        &self,
        user_id: &UserId,
        access_token: AuthAccessToken,
    ) -> Result<bool, SessionRepositoryError> {
        let mut db = self.db.clone();
        let mut tx = db.transaction().await.map_err(map_session_db_error)?;
        let session = AuthSessionRecord::filter(
            AuthSessionRecord::fields()
                .refresh_hash()
                .eq(access_token.refresh_hash().as_str().to_owned())
                .and(AuthSessionRecord::fields().user_id().eq(user_id.as_uuid())),
        )
        .select(AuthSessionRecord::fields().refresh_hash())
        .first()
        .exec(&mut tx)
        .await
        .map_err(map_session_db_error)?;
        if session.is_none() {
            return Ok(false);
        }
        access_token_to_record(access_token)
            .into_create()
            .exec(&mut tx)
            .await
            .map_err(map_session_db_error)?;
        tx.commit().await.map_err(map_session_db_error)?;
        Ok(true)
    }

    async fn revoke(
        &self,
        user_id: &UserId,
        refresh_hash: TokenHash,
    ) -> Result<(), SessionRepositoryError> {
        AuthSessionRecord::filter(
            AuthSessionRecord::fields()
                .refresh_hash()
                .eq(refresh_hash.into_inner())
                .and(AuthSessionRecord::fields().user_id().eq(user_id.as_uuid())),
        )
        .delete()
        .exec(&mut self.db.clone())
        .await
        .map_err(map_session_db_error)
    }
}

fn map_session_db_error(error: toasty::Error) -> SessionRepositoryError {
    SessionRepositoryError::Storage(error.into())
}
