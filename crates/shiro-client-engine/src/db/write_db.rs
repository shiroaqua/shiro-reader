use std::{path::{Path, PathBuf}, sync::Arc};

use shiro_sqlite_models::{ConnectionDrainBarrier, DbError, SqliteDriverConfig};

use crate::db::views::{BaseReadView, BaseWriteView, WorkWriteView};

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
            db_path,
            cfg,
            toasty_core::driver::operation::TransactionMode::Immediate,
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
        todo!()
    }

    pub async fn begin_local_write_tx(&mut self) -> Result<LocalWriteTx<'_>, DbError> {
        let _ = &mut self.db;
        todo!()
    }

    pub(crate) async fn begin_sync_write_tx(&mut self) -> Result<SyncWriteTx<'_>, DbError> {
        let _ = &mut self.db;
        todo!()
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
        let _ = self.tx;
        todo!()
    }
    pub async fn rollback(self) -> Result<(), DbError> {
        let _ = self.tx;
        todo!()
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
        let _ = self.tx;
        todo!()
    }
    pub(crate) async fn rollback(self) -> Result<(), DbError> {
        let _ = self.tx;
        todo!()
    }
}
