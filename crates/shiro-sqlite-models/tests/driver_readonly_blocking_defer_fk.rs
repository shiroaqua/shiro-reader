#![cfg(test)]
mod common;

use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use common::{
    book_id, driver_cfg, group_id, insert_work_book, insert_work_group, open_migrated_client_dbs,
    tag_id, ts,
};
use shiro_domain::TagValueRule;
use shiro_protocol::NonZeroDuration;
use shiro_sqlite_models::{
    ConnectionDrainBarrier, ShiroSqliteDriver, SqliteDriverConfig,
    scalars::{DbBookId, DbGroupId, DbTagId, DbTagValueRule, DbTimestamp},
    work_models,
};
use tempfile::tempdir;
use toasty_core::driver::operation::TransactionMode;

async fn open_competing_rw_db(
    db_path: &std::path::Path,
    busy_timeout_ms: u64,
    barrier: Arc<ConnectionDrainBarrier>,
) -> toasty::Db {
    let cfg = SqliteDriverConfig {
        busy_timeout: NonZeroDuration::try_new(Duration::from_millis(busy_timeout_ms)).unwrap(),
        read_pool_max_connections: NonZeroUsize::new(1).unwrap(),
    };
    let driver = ShiroSqliteDriver::open_read_write(db_path, cfg, barrier).unwrap();
    let mut db = toasty::Db::builder()
        .models(toasty::models!(work_models::BookGroupRecord))
        .max_pool_size(1)
        .build(driver)
        .await
        .unwrap();
    // Warm up the pooled SQLite connection so lock contention begins immediately on BEGIN IMMEDIATE.
    let _ = work_models::BookGroupRecord::all().exec(&mut db).await.unwrap();
    db
}

#[tokio::test]
async fn readonly_driver_rejects_missing_db_and_hard_blocks_all_toasty_writes() {
    let dir = tempdir().unwrap();
    let missing_path = dir.path().join("does_not_exist.db");

    // 1) OS-level SQLITE_OPEN_READ_ONLY MUST NOT create a missing database file.
    let missing_open = ShiroSqliteDriver::open_read_only(&missing_path, driver_cfg(), ConnectionDrainBarrier::new());
    if let Ok(driver) = missing_open
        && let Ok(mut db) = toasty::Db::builder()
            .models(toasty::models!(work_models::BookGroupRecord))
            .max_pool_size(1).build(driver).await
    {
        assert!(work_models::BookGroupRecord::all().exec(&mut db).await.is_err());
    }
    assert!(!missing_path.exists(), "open_read_only must never create a file on disk");

    // 2) Seed valid migrated DB via RW driver; RO driver permits reads & blocks top-level writes.
    let db_path = dir.path().join("client.db");
    let (mut rw_db, mut ro_db, _barrier) = open_migrated_client_dbs(&db_path).await;
    let g1 = group_id(1);
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, g1, None, "Seeded", false, 1_000).await.unwrap();
        tx.commit().await.unwrap();
    }
    let groups = work_models::BookGroupRecord::all().exec(&mut ro_db).await.unwrap();
    assert_eq!((groups.len(), groups[0].name.as_str()), (1, "Seeded"));

    let g1_filter = || work_models::BookGroupRecord::filter(work_models::BookGroupRecord::fields().id().eq(DbGroupId::from(g1)));
    assert!(insert_work_group(&mut ro_db, group_id(2), None, "IllegalInsert", false, 1_100).await.is_err());
    assert!(ro_db.transaction_builder().begin().await.is_err());
    assert!(ro_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.is_err());
    assert!(g1_filter().update().name("IllegalUpdate".to_owned()).exec(&mut ro_db).await.is_err());
    assert!(g1_filter().delete().exec(&mut ro_db).await.is_err());

    // 3) Explicit read_only(true) tx on ro_db MUST reject create/update/delete.
    {
        let mut rtx = ro_db.transaction_builder().read_only(true).begin().await.unwrap();
        assert_eq!(work_models::BookGroupRecord::all().exec(&mut rtx).await.unwrap().len(), 1);
        assert!(insert_work_group(&mut rtx, group_id(3), None, "RoTxInsert", false, 1_150).await.is_err());
        assert!(g1_filter().update().name("RoTxUpdate".to_owned()).exec(&mut rtx).await.is_err());
        assert!(g1_filter().delete().exec(&mut rtx).await.is_err());
        rtx.rollback().await.unwrap();
    }

    // 4) Explicit read_only(true) tx on rw_db MUST reject writes via tx_read_only & reset afterward.
    {
        let mut rw_rtx = rw_db.transaction_builder().read_only(true).begin().await.unwrap();
        assert_eq!(work_models::BookGroupRecord::all().exec(&mut rw_rtx).await.unwrap().len(), 1);
        assert!(insert_work_group(&mut rw_rtx, group_id(4), None, "RwRoTxInsert", false, 1_200).await.is_err());
        assert!(g1_filter().update().name("RwRoTxUpdate".to_owned()).exec(&mut rw_rtx).await.is_err());
        assert!(g1_filter().delete().exec(&mut rw_rtx).await.is_err());
        rw_rtx.rollback().await.unwrap();
    }

    let g_after = group_id(5);
    {
        let mut wtx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut wtx, g_after, None, "AfterTxReadOnlyReset", false, 1_300).await.unwrap();
        wtx.commit().await.unwrap();
    }
    let after = work_models::BookGroupRecord::all().exec(&mut ro_db).await.unwrap();
    assert_eq!(after.len(), 2);
    assert!(after.iter().any(|g| g.id == DbGroupId::from(g1) && g.name == "Seeded"));
    assert!(after.iter().any(|g| g.id == DbGroupId::from(g_after) && g.name == "AfterTxReadOnlyReset"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_isolation_keeps_tokio_workers_responsive_under_busy_timeout_write_contention() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, ro_db, barrier) = open_migrated_client_dbs(&db_path).await;
    let mut contender_a = open_competing_rw_db(&db_path, 400, Arc::clone(&barrier)).await;
    let mut contender_b = open_competing_rw_db(&db_path, 400, Arc::clone(&barrier)).await;

    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, group_id(10), None, "Initial", false, 1_000).await.unwrap();
        tx.commit().await.unwrap();
    }

    // Hold an active Immediate write lock so two competing RW handles enter real SQLite busy_timeout waits.
    let mut active_tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
    insert_work_group(&mut active_tx, group_id(11), None, "Uncommitted", false, 2_000).await.unwrap();

    let writer_a = tokio::spawn(async move {
        let mut tx = contender_a.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, group_id(12), None, "ContenderA", false, 2_100).await.unwrap();
        tx.commit().await.unwrap();
        drop(contender_a);
    });
    let writer_b = tokio::spawn(async move {
        let mut tx = contender_b.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, group_id(13), None, "ContenderB", false, 2_200).await.unwrap();
        tx.commit().await.unwrap();
        drop(contender_b);
    });

    let mut read_handles = Vec::new();
    for _ in 0..4 {
        let mut reader = ro_db.clone();
        read_handles.push(tokio::spawn(async move {
            let mut rtx = reader.transaction_builder().read_only(true).begin().await.unwrap();
            let rows = work_models::BookGroupRecord::all().exec(&mut rtx).await.unwrap();
            rtx.commit().await.unwrap();
            rows.len()
        }));
    }

    // With worker_threads = 2 and two blocked busy_timeout writers, synchronous SQLite I/O on Tokio
    // workers would stall this 5 * 10ms heartbeat for >= 400ms instead of finishing under 150ms.
    let heartbeat = tokio::spawn(async {
        let start = tokio::time::Instant::now();
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        start.elapsed()
    });

    for h in read_handles {
        assert_eq!(h.await.unwrap(), 1, "WAL readers must see pre-commit snapshot without blocking");
    }
    let elapsed = heartbeat.await.unwrap();
    assert!(
        elapsed < Duration::from_millis(150),
        "Tokio worker threads were starved during SQLite busy_timeout contention: {elapsed:?}"
    );

    active_tx.commit().await.unwrap();
    writer_a.await.unwrap();
    writer_b.await.unwrap();

    let mut ro_after = ro_db;
    assert_eq!(work_models::BookGroupRecord::all().exec(&mut ro_after).await.unwrap().len(), 4);
    drop(ro_after);
    drop(rw_db);
}

#[tokio::test]
async fn immediate_tx_auto_defers_foreign_keys_until_commit_and_rolls_back_dangling_fk() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, mut ro_db, _barrier) = open_migrated_client_dbs(&db_path).await;
    let (parent_g, child_g, b1) = (group_id(20), group_id(21), book_id(20));

    // 1) Valid deferred FK: insert child group & child book BEFORE parent group in one Immediate tx.
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, child_g, Some(parent_g), "ChildFirst", false, 1_000).await.unwrap();
        insert_work_book(&mut tx, b1, Some(parent_g), 1, "BookBeforeParent", false, 1_000).await.unwrap();
        insert_work_group(&mut tx, parent_g, None, "ParentInsertedLast", false, 1_000).await.unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(work_models::BookGroupRecord::all().exec(&mut ro_db).await.unwrap().len(), 2);
    assert_eq!(work_models::BookRecord::all().exec(&mut ro_db).await.unwrap().len(), 1);

    // 2) Dangling FK on 2nd Immediate tx verifies per-tx defer re-injection and explicit ROLLBACK.
    let g_should_rollback = group_id(22);
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, g_should_rollback, None, "MustRollback", false, 2_000).await.unwrap();
        insert_work_book(&mut tx, book_id(22), Some(group_id(999)), 2, "Dangling", false, 2_000)
            .await.expect("deferred FK must allow child insert inside 2nd Immediate tx");
        assert!(tx.commit().await.is_err(), "dangling foreign key MUST fail at Immediate commit boundary");
    }
    let groups_after_rb = work_models::BookGroupRecord::all().exec(&mut ro_db).await.unwrap();
    assert_eq!(groups_after_rb.len(), 2);
    assert!(groups_after_rb.iter().all(|g| g.id != DbGroupId::from(g_should_rollback)));
    let persisted_books = work_models::BookRecord::all().exec(&mut ro_db).await.unwrap();
    assert_eq!((persisted_books.len(), persisted_books[0].id), (1, DbBookId::from(b1)));

    // 3) 3rd Immediate tx MUST succeed (proving failed commit rolled back and released lock).
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, group_id(23), None, "PostRollbackWrite", false, 3_000).await.unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(work_models::BookGroupRecord::all().exec(&mut ro_db).await.unwrap().len(), 3);
}

#[tokio::test]
async fn on_delete_restrict_blocks_deleting_non_empty_parent_group_or_tag() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, mut ro_db, _barrier) = open_migrated_client_dbs(&db_path).await;
    let (g_parent, g_child, g_with_book, b_direct) = (group_id(30), group_id(31), group_id(32), book_id(30));
    let (t_parent, t_child) = (tag_id(30), tag_id(31));
    let rule = DbTagValueRule::from(&TagValueRule::FlagOnly);

    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, g_parent, None, "ParentGroup", false, 1_000).await.unwrap();
        insert_work_group(&mut tx, g_child, Some(g_parent), "ChildGroup", false, 1_000).await.unwrap();
        insert_work_group(&mut tx, g_with_book, None, "BookOwnerGroup", false, 1_000).await.unwrap();
        insert_work_book(&mut tx, b_direct, Some(g_with_book), 3, "DirectBook", false, 1_000).await.unwrap();
        for (tid, parent, name) in [(t_parent, None, "ParentTag"), (t_child, Some(t_parent), "ChildTag")] {
            work_models::TagDefinitionRecord::create()
                .id(DbTagId::from(tid)).parent_id(parent.map(DbTagId::from)).name(name.to_owned())
                .color("#112233".to_owned()).value_rule(rule.clone())
                .created_at(DbTimestamp::from(ts(1_000))).updated_at(DbTimestamp::from(ts(1_000)))
                .exec(&mut tx).await.unwrap();
        }
        tx.commit().await.unwrap();
    }

    // 1) Parent group with live child group MUST fail ON DELETE RESTRICT and keep child intact.
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        match work_models::BookGroupRecord::filter(work_models::BookGroupRecord::fields().id().eq(DbGroupId::from(g_parent)))
            .delete().exec(&mut tx).await
        {
            Ok(()) => assert!(tx.commit().await.is_err(), "ON DELETE RESTRICT must block parent group delete"),
            Err(_) => { let _ = tx.rollback().await; }
        }
    }
    let groups = work_models::BookGroupRecord::all().exec(&mut ro_db).await.unwrap();
    assert_eq!(groups.len(), 3);
    assert_eq!(groups.iter().find(|g| g.id == DbGroupId::from(g_child)).unwrap().parent_id, Some(DbGroupId::from(g_parent)));

    // 2) Group owning a live direct book MUST fail ON DELETE RESTRICT and keep book.group_id intact.
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        match work_models::BookGroupRecord::filter(work_models::BookGroupRecord::fields().id().eq(DbGroupId::from(g_with_book)))
            .delete().exec(&mut tx).await
        {
            Ok(()) => assert!(tx.commit().await.is_err(), "ON DELETE RESTRICT must block group with live book"),
            Err(_) => { let _ = tx.rollback().await; }
        }
    }
    let books = work_models::BookRecord::all().exec(&mut ro_db).await.unwrap();
    assert_eq!((books.len(), books[0].id, books[0].group_id), (1, DbBookId::from(b_direct), Some(DbGroupId::from(g_with_book))));

    // 3) Parent tag with live child tag MUST fail ON DELETE RESTRICT and keep child tag intact.
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        match work_models::TagDefinitionRecord::filter(work_models::TagDefinitionRecord::fields().id().eq(DbTagId::from(t_parent)))
            .delete().exec(&mut tx).await
        {
            Ok(()) => assert!(tx.commit().await.is_err(), "ON DELETE RESTRICT must block parent tag delete"),
            Err(_) => { let _ = tx.rollback().await; }
        }
    }
    let tags = work_models::TagDefinitionRecord::all().exec(&mut ro_db).await.unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags.iter().find(|t| t.id == DbTagId::from(t_child)).unwrap().parent_id, Some(DbTagId::from(t_parent)));
}
