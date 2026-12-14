#![cfg(test)]
#![allow(dead_code)]

use std::{num::NonZeroUsize, path::Path, sync::Arc, time::Duration};
use shiro_domain::{
    BookId, BookType, BookmarkId, BookmarkLocator, ChainHash, CommandId, ContentHash, DeviceId,
    EpubPointCfi, EpubPointTarget, EpubResourcePath, FileSize, GroupId, HighlightAppearance,
    HighlightColor, HighlightLocator, PageCount, PdfDestination, SpanId, TagId, Timestamp,
};
use shiro_protocol::{Hlc, NonZeroDuration};
use shiro_sqlite_models::{
    ConnectionDrainBarrier, SchemaKind, ShiroSqliteDriver, SqliteDriverConfig,
    apply_tier2_migrations, base_models, client_meta_models,
    scalars::{DbBookId, DbBookType, DbContentHash, DbFileSize, DbGroupId, DbPageCount, DbTimestamp},
    work_models,
};
use uuid::Uuid;

pub fn driver_cfg() -> SqliteDriverConfig {
    SqliteDriverConfig {
        busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000)).unwrap(),
        read_pool_max_connections: NonZeroUsize::new(4).unwrap(),
    }
}

pub fn uuid_n(n: u128) -> Uuid { Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n) }
pub fn book_id(n: u128) -> BookId { BookId::from_uuid(uuid_n(n)) }
pub fn group_id(n: u128) -> GroupId { GroupId::from_uuid(uuid_n(0x1000 + n)) }
pub fn tag_id(n: u128) -> TagId { TagId::from_uuid(uuid_n(0x2000 + n)) }
pub fn bookmark_id(n: u128) -> BookmarkId { BookmarkId::from_uuid(uuid_n(0x3000 + n)) }
pub fn span_id(n: u128) -> SpanId { SpanId::from_uuid(uuid_n(0x4000 + n)) }
pub fn cmd_id(n: u128) -> CommandId { CommandId::from_uuid(uuid_n(0x5000 + n)) }
pub fn device_id(n: u128) -> DeviceId { DeviceId::from_uuid(uuid_n(0x6000 + n)) }
pub fn hash_b(b: u8) -> ContentHash { ContentHash::from_bytes([b; 32]) }
pub fn chain_b(b: u8) -> ChainHash { ChainHash::from_bytes([b; 32]) }
pub fn hlc(wall_ms: u64, logical: u16, node: u128) -> Hlc { Hlc::new(wall_ms, logical, device_id(node)) }
pub fn ts(ms: i64) -> Timestamp { Timestamp::from_millis(ms) }

pub fn pdf_bookmark_locator(page: u32) -> BookmarkLocator {
    BookmarkLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } }
}

pub fn epub_bookmark_locator(path: &str, cfi: &str) -> BookmarkLocator {
    BookmarkLocator::Epub {
        resource_path: EpubResourcePath::parse(path.into()).unwrap(),
        fragment: None,
        target: EpubPointTarget::Cfi(EpubPointCfi::parse(cfi.into()).unwrap()),
    }
}

pub fn epub_highlight_locator(path: &str, range: &str) -> HighlightLocator {
    HighlightLocator::Epub {
        resource_path: EpubResourcePath::parse(path.into()).unwrap(),
        range_cfi: shiro_domain::EpubRangeCfi::parse(range.into()).unwrap(),
    }
}

pub fn yellow_appearance() -> HighlightAppearance {
    HighlightAppearance::Highlight { color: HighlightColor::parse("#FFEE0080".into()).unwrap() }
}

pub async fn open_migrated_client_dbs(db_path: &Path) -> (toasty::Db, toasty::Db, Arc<ConnectionDrainBarrier>) {
    let cfg = driver_cfg();
    apply_tier2_migrations(db_path, SchemaKind::Client, cfg).await.unwrap();
    let barrier = ConnectionDrainBarrier::new();
    let rw_driver = ShiroSqliteDriver::open_read_write(db_path, cfg, Arc::clone(&barrier)).unwrap();
    let rw_db = toasty::Db::builder()
        .models(toasty::models!(
            base_models::BookRecord, base_models::BookMetadataRecord, base_models::BookGroupRecord,
            base_models::TagDefinitionRecord, base_models::BookTagRecord, base_models::BookBookmarkRecord,
            base_models::BookSpanRecord, base_models::BookSpanSectionRecord, base_models::AttrHlcRecord,
            base_models::TombstoneRecord,
            work_models::BookRecord, work_models::BookMetadataRecord, work_models::BookGroupRecord,
            work_models::TagDefinitionRecord, work_models::BookTagRecord, work_models::BookBookmarkRecord,
            work_models::BookSpanRecord, work_models::BookSpanSectionRecord, work_models::AttrHlcRecord,
            work_models::TombstoneRecord,
            client_meta_models::BaseSyncMetaRecord, client_meta_models::PendingOutboxRecord,
            client_meta_models::OutboxDepRecord, client_meta_models::ConflictInboxRecord,
            client_meta_models::SyncStateRecord, client_meta_models::PendingHistoricalCasRecord,
        ))
        .max_pool_size(1).build(rw_driver).await.unwrap();

    let ro_driver = ShiroSqliteDriver::open_read_only(db_path, cfg, Arc::clone(&barrier)).unwrap();
    let ro_db = toasty::Db::builder()
        .models(toasty::models!(
            work_models::BookRecord, work_models::BookMetadataRecord, work_models::BookGroupRecord,
            work_models::TagDefinitionRecord, work_models::BookTagRecord, work_models::BookBookmarkRecord,
            work_models::BookSpanRecord, work_models::BookSpanSectionRecord, work_models::AttrHlcRecord,
            work_models::TombstoneRecord, client_meta_models::ConflictInboxRecord,
            client_meta_models::SyncStateRecord, client_meta_models::PendingHistoricalCasRecord,
        ))
        .max_pool_size(cfg.read_pool_max_connections.get()).build(ro_driver).await.unwrap();
    (rw_db, ro_db, barrier)
}

pub async fn insert_work_group(
    exec: &mut dyn toasty::Executor, id: GroupId, parent: Option<GroupId>, name: &str, archived: bool, now_ms: i64,
) -> toasty::Result<work_models::BookGroupRecord> {
    work_models::BookGroupRecord::create()
        .id(DbGroupId::from(id)).parent_id(parent.map(DbGroupId::from)).name(name.to_owned())
        .archived(archived).archived_at(archived.then_some(DbTimestamp::from(ts(now_ms))))
        .created_at(DbTimestamp::from(ts(now_ms))).updated_at(DbTimestamp::from(ts(now_ms)))
        .exec(exec).await
}

pub async fn insert_work_book(
    exec: &mut dyn toasty::Executor, id: BookId, group: Option<GroupId>, hash_seed: u8, title: &str, archived: bool, now_ms: i64,
) -> toasty::Result<work_models::BookRecord> {
    work_models::BookRecord::create()
        .id(DbBookId::from(id)).group_id(group.map(DbGroupId::from)).file_hash(DbContentHash::from(hash_b(hash_seed)))
        .book_type(DbBookType::from(BookType::Epub)).file_size(DbFileSize::from(FileSize::try_new(4096).unwrap()))
        .page_count(DbPageCount::from(PageCount::new(120))).title(title.to_owned()).archived(archived)
        .archived_at(archived.then_some(DbTimestamp::from(ts(now_ms))))
        .created_at(DbTimestamp::from(ts(now_ms))).updated_at(DbTimestamp::from(ts(now_ms)))
        .exec(exec).await
}
