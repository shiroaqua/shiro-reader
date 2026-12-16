//! Privately encapsulated single-writer and read-pool handles for server `identity.db`.

use std::{path::{Path, PathBuf}, sync::Arc};

use shiro_crypto::PasswordHash;
use shiro_domain::{ContentHash, DeviceId, ServerId, SessionId, Timestamp, UserId, UserName};
use shiro_sqlite_models::{
    ConnectionDrainBarrier, DbError, PersistedScalarError, SchemaKind, ShiroSqliteDriver,
    SqliteDriverConfig, apply_tier2_migrations,
    scalars::{DbContentHash, DbDeviceId, DbServerId, DbSessionId, DbTimestamp, DbUserId},
    server_identity_models::{AuthSessionRecord, SystemIdentityRecord, UserRecord},
};
use toasty_core::driver::operation::TransactionMode;

const SYSTEM_IDENTITY_SINGLETON_ID: u32 = 1;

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

async fn build_identity_db(driver: ShiroSqliteDriver, max_pool_size: usize) -> Result<toasty::Db, DbError> {
    toasty::Db::builder()
        .models(toasty::models!(SystemIdentityRecord, UserRecord, AuthSessionRecord))
        .max_pool_size(max_pool_size)
        .pool_pre_ping(true)
        .build(driver)
        .await
        .map_err(DbError::from)
}

fn map_system_identity(record: SystemIdentityRecord) -> SystemIdentityView {
    SystemIdentityView { server_id: record.server_id.into(), created_at: record.created_at.into() }
}

fn map_auth_session(record: AuthSessionRecord) -> Result<AuthSessionView, DbError> {
    Ok(AuthSessionView {
        session_id: record.id.into(),
        user_id: record.user_id.into(),
        device_id: record.device_id.into(),
        refresh_token_hash: ContentHash::try_from(record.refresh_token_hash)?,
        expires_at: record.expires_at.into(),
        revoked_at: record.revoked_at.map(Into::into),
    })
}

fn map_user_auth(record: UserRecord) -> Result<UserAuthView, DbError> {
    let username = UserName::parse(record.username).map_err(|err| {
        PersistedScalarError::InvalidDomainValue { column: "users.username", reason: err.to_string() }
    })?;
    let password_hash = PasswordHash::parse(record.password_hash).map_err(|err| {
        PersistedScalarError::InvalidDomainValue { column: "users.password_hash", reason: err.to_string() }
    })?;
    Ok(UserAuthView { user_id: record.id.into(), username, password_hash })
}

async fn tx_has_any_user(tx: &mut toasty::Transaction<'_>) -> Result<bool, DbError> {
    Ok(UserRecord::all()
        .select(UserRecord::fields().id())
        .first()
        .exec(tx)
        .await?
        .is_some())
}

impl IdentityWriteDb {
    pub(crate) async fn open(db_path: &Path, cfg: &SqliteDriverConfig) -> Result<Self, DbError> {
        apply_tier2_migrations(db_path, SchemaKind::ServerIdentity, *cfg).await?;
        let drain = ConnectionDrainBarrier::new();
        let driver = ShiroSqliteDriver::open_read_write(db_path, *cfg, Arc::clone(&drain))?;
        let db = build_identity_db(driver, 1).await?;
        Ok(Self { db, drain, db_path: db_path.to_path_buf() })
    }

    pub(crate) async fn begin_identity_tx(&mut self) -> Result<IdentityWriteTx<'_>, DbError> {
        let tx = self.db.transaction_builder().mode(TransactionMode::Immediate).begin().await?;
        Ok(IdentityWriteTx { tx })
    }

    pub(crate) fn drain_barrier(&self) -> Arc<ConnectionDrainBarrier> { Arc::clone(&self.drain) }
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
        if let Some(existing) = SystemIdentityRecord::filter_by_singleton_id(SYSTEM_IDENTITY_SINGLETON_ID)
            .first()
            .exec(&mut self.tx)
            .await?
        {
            return Ok(map_system_identity(existing));
        }
        let created = toasty::create!(SystemIdentityRecord {
            singleton_id: SYSTEM_IDENTITY_SINGLETON_ID,
            server_id: DbServerId::from(candidate),
            created_at: DbTimestamp::from(now),
        })
        .exec(&mut self.tx)
        .await?;
        Ok(map_system_identity(created))
    }

    pub(crate) async fn has_any_user(&mut self) -> Result<bool, DbError> {
        tx_has_any_user(&mut self.tx).await
    }

    pub(crate) async fn insert_user(
        &mut self, user_id: UserId, username: &UserName, password_hash: &PasswordHash, now: Timestamp,
    ) -> Result<(), DbError> {
        let now_db = DbTimestamp::from(now);
        toasty::create!(UserRecord {
            id: DbUserId::from(user_id),
            username: username.as_str().to_owned(),
            password_hash: password_hash.as_str().to_owned(),
            created_at: now_db,
            updated_at: now_db,
        })
        .exec(&mut self.tx)
        .await?;
        Ok(())
    }

    pub(crate) async fn create_session(
        &mut self, session: &AuthSessionView, now: Timestamp,
    ) -> Result<(), DbError> {
        toasty::create!(AuthSessionRecord {
            id: DbSessionId::from(session.session_id),
            user_id: DbUserId::from(session.user_id),
            device_id: DbDeviceId::from(session.device_id),
            refresh_token_hash: DbContentHash::from(session.refresh_token_hash),
            expires_at: DbTimestamp::from(session.expires_at),
            revoked_at: session.revoked_at.map(DbTimestamp::from),
            created_at: DbTimestamp::from(now),
        })
        .exec(&mut self.tx)
        .await?;
        Ok(())
    }

    pub(crate) async fn rotate_session_refresh(
        &mut self, session_id: SessionId, new_hash: ContentHash, new_expires_at: Timestamp,
    ) -> Result<(), DbError> {
        let mut record = AuthSessionRecord::get_by_id(&mut self.tx, &DbSessionId::from(session_id)).await?;
        record
            .update()
            .refresh_token_hash(DbContentHash::from(new_hash))
            .expires_at(DbTimestamp::from(new_expires_at))
            .exec(&mut self.tx)
            .await?;
        Ok(())
    }

    pub(crate) async fn session_owner(&mut self, session_id: SessionId) -> Result<Option<UserId>, DbError> {
        Ok(AuthSessionRecord::filter_by_id(DbSessionId::from(session_id)).first().exec(&mut self.tx).await?.map(|r| r.user_id.into()))
    }
    pub(crate) async fn revoke_session(
        &mut self, session_id: SessionId, revoked_at: Timestamp,
    ) -> Result<bool, DbError> {
        let Some(mut record) = AuthSessionRecord::filter_by_id(DbSessionId::from(session_id))
            .first()
            .exec(&mut self.tx)
            .await?
        else {
            return Ok(false);
        };
        if record.revoked_at.is_some() {
            return Ok(false);
        }
        record.update().revoked_at(DbTimestamp::from(revoked_at)).exec(&mut self.tx).await?;
        Ok(true)
    }

    pub(crate) async fn commit(self) -> Result<(), DbError> { self.tx.commit().await.map_err(DbError::from) }
    pub(crate) async fn rollback(self) -> Result<(), DbError> { self.tx.rollback().await.map_err(DbError::from) }
}

impl IdentityReadPool {
    pub(crate) async fn open(
        db_path: &Path, cfg: &SqliteDriverConfig, drain: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        let driver = ShiroSqliteDriver::open_read_only(db_path, *cfg, Arc::clone(&drain))?;
        let db = build_identity_db(driver, cfg.read_pool_max_connections.get()).await?;
        Ok(Self { db, drain })
    }

    pub(crate) fn checkout(&self) -> IdentityReadHandle {
        let _ = &self.drain;
        IdentityReadHandle { db: self.db.clone() }
    }
}

impl IdentityReadHandle {
    pub(crate) async fn begin_read_tx(&mut self) -> Result<IdentityReadTx<'_>, DbError> {
        let tx = self.db.transaction_builder().read_only(true).begin().await?;
        Ok(IdentityReadTx { tx })
    }
}

impl<'db> IdentityReadTx<'db> {
    pub(crate) async fn find_system_identity(&mut self) -> Result<Option<SystemIdentityView>, DbError> {
        let record = SystemIdentityRecord::filter_by_singleton_id(SYSTEM_IDENTITY_SINGLETON_ID)
            .first()
            .exec(&mut self.tx)
            .await?;
        Ok(record.map(map_system_identity))
    }

    pub(crate) async fn has_any_user(&mut self) -> Result<bool, DbError> {
        tx_has_any_user(&mut self.tx).await
    }

    pub(crate) async fn find_user_by_username(
        &mut self, username: &UserName,
    ) -> Result<Option<UserAuthView>, DbError> {
        let record = UserRecord::filter_by_username(username.as_str()).first().exec(&mut self.tx).await?;
        record.map(map_user_auth).transpose()
    }

    pub(crate) async fn find_session_by_refresh_hash(
        &mut self, hash: ContentHash,
    ) -> Result<Option<AuthSessionView>, DbError> {
        let record = AuthSessionRecord::filter_by_refresh_token_hash(DbContentHash::from(hash))
            .first()
            .exec(&mut self.tx)
            .await?;
        record.map(map_auth_session).transpose()
    }

    pub(crate) async fn finish(self) -> Result<(), DbError> { self.tx.commit().await.map_err(DbError::from) }
}
