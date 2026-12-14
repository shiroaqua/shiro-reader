#![cfg(test)]
mod common;

use std::{sync::Arc, time::Duration};
use common::{
    book_id, bookmark_id, driver_cfg, epub_bookmark_locator, group_id, hash_b, insert_work_group,
    open_migrated_client_dbs, tag_id, ts,
};
use shiro_domain::{BookType, FileSize, PageCount, TagValueRule};
use shiro_sqlite_models::{
    ConnectionDrainBarrier, DbError, DrainedSqlitePath, ShiroSqliteDriver, base_models,
    run_wal_checkpoint,
    scalars::{
        DbBookId, DbBookType, DbBookmarkId, DbBookmarkLocator, DbContentHash, DbFileSize,
        DbGroupId, DbPageCount, DbTagId, DbTagValueRule, DbTimestamp,
    },
    work_models,
};
use tempfile::tempdir;
use toasty_core::driver::operation::TransactionMode;

macro_rules! assert_library_family_partial_unique_and_bookmarks {
    ($family:ident, $db:expr, $seed_base:expr) => {{
        let db = $db;
        let base: u128 = $seed_base;
        let g_root = group_id(base + 1);
        let g_other_root = group_id(base + 2);
        let mk_group = |id, parent: Option<shiro_domain::GroupId>, name: &str, archived: bool, t: i64| {
            $family::BookGroupRecord::create()
                .id(DbGroupId::from(id))
                .parent_id(parent.map(DbGroupId::from))
                .name(name.to_owned())
                .archived(archived)
                .archived_at(archived.then_some(DbTimestamp::from(ts(t))))
                .created_at(DbTimestamp::from(ts(t)))
                .updated_at(DbTimestamp::from(ts(t)))
        };
        let mk_book = |id, group: Option<shiro_domain::GroupId>, seed: u8, title: &str, archived: bool, t: i64| {
            $family::BookRecord::create()
                .id(DbBookId::from(id))
                .group_id(group.map(DbGroupId::from))
                .file_hash(DbContentHash::from(hash_b(seed)))
                .book_type(DbBookType::from(BookType::Epub))
                .file_size(DbFileSize::from(FileSize::try_new(4096).unwrap()))
                .page_count(DbPageCount::from(PageCount::new(120)))
                .title(title.to_owned())
                .archived(archived)
                .archived_at(archived.then_some(DbTimestamp::from(ts(t))))
                .created_at(DbTimestamp::from(ts(t)))
                .updated_at(DbTimestamp::from(ts(t)))
        };

        // 1) book_groups: root (parent_id IS NULL) & child (parent_id IS NOT NULL) partial unique indexes
        mk_group(g_root, None, "Inbox", true, 1_000).exec(db).await.unwrap();
        assert!(
            mk_group(group_id(base + 3), None, "Inbox", false, 1_100).exec(db).await.is_err(),
            "root duplicate group name must fail even when existing row is archived"
        );
        mk_group(g_other_root, None, "OtherRoot", false, 1_200).exec(db).await.unwrap();
        mk_group(group_id(base + 4), Some(g_root), "Sub", true, 1_300).exec(db).await.unwrap();
        assert!(
            mk_group(group_id(base + 5), Some(g_root), "Sub", false, 1_400).exec(db).await.is_err(),
            "same non-null parent duplicate group name must fail even when existing row is archived"
        );
        mk_group(group_id(base + 6), Some(g_other_root), "Sub", false, 1_500).exec(db).await.unwrap();

        // 2) books: root (group_id IS NULL) & grouped (group_id IS NOT NULL) partial unique indexes
        let b_root = book_id(base + 1);
        mk_book(b_root, None, 1, "Dune", true, 1_600).exec(db).await.unwrap();
        assert!(
            mk_book(book_id(base + 2), None, 2, "Dune", false, 1_700).exec(db).await.is_err(),
            "duplicate root book title must fail even when existing book is archived"
        );
        mk_book(book_id(base + 3), Some(g_root), 3, "Dune", true, 1_800).exec(db).await.unwrap();
        assert!(
            mk_book(book_id(base + 4), Some(g_root), 4, "Dune", false, 1_900).exec(db).await.is_err(),
            "duplicate grouped book title must fail even when existing book is archived"
        );
        mk_book(book_id(base + 5), Some(g_other_root), 5, "Dune", false, 2_000).exec(db).await.unwrap();

        // 3) tag_definitions: root & child partial unique indexes
        let t_root = tag_id(base + 1);
        let t_other = tag_id(base + 2);
        let rule = DbTagValueRule::from(&TagValueRule::FlagOnly);
        let mk_tag = |id, parent: Option<shiro_domain::TagId>, name: &str, t: i64| {
            $family::TagDefinitionRecord::create()
                .id(DbTagId::from(id))
                .parent_id(parent.map(DbTagId::from))
                .name(name.to_owned())
                .color("#112233".to_owned())
                .value_rule(rule.clone())
                .created_at(DbTimestamp::from(ts(t)))
                .updated_at(DbTimestamp::from(ts(t)))
        };
        mk_tag(t_root, None, "SciFi", 2_100).exec(db).await.unwrap();
        assert!(mk_tag(tag_id(base + 3), None, "SciFi", 2_200).exec(db).await.is_err());
        mk_tag(t_other, None, "Classic", 2_250).exec(db).await.unwrap();
        mk_tag(tag_id(base + 4), Some(t_root), "Hard", 2_300).exec(db).await.unwrap();
        assert!(mk_tag(tag_id(base + 5), Some(t_root), "Hard", 2_350).exec(db).await.is_err());
        mk_tag(tag_id(base + 6), Some(t_other), "Hard", 2_400).exec(db).await.unwrap();

        // 4) Rule D-13(1): book_bookmarks MUST allow co-located distinct UUIDv7 bookmarks.
        let same_loc = DbBookmarkLocator::from(&epub_bookmark_locator("ch1.xhtml", "epubcfi(/6/2!/4/2:0)"));
        for idx in 1u128..=2 {
            $family::BookBookmarkRecord::create()
                .id(DbBookmarkId::from(bookmark_id(base + idx)))
                .book_id(DbBookId::from(b_root))
                .locator(same_loc.clone())
                .progression(Some(0.25))
                .label(Some(format!("CoLocated-{idx}")))
                .created_at(DbTimestamp::from(ts(3_000)))
                .updated_at(DbTimestamp::from(ts(3_000)))
                .exec(db)
                .await
                .unwrap();
        }
        assert_eq!($family::BookBookmarkRecord::all().exec(db).await.unwrap().len(), 2);
    }};
}

#[tokio::test]
async fn client_work_and_base_dual_partial_unique_indexes_reject_same_parent_duplicates() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, _ro_db, _barrier) = open_migrated_client_dbs(&db_path).await;

    assert_library_family_partial_unique_and_bookmarks!(work_models, &mut rw_db, 0);
    assert_library_family_partial_unique_and_bookmarks!(base_models, &mut rw_db, 100);
}

#[tokio::test]
async fn drain_barrier_wait_zero_then_wal_checkpoint_truncates_with_busy_zero() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, mut ro_db, barrier) = open_migrated_client_dbs(&db_path).await;

    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        for i in 1u128..=8 {
            insert_work_group(&mut tx, group_id(200 + i), None, &format!("WalGroup-{i}"), false, 5_000)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
    }
    assert_eq!(work_models::BookGroupRecord::all().exec(&mut ro_db).await.unwrap().len(), 8);
    assert!(barrier.active_count() >= 1, "active SQLite connections must be tracked by drain barrier");

    // Both wait_zero() and DrainedSqlitePath::wait_drained() MUST stay parked while handles live.
    let mut wait_zero_handle = tokio::spawn({
        let b = Arc::clone(&barrier);
        async move { b.wait_zero().await }
    });
    let mut drain_handle = tokio::spawn(DrainedSqlitePath::wait_drained(
        db_path.clone(),
        Arc::clone(&barrier),
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(40), &mut wait_zero_handle).await.is_err(),
        "ConnectionDrainBarrier::wait_zero must stay parked while connections are active"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(40), &mut drain_handle).await.is_err(),
        "DrainedSqlitePath::wait_drained must stay parked while connections are active"
    );

    drop(ro_db);
    drop(rw_db);

    tokio::time::timeout(Duration::from_secs(2), wait_zero_handle)
        .await
        .expect("wait_zero must wake once all handles are dropped")
        .unwrap();
    let drained = tokio::time::timeout(Duration::from_secs(2), drain_handle)
        .await
        .expect("wait_drained must resolve promptly after dropping handles")
        .unwrap();
    assert_eq!(barrier.active_count(), 0);
    assert_eq!(drained.as_path(), db_path.as_path());

    let report = run_wal_checkpoint(drained).await.unwrap();
    assert_eq!(report.busy, 0, "WAL checkpoint after full drain MUST return busy == 0");

    let wal_path = db_path.with_file_name("client.db-wal");
    if wal_path.exists() {
        assert_eq!(std::fs::metadata(&wal_path).unwrap().len(), 0, "-wal file must be truncated to 0 bytes");
    }
}

#[tokio::test]
async fn run_wal_checkpoint_rejects_active_external_ro_snapshot_with_busy_error() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, ro_db, barrier1) = open_migrated_client_dbs(&db_path).await;

    // Seed baseline row so external RO snapshot pins an earlier WAL generation.
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, group_id(300), None, "Baseline", false, 1_000).await.unwrap();
        tx.commit().await.unwrap();
    }

    // Open an independent RO connection (tracked by barrier2) and pin an active read transaction.
    let barrier2 = ConnectionDrainBarrier::new();
    let ext_ro_driver = ShiroSqliteDriver::open_read_only(&db_path, driver_cfg(), Arc::clone(&barrier2)).unwrap();
    let mut ext_ro_db = toasty::Db::builder()
        .models(toasty::models!(work_models::BookGroupRecord))
        .max_pool_size(1)
        .build(ext_ro_driver)
        .await
        .unwrap();
    let mut ext_rtx = ext_ro_db.transaction_builder().read_only(true).begin().await.unwrap();
    assert_eq!(work_models::BookGroupRecord::all().exec(&mut ext_rtx).await.unwrap().len(), 1);

    // Append newer WAL frames while ext_rtx holds the older WAL snapshot.
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        for i in 1u128..=6 {
            insert_work_group(&mut tx, group_id(310 + i), None, &format!("Pinned-{i}"), false, 2_000)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
    }

    // Drain group 1 completely; checkpoint MUST fail with WalCheckpointBusy because ext_rtx pins WAL.
    drop(ro_db);
    drop(rw_db);
    barrier1.wait_zero().await;
    assert_eq!(barrier1.active_count(), 0);
    let drained1 = DrainedSqlitePath::wait_drained(db_path.clone(), Arc::clone(&barrier1)).await;
    let busy_res = run_wal_checkpoint(drained1).await;
    assert!(
        matches!(busy_res, Err(DbError::WalCheckpointBusy { busy, .. }) if busy > 0),
        "WAL truncate checkpoint under active external snapshot MUST return Err(WalCheckpointBusy), got {busy_res:?}"
    );

    // Release external RO snapshot, drain barrier2, and confirm checkpoint now succeeds with busy == 0.
    ext_rtx.commit().await.unwrap();
    drop(ext_ro_db);
    barrier2.wait_zero().await;
    assert_eq!(barrier2.active_count(), 0);
    let drained2 = DrainedSqlitePath::wait_drained(db_path.clone(), Arc::clone(&barrier2)).await;
    let report = run_wal_checkpoint(drained2).await.unwrap();
    assert_eq!(report.busy, 0, "WAL checkpoint MUST succeed once external snapshot is released");
}
