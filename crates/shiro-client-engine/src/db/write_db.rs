use std::{path::{Path, PathBuf}, sync::Arc};

use shiro_sqlite_models::{
    ConnectionDrainBarrier, DbError, ShiroSqliteDriver, SqliteDriverConfig,
    base_models, client_meta_models as meta, migrations::{SchemaKind, apply_tier2_migrations}, work_models,
};
use toasty_core::driver::operation::TransactionMode;

use crate::db::views::{BaseReadView, BaseWriteView, WorkWriteView};

fn client_write_models() -> toasty::schema::ModelSet {
    toasty::models!(
        base_models::BookRecord, base_models::BookMetadataRecord,
        base_models::BookGroupRecord, base_models::TagDefinitionRecord,
        base_models::BookTagRecord, base_models::BookBookmarkRecord,
        base_models::BookSpanRecord, base_models::BookSpanSectionRecord,
        base_models::AttrHlcRecord, base_models::TombstoneRecord,
        work_models::BookRecord, work_models::BookMetadataRecord,
        work_models::BookGroupRecord, work_models::TagDefinitionRecord,
        work_models::BookTagRecord, work_models::BookBookmarkRecord,
        work_models::BookSpanRecord, work_models::BookSpanSectionRecord,
        work_models::AttrHlcRecord, work_models::TombstoneRecord,
        meta::BaseSyncMetaRecord, meta::PendingOutboxRecord, meta::OutboxDepRecord,
        meta::ConflictInboxRecord, meta::SyncStateRecord, meta::PendingHistoricalCasRecord,
    )
}

/// Rule G-10(2) + VETO-2.2: Single-connection exclusive client write handle (STRICTLY non-Clone).
pub struct ClientWriteDb {
    db: toasty::Db,
    drain: Arc<ConnectionDrainBarrier>,
    db_path: PathBuf,
}

/// Write Path A guard: sequential reborrow ONLY to read-only `BaseReadView` and `WorkWriteView`.
/// Deliberately omits `base_write()` at compile time (VETO-2.3).
pub struct LocalWriteTx<'db> {
    tx: toasty::Transaction<'db>,
}

/// Write Path B guard: strictly `pub(crate)` so external `L6: src-tauri` cannot mutate `base_*`.
pub(crate) struct SyncWriteTx<'db> {
    tx: toasty::Transaction<'db>,
}

impl ClientWriteDb {
    pub async fn open(db_path: &Path, cfg: &SqliteDriverConfig) -> Result<Self, DbError> {
        let _ = (
            Self::begin_sync_write_tx,
            SyncWriteTx::<'static>::base_read,
            SyncWriteTx::<'static>::base_write,
            SyncWriteTx::<'static>::work_write,
            SyncWriteTx::<'static>::commit,
            SyncWriteTx::<'static>::rollback,
            BaseWriteView::<'static, 'static>::update_sync_meta,
            BaseWriteView::<'static, 'static>::apply_base_slice_mutation_four_phase,
            BaseWriteView::<'static, 'static>::replace_base_from_checkpoint_chunked,
        );
        apply_tier2_migrations(db_path, SchemaKind::Client, *cfg).await?;
        let drain = ConnectionDrainBarrier::new();
        let driver = ShiroSqliteDriver::open_read_write(db_path, *cfg, Arc::clone(&drain))?;
        let db = toasty::Db::builder()
            .models(client_write_models()).max_pool_size(1).build(driver).await.map_err(DbError::from)?;
        Ok(Self { db, drain, db_path: db_path.to_path_buf() })
    }

    async fn begin_immediate_tx(&mut self) -> Result<toasty::Transaction<'_>, DbError> {
        self.db.transaction_builder().mode(TransactionMode::Immediate).begin().await.map_err(DbError::from)
    }

    pub async fn begin_local_write_tx(&mut self) -> Result<LocalWriteTx<'_>, DbError> {
        Ok(LocalWriteTx { tx: self.begin_immediate_tx().await? })
    }

    pub(crate) async fn begin_sync_write_tx(&mut self) -> Result<SyncWriteTx<'_>, DbError> {
        Ok(SyncWriteTx { tx: self.begin_immediate_tx().await? })
    }

    pub(crate) fn drain_barrier(&self) -> Arc<ConnectionDrainBarrier> {
        Arc::clone(&self.drain)
    }

    pub fn into_drain_barrier(self) -> (PathBuf, Arc<ConnectionDrainBarrier>) {
        let Self { db, drain, db_path } = self;
        drop(db);
        (db_path, drain)
    }
}

impl<'db> LocalWriteTx<'db> {
    pub fn base_read(&mut self) -> BaseReadView<'_, 'db> {
        BaseReadView::new(&mut self.tx)
    }
    pub fn work_write(&mut self) -> WorkWriteView<'_, 'db> {
        WorkWriteView::new(&mut self.tx)
    }
    pub async fn commit(self) -> Result<(), DbError> {
        self.tx.commit().await.map_err(DbError::from)
    }
    pub async fn rollback(self) -> Result<(), DbError> {
        self.tx.rollback().await.map_err(DbError::from)
    }
}

impl<'db> SyncWriteTx<'db> {
    pub(crate) fn base_read(&mut self) -> BaseReadView<'_, 'db> {
        BaseReadView::new(&mut self.tx)
    }
    pub(crate) fn base_write(&mut self) -> BaseWriteView<'_, 'db> {
        BaseWriteView::new(&mut self.tx)
    }
    pub(crate) fn work_write(&mut self) -> WorkWriteView<'_, 'db> {
        WorkWriteView::new(&mut self.tx)
    }
    pub(crate) async fn commit(self) -> Result<(), DbError> {
        self.tx.commit().await.map_err(DbError::from)
    }
    pub(crate) async fn rollback(self) -> Result<(), DbError> {
        self.tx.rollback().await.map_err(DbError::from)
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroUsize, time::Duration};
    use shiro_domain::{BookId, BookType, ContentHash, FileSize};
    use shiro_protocol::NonZeroDuration;
    use shiro_sqlite_models::scalars::{DbBookId, DbBookType, DbContentHash, DbFileSize};
    use crate::db::{projections::query_pending_historical_cas, read_pool::ClientReadPool};
    use super::*;

    #[tokio::test]
    async fn write_db_open_tx_lifecycle_and_snapshot_isolation() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("client.db");
        let cfg = SqliteDriverConfig { busy_timeout: NonZeroDuration::try_new(Duration::from_secs(2))?, read_pool_max_connections: NonZeroUsize::new(2).ok_or("pool")? };
        let mut wdb = ClientWriteDb::open(&db_path, &cfg).await?;
        let pool = ClientReadPool::open(&db_path, &cfg, ConnectionDrainBarrier::new()).await?;
        let lim = NonZeroUsize::new(8).ok_or("limit")?;
        let (bid, hash) = (DbBookId::from(BookId::from_uuid(uuid::Uuid::from_u128(1))), DbContentHash::from(ContentHash::from_bytes([7_u8; 32])));
        let (fsize, btype) = (DbFileSize::from(FileSize::try_new(1024)?), DbBookType::from(BookType::Epub));
        let mut rh = pool.checkout();
        let mut rtx = rh.begin_read_tx().await?;
        assert!(rtx.select_pending_historical_cas(lim).await?.is_empty());
        let mut tx = wdb.begin_local_write_tx().await?;
        let _ = tx.base_read();
        let _ = tx.work_write();
        meta::PendingHistoricalCasRecord::create().book_id(bid).file_hash(hash.clone()).book_type(btype.clone()).file_size(fsize).exec(&mut tx.tx).await?;
        tx.rollback().await?;
        assert!(query_pending_historical_cas(&pool, lim).await?.is_empty());
        let mut tx2 = wdb.begin_local_write_tx().await?;
        meta::PendingHistoricalCasRecord::create().book_id(bid).file_hash(hash).book_type(btype).file_size(fsize).exec(&mut tx2.tx).await?;
        tx2.commit().await?;
        assert!(rtx.select_pending_historical_cas(lim).await?.is_empty());
        rtx.finish().await?;
        assert_eq!(query_pending_historical_cas(&pool, lim).await?.len(), 1);
        drop((rh, pool));
        let mut stx = wdb.begin_sync_write_tx().await?;
        let _ = stx.base_read();
        let _ = stx.base_write();
        let _ = stx.work_write();
        assert!(base_models::BookGroupRecord::all().exec(&mut stx.tx).await?.is_empty());
        stx.commit().await?;
        wdb.begin_sync_write_tx().await?.rollback().await?;
        let (path, drain) = wdb.into_drain_barrier();
        assert_eq!(path, db_path);
        drain.wait_zero().await;
        assert_eq!(drain.active_count(), 0);
        Ok(())
    }
}
