//! Connection drain barrier and WAL truncate checkpoint typestate primitives.
//!
//! Enforces `Rule G-10(3)` and `VETO-2.6`: `run_wal_checkpoint` accepts only a
//! [`DrainedSqlitePath`] token constructed via [`DrainedSqlitePath::wait_drained`].

use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use shiro_protocol::NonZeroDuration;
use tokio::sync::Notify;

use crate::{
    DbError,
    driver::{RoCloseHandle, WorkerCmd},
};

const WAL_CHECKPOINT_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Runtime configuration for opening [`crate::ShiroSqliteDriver`] instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteDriverConfig {
    pub busy_timeout: NonZeroDuration,
    pub read_pool_max_connections: NonZeroUsize,
}

#[derive(Debug, Default)]
struct DrainCloseState {
    closing: bool,
    ro_close_handles: Vec<RoCloseHandle>,
}

/// Tracks active physical SQLite connections and wakes waiters when the count reaches zero.
#[derive(Debug)]
pub struct ConnectionDrainBarrier {
    active_connections: AtomicUsize,
    drained_notify: Notify,
    close_state: Mutex<DrainCloseState>,
}

impl ConnectionDrainBarrier {
    /// Creates a new barrier with zero active connections.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            active_connections: AtomicUsize::new(0),
            drained_notify: Notify::new(),
            close_state: Mutex::new(DrainCloseState::default()),
        })
    }

    pub(crate) async fn signal_close_when_idle(&self) {
        let senders = {
            let mut state = self
                .close_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.closing = true;
            let handles = std::mem::take(&mut state.ro_close_handles);
            handles
                .into_iter()
                .filter_map(|handle| handle.upgrade())
                .collect::<Vec<_>>()
        };
        for tx in senders {
            if tx.send(WorkerCmd::CloseWhenIdle).await.is_err() {
                tracing::trace!("read-only SQLite worker exited before CloseWhenIdle");
            }
        }
    }

    /// Returns the number of currently active physical connections.
    pub fn active_count(&self) -> usize {
        self.active_connections.load(Ordering::Acquire)
    }

    /// Waits asynchronously until all tracked physical connections have been dropped.
    pub async fn wait_zero(&self) {
        if self.active_connections.load(Ordering::Acquire) == 0 {
            return;
        }
        loop {
            let notified = self.drained_notify.notified();
            tokio::pin!(notified);
            let notified_immediately = notified.as_mut().enable();
            if self.active_connections.load(Ordering::Acquire) == 0 {
                return;
            }
            if !notified_immediately {
                notified.await;
            }
        }
    }

    pub(crate) fn acquire_for_mode(
        self: &Arc<Self>,
        ro_close_handle: Option<RoCloseHandle>,
    ) -> Option<ConnectionDrainGuard> {
        let mut state = self
            .close_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.closing {
            return None;
        }
        self.active_connections.fetch_add(1, Ordering::AcqRel);
        if let Some(handle) = ro_close_handle {
            state.ro_close_handles.retain(RoCloseHandle::is_alive);
            state.ro_close_handles.push(handle);
        }
        Some(ConnectionDrainGuard {
            barrier: Arc::clone(self),
        })
    }
}

/// RAII guard tracking one live physical SQLite connection until its worker drops the handle.
#[derive(Debug)]
pub(crate) struct ConnectionDrainGuard {
    barrier: Arc<ConnectionDrainBarrier>,
}

impl Drop for ConnectionDrainGuard {
    fn drop(&mut self) {
        if self.barrier.active_connections.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.barrier.drained_notify.notify_waiters();
        }
    }
}

/// Typestate token proving all tracked write/read connections have drained before WAL truncation.
#[derive(Debug)]
pub struct DrainedSqlitePath {
    path: PathBuf,
}

impl DrainedSqlitePath {
    /// Awaits `barrier.wait_zero()` and issues a drained path token for `path`.
    pub async fn wait_drained(path: PathBuf, barrier: Arc<ConnectionDrainBarrier>) -> Self {
        barrier.signal_close_when_idle().await;
        barrier.wait_zero().await;
        Self { path }
    }

    /// Borrows the underlying SQLite database file path.
    pub fn as_path(&self) -> &Path {
        &self.path
    }
}

/// Result metrics returned by `PRAGMA wal_checkpoint(TRUNCATE)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalCheckpointReport {
    pub busy: i64,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
}

/// Rule G-10(3) + VETO-2.6: Executes Tier 2 `wal_checkpoint.sql` and verifies `busy == 0`.
pub async fn run_wal_checkpoint(drained: DrainedSqlitePath) -> Result<WalCheckpointReport, DbError> {
    tokio::task::spawn_blocking(move || run_wal_checkpoint_blocking(drained))
        .await
        .map_err(|_| DbError::DriverChannelClosed)?
}

fn run_wal_checkpoint_blocking(drained: DrainedSqlitePath) -> Result<WalCheckpointReport, DbError> {
    let conn = rusqlite::Connection::open(drained.as_path())?;
    conn.busy_timeout(WAL_CHECKPOINT_BUSY_TIMEOUT)?;
    let (busy, log_frames, checkpointed_frames): (i64, i64, i64) = conn.query_row(
        crate::migrations::MAINTENANCE_WAL_CHECKPOINT_SQL,
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    drop(conn);
    if busy != 0 {
        return Err(DbError::WalCheckpointBusy {
            busy,
            log_frames,
            checkpointed_frames,
        });
    }
    Ok(WalCheckpointReport {
        busy,
        log_frames,
        checkpointed_frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_types_satisfy_thread_safety_and_value_bounds() {
        fn assert_send_sync<T: Send + Sync>() {}
        fn assert_copy_eq<T: Copy + Eq>() {}
        assert_send_sync::<SqliteDriverConfig>();
        assert_copy_eq::<SqliteDriverConfig>();
        assert_send_sync::<ConnectionDrainBarrier>();
        assert_send_sync::<DrainedSqlitePath>();
        assert_send_sync::<WalCheckpointReport>();
        assert_copy_eq::<WalCheckpointReport>();
        let _barrier = ConnectionDrainBarrier::new();
        let report = WalCheckpointReport { busy: 0, log_frames: 12, checkpointed_frames: 12 };
        assert_eq!(report.busy, 0);
    }

    #[tokio::test]
    async fn barrier_wait_zero_and_wait_drained_wake_only_at_zero() {
        let barrier = ConnectionDrainBarrier::new();
        assert_eq!(barrier.active_count(), 0);
        barrier.wait_zero().await;

        barrier.active_connections.store(2, Ordering::Release);
        assert_eq!(barrier.active_count(), 2);

        let path = PathBuf::from("test-client.db");
        let mut wait_task = tokio::spawn({
            let b = Arc::clone(&barrier);
            async move { b.wait_zero().await }
        });
        let mut drained_task =
            tokio::spawn(DrainedSqlitePath::wait_drained(path.clone(), Arc::clone(&barrier)));

        assert!(tokio::time::timeout(Duration::from_millis(30), &mut wait_task).await.is_err());
        assert!(tokio::time::timeout(Duration::from_millis(30), &mut drained_task).await.is_err());

        barrier.active_connections.store(1, Ordering::Release);
        barrier.drained_notify.notify_waiters();
        assert!(tokio::time::timeout(Duration::from_millis(30), &mut wait_task).await.is_err());
        assert!(tokio::time::timeout(Duration::from_millis(30), &mut drained_task).await.is_err());

        barrier.active_connections.store(0, Ordering::Release);
        barrier.drained_notify.notify_waiters();

        tokio::time::timeout(Duration::from_secs(2), wait_task)
            .await
            .expect("wait_zero timeout")
            .expect("wait_zero join");
        let drained = tokio::time::timeout(Duration::from_secs(2), drained_task)
            .await
            .expect("wait_drained timeout")
            .expect("wait_drained join");
        assert_eq!(barrier.active_count(), 0);
        assert_eq!(drained.as_path(), path.as_path());
    }

    #[tokio::test]
    async fn run_wal_checkpoint_truncates_when_drained() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("client.db");
        let cfg = SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_secs(2))
                .expect("non-zero duration"),
            read_pool_max_connections: NonZeroUsize::new(1).expect("non-zero pool"),
        };
        crate::migrations::apply_tier2_migrations(&db_path, crate::migrations::SchemaKind::Client, cfg)
            .await
            .expect("migrate client");

        let barrier = ConnectionDrainBarrier::new();
        let drained = DrainedSqlitePath::wait_drained(db_path.clone(), barrier).await;
        let report = run_wal_checkpoint(drained).await.expect("checkpoint");
        assert_eq!(report.busy, 0);

        let wal_path = db_path.with_file_name("client.db-wal");
        if wal_path.exists() {
            assert_eq!(std::fs::metadata(&wal_path).expect("wal meta").len(), 0);
        }

        let mut ext = rusqlite::Connection::open(&db_path).expect("open ext");
        ext.execute_batch(crate::migrations::PRAGMA_CONN_READ_WRITE_SQL)
            .expect("ext pragmas");
        let tx = ext
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .expect("begin immediate");
        let drained_busy =
            DrainedSqlitePath::wait_drained(db_path.clone(), ConnectionDrainBarrier::new()).await;
        let busy_res = run_wal_checkpoint(drained_busy).await;
        assert!(
            matches!(busy_res, Err(DbError::WalCheckpointBusy { busy, .. }) if busy > 0),
            "expected WalCheckpointBusy under active external write lock, got {busy_res:?}"
        );
        drop(tx);
        drop(ext);

        let drained_after =
            DrainedSqlitePath::wait_drained(db_path, ConnectionDrainBarrier::new()).await;
        let report_after = run_wal_checkpoint(drained_after).await.expect("checkpoint after unlock");
        assert_eq!(report_after.busy, 0);
    }
}
