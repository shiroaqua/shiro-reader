//! Connection drain barrier and WAL truncate checkpoint typestate primitives.
//!
//! Enforces `Rule G-10(3)` and `VETO-2.6`: `run_wal_checkpoint` accepts only a
//! [`DrainedSqlitePath`] token constructed via [`DrainedSqlitePath::wait_drained`].

use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicUsize},
};

use shiro_protocol::NonZeroDuration;
use tokio::sync::Notify;

use crate::DbError;

/// Runtime configuration for opening [`crate::ShiroSqliteDriver`] instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteDriverConfig {
    pub busy_timeout: NonZeroDuration,
    pub read_pool_max_connections: NonZeroUsize,
}

/// Tracks active physical SQLite connections and wakes waiters when the count reaches zero.
#[derive(Debug)]
pub struct ConnectionDrainBarrier {
    active_connections: AtomicUsize,
    drained_notify: Notify,
}

impl ConnectionDrainBarrier {
    /// Creates a new barrier with zero active connections.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            active_connections: AtomicUsize::new(0),
            drained_notify: Notify::new(),
        })
    }

    /// Returns the number of currently active physical connections.
    pub fn active_count(&self) -> usize {
        let _ = (&self.active_connections, &self.drained_notify);
        todo!()
    }

    /// Waits asynchronously until all tracked physical connections have been dropped.
    pub async fn wait_zero(&self) {
        let _ = (&self.active_connections, &self.drained_notify);
        todo!()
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
        let _ = (path, barrier);
        todo!()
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
    let _ = drained.as_path();
    todo!()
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
}
