use std::{num::NonZeroUsize, path::Path, sync::Arc};

use shiro_domain::BookId;
use shiro_sqlite_models::{ConnectionDrainBarrier, DbError, SqliteDriverConfig};

use crate::db::projections::{
    BookDetailView, BookSpanItemView, BookTagBindingView, BookmarkItemView, BookshelfCardView,
    ConflictInboxItemView, GroupTreeNodeView, PendingHistoricalCasView, TagTreeNodeView,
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
        let _ = (db_path, cfg, drain);
        todo!()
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
        let _ = (&mut self.tx, archived_only);
        todo!()
    }

    pub async fn select_group_tree(&mut self) -> Result<Vec<GroupTreeNodeView>, DbError> {
        let _ = &mut self.tx;
        todo!()
    }

    pub async fn select_tag_tree(&mut self) -> Result<Vec<TagTreeNodeView>, DbError> {
        let _ = &mut self.tx;
        todo!()
    }

    pub async fn select_book_detail(&mut self, book_id: BookId) -> Result<Option<BookDetailView>, DbError> {
        let _ = (&mut self.tx, book_id);
        todo!()
    }

    pub async fn select_book_tag_index(&mut self) -> Result<Vec<BookTagBindingView>, DbError> {
        let _ = &mut self.tx;
        todo!()
    }

    pub async fn select_book_bookmarks(&mut self, book_id: BookId) -> Result<Vec<BookmarkItemView>, DbError> {
        let _ = (&mut self.tx, book_id);
        todo!()
    }

    pub async fn select_book_spans(&mut self, book_id: BookId) -> Result<Vec<BookSpanItemView>, DbError> {
        let _ = (&mut self.tx, book_id);
        todo!()
    }

    pub async fn select_conflict_inbox(&mut self) -> Result<Vec<ConflictInboxItemView>, DbError> {
        let _ = &mut self.tx;
        todo!()
    }

    pub async fn select_pending_historical_cas(
        &mut self,
        limit: NonZeroUsize,
    ) -> Result<Vec<PendingHistoricalCasView>, DbError> {
        let _ = (&mut self.tx, limit);
        todo!()
    }

    pub async fn finish(self) -> Result<(), DbError> {
        self.tx.commit().await.map_err(DbError::from)
    }
}
