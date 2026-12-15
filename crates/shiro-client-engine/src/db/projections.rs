use std::num::NonZeroUsize;

use serde::{Deserialize, Serialize};
use shiro_domain::{
    ArchiveState, BookAuthorsView, BookId, BookProgression, BookType, BookmarkId, BookmarkLocator,
    CommandId, ContentHash, FileSize, GroupId, HighlightAppearance, HighlightLocator, PageCount,
    SectionKey, SpanId, TagId, TagValueRule, Timestamp,
};
use shiro_error_catalog::ErrorCode;
use shiro_sqlite_models::DbError;

use crate::db::read_pool::ClientReadPool;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookshelfCardView {
    pub id: BookId,
    pub group_id: Option<GroupId>,
    pub file_hash: ContentHash,
    pub title: String,
    pub subtitle: Option<String>,
    pub authors: BookAuthorsView,
    pub book_type: BookType,
    pub file_size: FileSize,
    pub page_count: PageCount,
    pub archive_state: ArchiveState,
    pub effective_archived: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupTreeNodeView {
    pub id: GroupId,
    pub parent_id: Option<GroupId>,
    pub name: String,
    pub archive_state: ArchiveState,
    pub effective_archived: bool,
    pub direct_book_count: u64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagTreeNodeView {
    pub id: TagId,
    pub parent_id: Option<TagId>,
    pub name: String,
    pub color: String,
    pub value_rule: TagValueRule,
    pub bound_book_count: u64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookTagBindingView {
    pub book_id: BookId,
    pub tag_id: TagId,
    pub value: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookDetailView {
    pub card: BookshelfCardView,
    pub publisher: Option<String>,
    pub published_date: Option<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub identifier: Option<String>,
    pub tags: Vec<BookTagBindingView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookmarkItemView {
    pub id: BookmarkId,
    pub book_id: BookId,
    pub locator: BookmarkLocator,
    pub progression: Option<BookProgression>,
    pub label: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookSpanItemView {
    pub id: SpanId,
    pub book_id: BookId,
    pub locator: HighlightLocator,
    pub progression: Option<BookProgression>,
    pub quote: String,
    pub appearance: HighlightAppearance,
    pub section_keys: Vec<SectionKey>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictInboxItemView {
    pub command_id: CommandId,
    pub error_code: ErrorCode,
    pub detected_at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingHistoricalCasView {
    pub book_id: BookId,
    pub file_hash: ContentHash,
    pub book_type: BookType,
    pub file_size: FileSize,
}

// CQRS zero-hydration query entrypoints (each runs inside a single ClientReadTx to pin one WAL read-mark).

pub async fn query_bookshelf_cards(pool: &ClientReadPool) -> Result<Vec<BookshelfCardView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_bookshelf_cards(false).await?;
    tx.finish().await?;
    Ok(rows)
}

pub async fn query_archived_books(pool: &ClientReadPool) -> Result<Vec<BookshelfCardView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_bookshelf_cards(true).await?;
    tx.finish().await?;
    Ok(rows)
}

pub async fn query_group_tree(pool: &ClientReadPool) -> Result<Vec<GroupTreeNodeView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_group_tree().await?;
    tx.finish().await?;
    Ok(rows)
}

pub async fn query_tag_tree(pool: &ClientReadPool) -> Result<Vec<TagTreeNodeView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_tag_tree().await?;
    tx.finish().await?;
    Ok(rows)
}

pub async fn query_book_detail(pool: &ClientReadPool, book_id: BookId) -> Result<Option<BookDetailView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let detail = tx.select_book_detail(book_id).await?;
    tx.finish().await?;
    Ok(detail)
}

pub async fn query_book_tag_index(pool: &ClientReadPool) -> Result<Vec<BookTagBindingView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_book_tag_index().await?;
    tx.finish().await?;
    Ok(rows)
}

pub async fn query_book_bookmarks(pool: &ClientReadPool, book_id: BookId) -> Result<Vec<BookmarkItemView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_book_bookmarks(book_id).await?;
    tx.finish().await?;
    Ok(rows)
}

pub async fn query_book_spans(pool: &ClientReadPool, book_id: BookId) -> Result<Vec<BookSpanItemView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_book_spans(book_id).await?;
    tx.finish().await?;
    Ok(rows)
}

pub async fn query_conflict_inbox(pool: &ClientReadPool) -> Result<Vec<ConflictInboxItemView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_conflict_inbox().await?;
    tx.finish().await?;
    Ok(rows)
}

pub async fn query_pending_historical_cas(
    pool: &ClientReadPool,
    limit: NonZeroUsize,
) -> Result<Vec<PendingHistoricalCasView>, DbError> {
    let mut handle = pool.checkout();
    let mut tx = handle.begin_read_tx().await?;
    let rows = tx.select_pending_historical_cas(limit).await?;
    tx.finish().await?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use shiro_protocol::NonZeroDuration;
    use shiro_sqlite_models::{ConnectionDrainBarrier, SqliteDriverConfig};

    use super::*;
    use crate::db::write_db::ClientWriteDb;

    #[tokio::test]
    async fn all_ten_projection_queries_execute_in_single_read_tx() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("client_proj.db");
        let cfg = SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_secs(2))?,
            read_pool_max_connections: NonZeroUsize::new(2).ok_or("non-zero pool")?,
        };
        let mut write_db = ClientWriteDb::open(&db_path, &cfg).await?;
        let read_drain = ConnectionDrainBarrier::new();
        let pool = ClientReadPool::open(&db_path, &cfg, Arc::clone(&read_drain)).await?;
        let book_id = BookId::from_uuid(uuid::Uuid::from_u128(42));
        let limit = NonZeroUsize::new(10).ok_or("non-zero limit")?;

        let mut h1 = pool.checkout();
        let rtx1 = h1.begin_read_tx().await?;
        write_db.begin_local_write_tx().await?.commit().await?;
        let mut h2 = pool.checkout();
        let rtx2 = h2.begin_read_tx().await?;
        rtx1.finish().await?;
        rtx2.finish().await?;

        assert!(query_bookshelf_cards(&pool).await?.is_empty());
        assert!(query_archived_books(&pool).await?.is_empty());
        assert!(query_group_tree(&pool).await?.is_empty());
        assert!(query_tag_tree(&pool).await?.is_empty());
        assert!(query_book_detail(&pool, book_id).await?.is_none());
        assert!(query_book_tag_index(&pool).await?.is_empty());
        assert!(query_book_bookmarks(&pool, book_id).await?.is_empty());
        assert!(query_book_spans(&pool, book_id).await?.is_empty());
        assert!(query_conflict_inbox(&pool).await?.is_empty());
        assert!(query_pending_historical_cas(&pool, limit).await?.is_empty());

        drop((h1, h2, pool));
        read_drain.wait_zero().await;
        let (_path, write_drain) = write_db.into_drain_barrier();
        write_drain.wait_zero().await;
        assert_eq!(read_drain.active_count(), 0);
        assert_eq!(write_drain.active_count(), 0);
        Ok(())
    }
}
