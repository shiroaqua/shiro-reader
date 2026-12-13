//! Custom SQLite driver and connection skeleton for `toasty-core 0.12.0`.
//!
//! Hand-desugared without `async-trait` per `VETO-4.4` and `workspace_contracts.md §4.7`.
//! This is the sole approved dynamic-async driver boundary in the L0..=L5 shared crates.

use std::{
    borrow::Cow,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use toasty_core::{
    Schema,
    driver::{Capability, ConnectContext, Connection, Driver, ExecResponse, operation::Operation},
    schema::db::{AppliedMigration, Migration},
};

use crate::{ConnectionDrainBarrier, DbError, SqliteDriverConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SqliteOpenMode {
    ReadWrite,
    ReadOnly,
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
    read_only: bool,
    tx_read_only: bool,
    drain_barrier: Arc<ConnectionDrainBarrier>,
}

impl ShiroSqliteDriver {
    /// Opens a single-writer SQLite driver (`max_connections == Some(1)`).
    pub fn open_read_write(
        path: &Path,
        cfg: SqliteDriverConfig,
        barrier: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        let _ = (path, cfg, barrier, SqliteOpenMode::ReadWrite);
        todo!()
    }

    /// Opens a read-only SQLite driver (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`).
    pub fn open_read_only(
        path: &Path,
        cfg: SqliteDriverConfig,
        barrier: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        let _ = (path, cfg, barrier, SqliteOpenMode::ReadOnly);
        todo!()
    }
}

impl Driver for ShiroSqliteDriver {
    fn url(&self) -> Cow<'_, str> {
        tracing::trace!("driver url skeleton invoked");
        let _ = (
            &self.path,
            self.open_mode,
            self.cfg,
            &self.drain_barrier,
            toasty_sql::Serializer::sqlite,
        );
        todo!()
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
        Box::pin(async move { let _ = cx; todo!() })
    }

    fn reset_db<'life0, 'fut>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<()>> + Send + 'fut>>
    where
        'life0: 'fut, Self: 'fut,
    {
        Box::pin(async move { todo!() })
    }
}

impl Connection for ShiroSqliteConnection {
    fn is_valid(&self) -> bool {
        let _ = (self.read_only, self.tx_read_only, &self.drain_barrier);
        todo!()
    }

    fn exec<'life0, 'life1, 'fut>(
        &'life0 mut self,
        schema: &'life1 Arc<Schema>,
        plan: Operation,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<ExecResponse>> + Send + 'fut>>
    where
        'life0: 'fut, 'life1: 'fut, Self: 'fut,
    {
        Box::pin(async move { let _ = (schema, plan); todo!() })
    }

    fn ping<'life0, 'fut>(
        &'life0 mut self,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<()>> + Send + 'fut>>
    where
        'life0: 'fut, Self: 'fut,
    {
        Box::pin(async move { todo!() })
    }

    fn push_schema<'life0, 'life1, 'fut>(
        &'life0 mut self,
        schema: &'life1 Schema,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<()>> + Send + 'fut>>
    where
        'life0: 'fut, 'life1: 'fut, Self: 'fut,
    {
        Box::pin(async move { let _ = schema; todo!() })
    }

    fn applied_migrations<'life0, 'fut>(
        &'life0 mut self,
    ) -> Pin<Box<dyn Future<Output = toasty_core::Result<Vec<AppliedMigration>>> + Send + 'fut>>
    where
        'life0: 'fut, Self: 'fut,
    {
        Box::pin(async move { todo!() })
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
        Box::pin(async move { let _ = (id, name, migration); todo!() })
    }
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
}
