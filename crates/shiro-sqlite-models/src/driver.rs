//! Custom SQLite driver and dedicated-worker connection for `toasty-core 0.12.0`.
//!
//! Hand-desugared without `async-trait` per `VETO-4.4` and `workspace_contracts.md §4.7`.
//! This is the sole approved dynamic-async driver boundary in the L0..=L5 shared crates.

use std::{
    borrow::Cow,
    future::{self, Future},
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use rusqlite::OpenFlags;
use toasty_core::{
    Schema,
    driver::{
        Capability, ConnectContext, Connection, Driver, ExecResponse,
        operation::{Operation, Transaction, TransactionMode},
    },
    schema::db::{AppliedMigration, Migration},
    stmt,
};
use tokio::sync::{mpsc, oneshot};

use crate::{ConnectionDrainBarrier, DbError, SqliteDriverConfig, drain::ConnectionDrainGuard};

const WORKER_CHANNEL_CAPACITY: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SqliteOpenMode { ReadWrite, ReadOnly }

pub(crate) enum WorkerCmd {
    Exec { schema: Arc<Schema>, op: Box<Operation>, reply: oneshot::Sender<toasty_core::Result<ExecResponse>> },
    Ping { reply: oneshot::Sender<toasty_core::Result<()>> },
    CloseWhenIdle,
}

pub(crate) struct RoCloseHandle(mpsc::WeakSender<WorkerCmd>);

impl std::fmt::Debug for RoCloseHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RoCloseHandle").finish()
    }
}

impl RoCloseHandle {
    fn new(tx: &mpsc::Sender<WorkerCmd>) -> Self {
        Self(tx.downgrade())
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.0.upgrade().is_some()
    }

    pub(crate) fn upgrade(&self) -> Option<mpsc::Sender<WorkerCmd>> {
        self.0.upgrade()
    }
}

struct WorkerState {
    open_mode: SqliteOpenMode,
    in_tx: bool,
    tx_read_only: bool,
    rollback_sql: Option<String>,
    close_when_idle: bool,
}

/// Custom SQLite [`Driver`] enforcing single-writer / read-only pool modes and drain accounting.
#[derive(Debug)]
pub struct ShiroSqliteDriver {
    path: PathBuf,
    open_mode: SqliteOpenMode,
    cfg: SqliteDriverConfig,
    drain_barrier: Arc<ConnectionDrainBarrier>,
}

/// Custom SQLite [`Connection`] isolating blocking `rusqlite` work and enforcing read-only guards.
#[derive(Debug)]
pub struct ShiroSqliteConnection {
    cmd_tx: mpsc::Sender<WorkerCmd>,
}

impl ShiroSqliteDriver {
    /// Opens a single-writer SQLite driver (`max_connections == Some(1)`).
    pub fn open_read_write(
        path: &Path,
        cfg: SqliteDriverConfig,
        barrier: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        Ok(Self { path: path.to_path_buf(), open_mode: SqliteOpenMode::ReadWrite, cfg, drain_barrier: barrier })
    }

    /// Opens a read-only SQLite driver (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`).
    pub fn open_read_only(
        path: &Path,
        cfg: SqliteDriverConfig,
        barrier: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        Ok(Self { path: path.to_path_buf(), open_mode: SqliteOpenMode::ReadOnly, cfg, drain_barrier: barrier })
    }
}

impl Driver for ShiroSqliteDriver {
    fn url(&self) -> Cow<'_, str> {
        Cow::Owned(format!("sqlite://{}", self.path.display()))
    }

    fn capability(&self) -> &'static Capability {
        &Capability::SQLITE
    }

    fn max_connections(&self) -> Option<usize> {
        match self.open_mode {
            SqliteOpenMode::ReadWrite => Some(1),
            SqliteOpenMode::ReadOnly => Some(self.cfg.read_pool_max_connections.get()),
        }
    }

    fn connect<'life0, 'life1, 'fut>(
        &'life0 self,
        cx: &'life1 ConnectContext,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<Box<dyn Connection>>> + Send + 'fut>>
    where
        'life0: 'fut, 'life1: 'fut, Self: 'fut,
    {
        let _cx = cx;
        Box::pin(async move {
            let (path, open_mode, cfg) = (self.path.clone(), self.open_mode, self.cfg);
            let (cmd_tx, cmd_rx) = mpsc::channel(WORKER_CHANNEL_CAPACITY);
            let ro_close_handle =
                (open_mode == SqliteOpenMode::ReadOnly).then(|| RoCloseHandle::new(&cmd_tx));
            let Some(guard) = self.drain_barrier.acquire_for_mode(ro_close_handle) else {
                return Err(channel_closed_error());
            };
            tracing::trace!(path = %path.display(), mode = ?open_mode, "spawning dedicated SQLite worker");
            let (init_tx, init_rx) = oneshot::channel();
            let name = match open_mode {
                SqliteOpenMode::ReadWrite => "shiro-sqlite-rw",
                SqliteOpenMode::ReadOnly => "shiro-sqlite-ro",
            };
            std::thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || run_sqlite_worker(path, open_mode, cfg, guard, init_tx, cmd_rx))
                .map_err(toasty_core::Error::driver_operation_failed)?;
            init_rx.await.map_err(|_| channel_closed_error())??;
            Ok(Box::new(ShiroSqliteConnection { cmd_tx }) as Box<dyn Connection>)
        })
    }

    fn reset_db<'life0, 'fut>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<()>> + Send + 'fut>>
    where
        'life0: 'fut, Self: 'fut,
    {
        Box::pin(future::ready(Err(unsupported_tier2_migrations())))
    }
}

impl Connection for ShiroSqliteConnection {
    fn is_valid(&self) -> bool {
        !self.cmd_tx.is_closed()
    }

    fn exec<'life0, 'life1, 'fut>(
        &'life0 mut self,
        schema: &'life1 Arc<Schema>,
        plan: Operation,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<ExecResponse>> + Send + 'fut>>
    where
        'life0: 'fut, 'life1: 'fut, Self: 'fut,
    {
        Box::pin(async move {
            let (reply, reply_rx) = oneshot::channel();
            self.cmd_tx
                .send(WorkerCmd::Exec { schema: Arc::clone(schema), op: Box::new(plan), reply })
                .await
                .map_err(|_| channel_closed_error())?;
            reply_rx.await.map_err(|_| channel_closed_error())?
        })
    }

    fn ping<'life0, 'fut>(
        &'life0 mut self,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<()>> + Send + 'fut>>
    where
        'life0: 'fut, Self: 'fut,
    {
        Box::pin(async move {
            let (reply, reply_rx) = oneshot::channel();
            self.cmd_tx.send(WorkerCmd::Ping { reply }).await.map_err(|_| channel_closed_error())?;
            reply_rx.await.map_err(|_| channel_closed_error())?
        })
    }

    fn push_schema<'life0, 'life1, 'fut>(
        &'life0 mut self,
        schema: &'life1 Schema,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<()>> + Send + 'fut>>
    where
        'life0: 'fut, 'life1: 'fut, Self: 'fut,
    {
        let _schema = schema;
        Box::pin(future::ready(Err(unsupported_tier2_migrations())))
    }

    fn applied_migrations<'life0, 'fut>(
        &'life0 mut self,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<Vec<AppliedMigration>>> + Send + 'fut>>
    where
        'life0: 'fut, Self: 'fut,
    {
        Box::pin(future::ready(Err(unsupported_tier2_migrations())))
    }

    fn apply_migration<'life0, 'life1, 'life2, 'fut>(
        &'life0 mut self,
        id: u64,
        name: &'life1 str,
        migration: &'life2 Migration,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<()>> + Send + 'fut>>
    where
        'life0: 'fut, 'life1: 'fut, 'life2: 'fut, Self: 'fut,
    {
        let (_id, _name, _migration) = (id, name, migration);
        Box::pin(future::ready(Err(unsupported_tier2_migrations())))
    }
}

fn unsupported_tier2_migrations() -> toasty_core::Error {
    toasty_core::Error::unsupported_feature("managed by Tier 2 SQL migrations")
}

fn channel_closed_error() -> toasty_core::Error {
    toasty_core::Error::connection_lost(DbError::DriverChannelClosed)
}

fn send_reply<T>(tx: oneshot::Sender<T>, val: T, ctx: &'static str) {
    if tx.send(val).is_err() {
        tracing::trace!(context = ctx, "SQLite caller dropped before receiving reply");
    }
}

fn map_sqlite_error(err: rusqlite::Error) -> toasty_core::Error {
    const SQLITE_READONLY_PRIMARY: i32 = 8;
    let is_readonly = err.sqlite_error_code() == Some(rusqlite::ErrorCode::ReadOnly)
        || err.sqlite_error().is_some_and(|e| (e.extended_code & 0xff) == SQLITE_READONLY_PRIMARY);
    if is_readonly {
        toasty_core::Error::read_only_transaction(err.to_string())
    } else {
        toasty_core::Error::driver_operation_failed(err)
    }
}

fn open_worker_connection(path: &Path, open_mode: SqliteOpenMode, cfg: SqliteDriverConfig) -> toasty_core::Result<rusqlite::Connection> {
    let (flags, pragma_sql) = match open_mode {
        SqliteOpenMode::ReadWrite => (
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            crate::migrations::PRAGMA_CONN_READ_WRITE_SQL,
        ),
        SqliteOpenMode::ReadOnly => (
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            crate::migrations::PRAGMA_CONN_READ_ONLY_SQL,
        ),
    };
    let conn = rusqlite::Connection::open_with_flags(path, flags).map_err(map_sqlite_error)?;
    conn.busy_timeout(cfg.busy_timeout.get()).map_err(map_sqlite_error)?;
    conn.execute_batch(pragma_sql).map_err(map_sqlite_error)?;
    Ok(conn)
}

fn rollback_if_active(conn: &rusqlite::Connection, rollback_sql: Option<&str>) {
    if !conn.is_autocommit()
        && let Err(rb_err) = conn.execute_batch(rollback_sql.unwrap_or("ROLLBACK;"))
    {
        tracing::warn!(error = %rb_err, "SQLite rollback cleanup failed");
    }
}

fn sync_tx_state(conn: &rusqlite::Connection, state: &mut WorkerState) {
    state.in_tx = !conn.is_autocommit();
    if !state.in_tx {
        state.tx_read_only = false;
    }
}

fn strip_leading_sql_comments(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(rest) = sql.strip_prefix("--") {
            sql = rest.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(rest) = sql.strip_prefix("/*") {
            sql = rest.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            return sql;
        }
    }
}

fn is_mutating_pragma_sql(sql: &str) -> bool {
    let trimmed = strip_leading_sql_comments(sql);
    let Some(prefix) = trimmed.get(..6) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("pragma") {
        return false;
    }
    let rest = trimmed.get(6..).unwrap_or("");
    let starts_delimiter = rest
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_whitespace() || ch == '.');
    starts_delimiter && rest.contains('=')
}

fn is_write_operation(conn: &rusqlite::Connection, op: &Operation) -> toasty_core::Result<bool> {
    match op {
        Operation::Insert(_) => Ok(true),
        Operation::QuerySql(q) => Ok(!matches!(q.stmt, stmt::Statement::Query(_))),
        Operation::RawSql(raw) => {
            if is_mutating_pragma_sql(&raw.sql) {
                return Ok(true);
            }
            Ok(!conn.prepare(&raw.sql).map_err(map_sqlite_error)?.readonly())
        }
        _ => Ok(false),
    }
}

fn exec_transaction(conn: &rusqlite::Connection, state: &mut WorkerState, schema: &Schema, tx_op: Transaction) -> toasty_core::Result<ExecResponse> {
    match tx_op {
        Transaction::Start { read_only, mode, .. } => {
            if state.open_mode == SqliteOpenMode::ReadOnly && !read_only {
                return Err(toasty_core::Error::read_only_transaction("read-only SQLite driver rejects non-read-only transaction"));
            }
            if read_only && matches!(mode, TransactionMode::Immediate | TransactionMode::Exclusive) {
                return Err(toasty_core::Error::read_only_transaction("read-only transaction rejects write lock mode"));
            }
            if !read_only && matches!(mode, TransactionMode::Deferred) {
                return Err(toasty_core::Error::unsupported_feature("write transactions on ShiroSqliteDriver require Immediate mode"));
            }
            if !conn.is_autocommit() {
                rollback_if_active(conn, state.rollback_sql.as_deref());
                sync_tx_state(conn, state);
            }
            let is_write_tx = state.open_mode == SqliteOpenMode::ReadWrite && !read_only;
            let sql = if is_write_tx {
                toasty_sql::Serializer::sqlite_with_default_begin(&schema.db, "BEGIN IMMEDIATE").serialize_transaction(&tx_op)
            } else {
                toasty_sql::Serializer::sqlite(&schema.db).serialize_transaction(&tx_op)
            };
            conn.execute_batch(&sql).map_err(map_sqlite_error)?;
            if is_write_tx && let Err(err) = conn.execute_batch(crate::migrations::PRAGMA_TX_DEFER_FOREIGN_KEYS_SQL) {
                rollback_if_active(conn, state.rollback_sql.as_deref());
                sync_tx_state(conn, state);
                return Err(map_sqlite_error(err));
            }
            state.in_tx = !conn.is_autocommit();
            state.tx_read_only = state.in_tx && read_only;
            Ok(ExecResponse::count(0))
        }
        Transaction::Commit => {
            let sql = toasty_sql::Serializer::sqlite(&schema.db).serialize_transaction(&tx_op);
            let res = conn.execute_batch(&sql);
            if res.is_err() {
                rollback_if_active(conn, state.rollback_sql.as_deref());
            }
            sync_tx_state(conn, state);
            res.map(|()| ExecResponse::count(0)).map_err(map_sqlite_error)
        }
        Transaction::Rollback => {
            let res = if conn.is_autocommit() {
                Ok(())
            } else {
                let sql = toasty_sql::Serializer::sqlite(&schema.db).serialize_transaction(&tx_op);
                conn.execute_batch(&sql).map_err(map_sqlite_error)
            };
            sync_tx_state(conn, state);
            res.map(|()| ExecResponse::count(0))
        }
        Transaction::Savepoint(_) | Transaction::ReleaseSavepoint(_) | Transaction::RollbackToSavepoint(_) => {
            if conn.is_autocommit() {
                return Err(toasty_core::Error::driver_operation_failed(
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "savepoint operations require an active transaction",
                    ),
                ));
            }
            let sql = toasty_sql::Serializer::sqlite(&schema.db).serialize_transaction(&tx_op);
            let res = conn.execute_batch(&sql).map_err(map_sqlite_error);
            sync_tx_state(conn, state);
            res.map(|()| ExecResponse::count(0))
        }
    }
}

fn exec_on_worker(conn: &rusqlite::Connection, state: &mut WorkerState, schema: &Schema, op: Operation) -> toasty_core::Result<ExecResponse> {
    if state.rollback_sql.is_none() {
        state.rollback_sql = Some(toasty_sql::Serializer::sqlite(&schema.db).serialize_transaction(&Transaction::Rollback));
    }
    match op {
        Operation::Transaction(tx_op) => exec_transaction(conn, state, schema, tx_op),
        other => {
            let effective_ro = state.open_mode == SqliteOpenMode::ReadOnly || state.tx_read_only;
            if effective_ro && is_write_operation(conn, &other)? {
                return Err(toasty_core::Error::read_only_transaction("read-only connection rejects write operation"));
            }
            let res = crate::driver_codec::exec_data_operation(conn, schema, other);
            sync_tx_state(conn, state);
            res
        }
    }
}

fn run_sqlite_worker(
    path: PathBuf,
    open_mode: SqliteOpenMode,
    cfg: SqliteDriverConfig,
    guard: ConnectionDrainGuard,
    init_tx: oneshot::Sender<toasty_core::Result<()>>,
    mut cmd_rx: mpsc::Receiver<WorkerCmd>,
) {
    let conn = match open_worker_connection(&path, open_mode, cfg) {
        Ok(conn) => conn,
        Err(err) => {
            drop(guard);
            send_reply(init_tx, Err(err), "connect_error");
            return;
        }
    };
    if init_tx.send(Ok(())).is_err() {
        drop(conn);
        drop(guard);
        return;
    }

    let mut state = WorkerState {
        open_mode,
        in_tx: false,
        tx_read_only: false,
        rollback_sql: None,
        close_when_idle: false,
    };
    while let Some(cmd) = cmd_rx.blocking_recv() {
        match cmd {
            WorkerCmd::Exec { schema, op, reply } => {
                send_reply(reply, exec_on_worker(&conn, &mut state, &schema, *op), "exec");
                if state.close_when_idle
                    && !state.in_tx
                    && conn.is_autocommit()
                    && cmd_rx.is_empty()
                {
                    break;
                }
            }
            WorkerCmd::Ping { reply } => {
                if !state.in_tx && !conn.is_autocommit() {
                    rollback_if_active(&conn, state.rollback_sql.as_deref());
                    sync_tx_state(&conn, &mut state);
                }
                if state.close_when_idle && !state.in_tx && conn.is_autocommit() {
                    send_reply(reply, Err(channel_closed_error()), "ping_closing");
                    break;
                }
                send_reply(
                    reply,
                    conn.is_readonly(rusqlite::MAIN_DB).map_err(map_sqlite_error).map(|_ro| ()),
                    "ping",
                );
            }
            WorkerCmd::CloseWhenIdle => {
                state.close_when_idle = true;
                if !state.in_tx && conn.is_autocommit() && cmd_rx.is_empty() {
                    break;
                }
            }
        }
    }

    if state.in_tx || !conn.is_autocommit() {
        rollback_if_active(&conn, state.rollback_sql.as_deref());
    }
    drop(conn);
    drop(guard);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_and_connection_implement_toasty_traits() {
        fn assert_driver<T: Driver + Send + Sync + std::fmt::Debug>() {}
        fn assert_connection<T: Connection + Send + std::fmt::Debug>() {}
        assert_driver::<ShiroSqliteDriver>();
        assert_connection::<ShiroSqliteConnection>();
    }

    #[tokio::test]
    async fn driver_url_ping_unsupported_migrations_and_drop_cleanup() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("driver_unit.db");
        let cfg = SqliteDriverConfig {
            busy_timeout: shiro_protocol::NonZeroDuration::try_new(std::time::Duration::from_secs(1))?,
            read_pool_max_connections: std::num::NonZeroUsize::new(2).ok_or("nonzero")?,
        };
        crate::migrations::apply_tier2_migrations(&db_path, crate::migrations::SchemaKind::Client, cfg).await?;
        let barrier = ConnectionDrainBarrier::new();
        let driver = ShiroSqliteDriver::open_read_write(&db_path, cfg, Arc::clone(&barrier))?;
        assert_eq!(driver.url().as_ref(), format!("sqlite://{}", db_path.display()));
        assert!(driver.reset_db().await.is_err_and(|e| e.is_unsupported_feature()));
        let mut db = toasty::Db::builder().models(toasty::models!(crate::work_models::BookGroupRecord)).pool_pre_ping(true).build(driver).await?;
        assert!(db.push_schema().await.is_err_and(|e| e.is_unsupported_feature()));
        let tx = db.transaction_builder().mode(TransactionMode::Immediate).begin().await?;
        drop(tx);
        drop(db);
        barrier.wait_zero().await;
        let driver2 = ShiroSqliteDriver::open_read_write(&db_path, cfg, Arc::clone(&barrier))?;
        let mut db2 = toasty::Db::builder().models(toasty::models!(crate::work_models::BookGroupRecord)).pool_pre_ping(true).build(driver2).await?;
        db2.transaction_builder().mode(TransactionMode::Immediate).begin().await?.commit().await?;
        drop(db2);
        barrier.wait_zero().await;
        Ok(())
    }

    #[tokio::test]
    async fn readonly_guard_deferred_write_reject_and_active_ro_tx_survives_drain() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("driver_r1.db");
        let cfg = SqliteDriverConfig {
            busy_timeout: shiro_protocol::NonZeroDuration::try_new(std::time::Duration::from_secs(1))?,
            read_pool_max_connections: std::num::NonZeroUsize::new(2).ok_or("nonzero")?,
        };
        crate::migrations::apply_tier2_migrations(&db_path, crate::migrations::SchemaKind::Client, cfg).await?;
        let barrier = ConnectionDrainBarrier::new();
        let rw_driver = ShiroSqliteDriver::open_read_write(&db_path, cfg, Arc::clone(&barrier))?;
        let ro_driver = ShiroSqliteDriver::open_read_only(&db_path, cfg, Arc::clone(&barrier))?;
        let mut rw_db = toasty::Db::builder()
            .models(toasty::models!(crate::work_models::BookGroupRecord))
            .build(rw_driver)
            .await?;
        let mut ro_db = toasty::Db::builder()
            .models(toasty::models!(crate::work_models::BookGroupRecord))
            .pool_pre_ping(true)
            .build(ro_driver)
            .await?;

        // 1. Deferred write tx rejected on ReadWrite
        assert!(rw_db.transaction_builder().mode(TransactionMode::Deferred).begin().await.is_err());

        // 2. Autocommit ReadOnly rejects mutating PRAGMA query_only = OFF
        assert!(is_mutating_pragma_sql("  -- c\nPRAGMA query_only = OFF;"));
        assert!(!is_mutating_pragma_sql("PRAGMA query_only;"));

        // 3. Active ReadOnly transaction survives DrainedSqlitePath::wait_drained until commit
        let mut ro_tx = ro_db.transaction_builder().read_only(true).begin().await?;
        drop(rw_db);
        let mut drain_task = tokio::spawn(crate::DrainedSqlitePath::wait_drained(
            db_path.clone(),
            Arc::clone(&barrier),
        ));
        assert!(tokio::time::timeout(std::time::Duration::from_millis(40), &mut drain_task).await.is_err());
        let rows = crate::work_models::BookGroupRecord::all().exec(&mut ro_tx).await?;
        assert!(rows.is_empty());
        ro_tx.commit().await?;
        let drained = tokio::time::timeout(std::time::Duration::from_secs(2), drain_task).await??;
        assert_eq!(drained.as_path(), db_path.as_path());
        drop(ro_db);
        Ok(())
    }
}
