use std::{num::NonZeroUsize, path::Path, sync::Arc};

use shiro_domain::BookId;
use shiro_sqlite_models::{
    ConnectionDrainBarrier, DbError, ShiroSqliteDriver, SqliteDriverConfig,
    client_meta_models::{ConflictInboxRecord, PendingHistoricalCasRecord, SyncStateRecord},
    work_models,
};

use crate::db::{
    projections::{
        BookDetailView, BookSpanItemView, BookTagBindingView, BookmarkItemView, BookshelfCardView,
        ConflictInboxItemView, GroupTreeNodeView, PendingHistoricalCasView, TagTreeNodeView,
    },
    read_pool_queries,
};

/// Rule G-10(2) + VETO-2.4: Privately encapsulated read-only pool
/// (`ModelSet` registers only working/metadata tables, never base snapshot tables).
#[derive(Clone)]
pub struct ClientReadPool {
    db: toasty::Db,
    drain: Arc<ConnectionDrainBarrier>,
}

/// Short-lived owned read handle checked out from [`ClientReadPool`].
pub struct ClientReadHandle {
    db: toasty::Db,
}

/// Single `read_only(true)` transaction guard pinning one SQLite WAL read-mark.
pub struct ClientReadTx<'db> {
    tx: toasty::Transaction<'db>,
}

impl ClientReadPool {
    pub async fn open(
        db_path: &Path,
        cfg: &SqliteDriverConfig,
        drain: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        let driver = ShiroSqliteDriver::open_read_only(db_path, *cfg, Arc::clone(&drain))?;
        let models = toasty::models!(
            work_models::BookRecord,
            work_models::BookMetadataRecord,
            work_models::BookGroupRecord,
            work_models::TagDefinitionRecord,
            work_models::BookTagRecord,
            work_models::BookBookmarkRecord,
            work_models::BookSpanRecord,
            work_models::BookSpanSectionRecord,
            work_models::AttrHlcRecord,
            work_models::TombstoneRecord,
            ConflictInboxRecord,
            SyncStateRecord,
            PendingHistoricalCasRecord,
        );
        let db = toasty::Db::builder()
            .models(models)
            .max_pool_size(cfg.read_pool_max_connections.get())
            .build(driver)
            .await
            .map_err(DbError::from)?;
        Ok(Self { db, drain })
    }

    pub fn checkout(&self) -> ClientReadHandle {
        let _ = &self.drain;
        ClientReadHandle {
            db: self.db.clone(),
        }
    }
}

impl ClientReadHandle {
    pub async fn begin_read_tx(&mut self) -> Result<ClientReadTx<'_>, DbError> {
        let tx = self
            .db
            .transaction_builder()
            .read_only(true)
            .begin()
            .await
            .map_err(DbError::from)?;
        Ok(ClientReadTx { tx })
    }
}

impl<'db> ClientReadTx<'db> {
    pub async fn select_bookshelf_cards(&mut self, archived_only: bool) -> Result<Vec<BookshelfCardView>, DbError> {
        read_pool_queries::select_bookshelf_cards_impl(&mut self.tx, archived_only).await
    }

    pub async fn select_group_tree(&mut self) -> Result<Vec<GroupTreeNodeView>, DbError> {
        read_pool_queries::select_group_tree_impl(&mut self.tx).await
    }

    pub async fn select_tag_tree(&mut self) -> Result<Vec<TagTreeNodeView>, DbError> {
        read_pool_queries::select_tag_tree_impl(&mut self.tx).await
    }

    pub async fn select_book_detail(&mut self, book_id: BookId) -> Result<Option<BookDetailView>, DbError> {
        read_pool_queries::select_book_detail_impl(&mut self.tx, book_id).await
    }

    pub async fn select_book_tag_index(&mut self) -> Result<Vec<BookTagBindingView>, DbError> {
        read_pool_queries::select_book_tag_index_impl(&mut self.tx).await
    }

    pub async fn select_book_bookmarks(&mut self, book_id: BookId) -> Result<Vec<BookmarkItemView>, DbError> {
        read_pool_queries::select_book_bookmarks_impl(&mut self.tx, book_id).await
    }

    pub async fn select_book_spans(&mut self, book_id: BookId) -> Result<Vec<BookSpanItemView>, DbError> {
        read_pool_queries::select_book_spans_impl(&mut self.tx, book_id).await
    }

    pub async fn select_conflict_inbox(&mut self) -> Result<Vec<ConflictInboxItemView>, DbError> {
        read_pool_queries::select_conflict_inbox_impl(&mut self.tx).await
    }

    pub async fn select_pending_historical_cas(
        &mut self,
        limit: NonZeroUsize,
    ) -> Result<Vec<PendingHistoricalCasView>, DbError> {
        read_pool_queries::select_pending_historical_cas_impl(&mut self.tx, limit).await
    }

    pub async fn finish(self) -> Result<(), DbError> {
        self.tx.commit().await.map_err(DbError::from)
    }
}
