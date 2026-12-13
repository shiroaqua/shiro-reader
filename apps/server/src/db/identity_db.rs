//! Privately encapsulated single-writer and read-pool handles for server `identity.db`.

use std::{path::{Path, PathBuf}, sync::Arc};

use shiro_crypto::PasswordHash;
use shiro_domain::{ContentHash, DeviceId, ServerId, SessionId, Timestamp, UserId, UserName};
use shiro_sqlite_models::{ConnectionDrainBarrier, DbError, SqliteDriverConfig};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SystemIdentityView {
    pub server_id: ServerId,
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserAuthView {
    pub user_id: UserId,
    pub username: UserName,
    pub password_hash: PasswordHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuthSessionView {
    pub session_id: SessionId,
    pub user_id: UserId,
    pub device_id: DeviceId,
    pub refresh_token_hash: ContentHash,
    pub expires_at: Timestamp,
    pub revoked_at: Option<Timestamp>,
}

/// Single-connection exclusive write handle for `identity.db` (`max_pool_size = 1`).
pub(crate) struct IdentityWriteDb {
    db: toasty::Db,
    drain: Arc<ConnectionDrainBarrier>,
    db_path: PathBuf,
}

pub(crate) struct IdentityWriteTx<'db> { tx: toasty::Transaction<'db> }

/// Privately encapsulated read-only connection pool for `identity.db`.
#[derive(Clone)]
pub(crate) struct IdentityReadPool {
    db: toasty::Db,
    drain: Arc<ConnectionDrainBarrier>,
}

pub(crate) struct IdentityReadHandle { db: toasty::Db }
pub(crate) struct IdentityReadTx<'db> { tx: toasty::Transaction<'db> }

impl IdentityWriteDb {
    pub(crate) async fn open(db_path: &Path, cfg: &SqliteDriverConfig) -> Result<Self, DbError> {
        let _ = (db_path, cfg, toasty_core::driver::operation::TransactionMode::Immediate);
        todo!()
    }

    pub(crate) async fn begin_identity_tx(&mut self) -> Result<IdentityWriteTx<'_>, DbError> {
        let _ = &mut self.db; todo!()
    }

    pub(crate) fn into_drain_barrier(self) -> (PathBuf, Arc<ConnectionDrainBarrier>) {
        let Self { db, drain, db_path } = self;
        drop(db);
        (db_path, drain)
    }
}

impl<'db> IdentityWriteTx<'db> {
    pub(crate) async fn ensure_server_id(
        &mut self, candidate: ServerId, now: Timestamp,
    ) -> Result<SystemIdentityView, DbError> {
        let _ = (&mut self.tx, candidate, now); todo!()
    }

    pub(crate) async fn insert_user(
        &mut self, user_id: UserId, username: &UserName, password_hash: &PasswordHash, now: Timestamp,
    ) -> Result<(), DbError> {
        let _ = (&mut self.tx, user_id, username, password_hash, now); todo!()
    }

    pub(crate) async fn create_session(
        &mut self, session: &AuthSessionView, now: Timestamp,
    ) -> Result<(), DbError> {
        let _ = (&mut self.tx, session, now); todo!()
    }

    pub(crate) async fn rotate_session_refresh(
        &mut self, session_id: SessionId, new_hash: ContentHash, new_expires_at: Timestamp,
    ) -> Result<(), DbError> {
        let _ = (&mut self.tx, session_id, new_hash, new_expires_at); todo!()
    }

    pub(crate) async fn revoke_session(
        &mut self, session_id: SessionId, revoked_at: Timestamp,
    ) -> Result<bool, DbError> {
        let _ = (&mut self.tx, session_id, revoked_at); todo!()
    }

    pub(crate) async fn commit(self) -> Result<(), DbError> { let _ = self.tx; todo!() }
    pub(crate) async fn rollback(self) -> Result<(), DbError> { let _ = self.tx; todo!() }
}

impl IdentityReadPool {
    pub(crate) async fn open(
        db_path: &Path, cfg: &SqliteDriverConfig, drain: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        let _ = (db_path, cfg, drain); todo!()
    }

    pub(crate) fn checkout(&self) -> IdentityReadHandle {
        let _ = &self.drain;
        IdentityReadHandle { db: self.db.clone() }
    }
}

impl IdentityReadHandle {
    pub(crate) async fn begin_read_tx(&mut self) -> Result<IdentityReadTx<'_>, DbError> {
        let _ = &mut self.db; todo!()
    }
}

impl<'db> IdentityReadTx<'db> {
    pub(crate) async fn find_system_identity(&mut self) -> Result<Option<SystemIdentityView>, DbError> {
        let _ = &mut self.tx; todo!()
    }

    pub(crate) async fn find_user_by_username(
        &mut self, username: &UserName,
    ) -> Result<Option<UserAuthView>, DbError> {
        let _ = (&mut self.tx, username); todo!()
    }

    pub(crate) async fn find_session_by_refresh_hash(
        &mut self, hash: ContentHash,
    ) -> Result<Option<AuthSessionView>, DbError> {
        let _ = (&mut self.tx, hash); todo!()
    }

    pub(crate) async fn finish(self) -> Result<(), DbError> { let _ = self.tx; todo!() }
}
