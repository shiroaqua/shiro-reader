//! Embedded Tier 2 SQL lifecycle scripts and migration runner skeleton.

use std::path::Path;

use crate::{DbError, SqliteDriverConfig};

/// Identifies which SQLite database schema a Tier 2 migration targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaKind {
    Client,
    ServerProjection,
    ServerIdentity,
}

pub const PRAGMA_CONN_READ_WRITE_SQL: &str =
    include_str!("../sql/pragmas/00_conn_read_write.sql");
pub const PRAGMA_CONN_READ_ONLY_SQL: &str =
    include_str!("../sql/pragmas/00_conn_read_only.sql");
pub const PRAGMA_TX_DEFER_FOREIGN_KEYS_SQL: &str =
    include_str!("../sql/pragmas/01_tx_defer_foreign_keys.sql");
pub const MAINTENANCE_WAL_CHECKPOINT_SQL: &str =
    include_str!("../sql/maintenance/wal_checkpoint.sql");

pub const MIGRATION_CLIENT_0001_SQL: &str =
    include_str!("../sql/migrations/client_0001_initial.sql");
pub const MIGRATION_SERVER_PROJ_0001_SQL: &str =
    include_str!("../sql/migrations/server_proj_0001_initial.sql");
pub const MIGRATION_SERVER_IDENTITY_0001_SQL: &str =
    include_str!("../sql/migrations/server_identity_0001_initial.sql");

/// Static metadata and SQL text for a Tier 2 schema migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tier2MigrationSpec {
    pub name: &'static str,
    pub sql: &'static str,
}

/// Returns the initial Tier 2 migration specification for the given schema kind.
pub const fn initial_migration_for(kind: SchemaKind) -> Tier2MigrationSpec {
    match kind {
        SchemaKind::Client => Tier2MigrationSpec {
            name: "client_0001_initial",
            sql: MIGRATION_CLIENT_0001_SQL,
        },
        SchemaKind::ServerProjection => Tier2MigrationSpec {
            name: "server_proj_0001_initial",
            sql: MIGRATION_SERVER_PROJ_0001_SQL,
        },
        SchemaKind::ServerIdentity => Tier2MigrationSpec {
            name: "server_identity_0001_initial",
            sql: MIGRATION_SERVER_IDENTITY_0001_SQL,
        },
    }
}

/// Applies embedded Tier 2 SQL migrations for `kind` at `path`.
pub async fn apply_tier2_migrations(
    path: &Path,
    kind: SchemaKind,
    cfg: SqliteDriverConfig,
) -> Result<(), DbError> {
    let spec = initial_migration_for(kind);
    let path_buf = path.to_path_buf();
    tokio::task::spawn_blocking(move || apply_tier2_migrations_blocking(&path_buf, spec, cfg))
        .await
        .map_err(|err| DbError::MigrationFailed {
            name: spec.name,
            reason: format!("migration worker task failed: {err}"),
        })?
}

fn apply_tier2_migrations_blocking(
    path: &Path,
    spec: Tier2MigrationSpec,
    cfg: SqliteDriverConfig,
) -> Result<(), DbError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|err| DbError::MigrationFailed {
            name: spec.name,
            reason: err.to_string(),
        })?;
    }
    let mut conn = rusqlite::Connection::open(path)?;
    conn.busy_timeout(cfg.busy_timeout.get())?;
    conn.execute_batch(PRAGMA_CONN_READ_WRITE_SQL)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|err| DbError::MigrationFailed {
            name: spec.name,
            reason: err.to_string(),
        })?;
    if let Err(err) = tx.execute_batch(spec.sql) {
        let reason = err.to_string();
        if let Err(rb_err) = tx.rollback() {
            return Err(DbError::MigrationFailed {
                name: spec.name,
                reason: format!("{reason}; rollback failed: {rb_err}"),
            });
        }
        return Err(DbError::MigrationFailed {
            name: spec.name,
            reason,
        });
    }
    tx.commit().map_err(|err| DbError::MigrationFailed {
        name: spec.name,
        reason: err.to_string(),
    })?;
    drop(conn);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_seven_tier2_sql_scripts_are_embedded_and_mapped() {
        for script in [
            PRAGMA_CONN_READ_WRITE_SQL,
            PRAGMA_CONN_READ_ONLY_SQL,
            PRAGMA_TX_DEFER_FOREIGN_KEYS_SQL,
            MAINTENANCE_WAL_CHECKPOINT_SQL,
            MIGRATION_CLIENT_0001_SQL,
            MIGRATION_SERVER_PROJ_0001_SQL,
            MIGRATION_SERVER_IDENTITY_0001_SQL,
        ] {
            assert!(!script.trim().is_empty());
        }

        assert_eq!(
            initial_migration_for(SchemaKind::Client),
            Tier2MigrationSpec {
                name: "client_0001_initial",
                sql: MIGRATION_CLIENT_0001_SQL,
            }
        );
        assert_eq!(
            initial_migration_for(SchemaKind::ServerProjection),
            Tier2MigrationSpec {
                name: "server_proj_0001_initial",
                sql: MIGRATION_SERVER_PROJ_0001_SQL,
            }
        );
        assert_eq!(
            initial_migration_for(SchemaKind::ServerIdentity),
            Tier2MigrationSpec {
                name: "server_identity_0001_initial",
                sql: MIGRATION_SERVER_IDENTITY_0001_SQL,
            }
        );
    }

    #[tokio::test]
    async fn apply_tier2_migrations_creates_parent_and_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = SqliteDriverConfig {
            busy_timeout: shiro_protocol::NonZeroDuration::try_new(std::time::Duration::from_secs(
                2,
            ))
            .expect("non-zero duration"),
            read_pool_max_connections: std::num::NonZeroUsize::new(2).expect("non-zero pool"),
        };

        for (sub, kind) in [
            ("client/client.db", SchemaKind::Client),
            ("proj/library.db", SchemaKind::ServerProjection),
            ("ident/identity.db", SchemaKind::ServerIdentity),
        ] {
            let db_path = dir.path().join("nested").join(sub);
            apply_tier2_migrations(&db_path, kind, cfg).await.expect("first migration");
            apply_tier2_migrations(&db_path, kind, cfg).await.expect("idempotent re-run");
            let bytes = std::fs::read(&db_path).expect("read db file");
            assert_eq!(bytes.get(18..20), Some(&[2, 2][..]), "WAL journal_mode header expected");
        }
    }

    #[tokio::test]
    async fn apply_tier2_migrations_maps_parent_creation_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let blocker = dir.path().join("not_a_dir");
        std::fs::write(&blocker, b"x").expect("write blocker");
        let cfg = SqliteDriverConfig {
            busy_timeout: shiro_protocol::NonZeroDuration::try_new(std::time::Duration::from_secs(
                1,
            ))
            .expect("non-zero duration"),
            read_pool_max_connections: std::num::NonZeroUsize::new(1).expect("non-zero pool"),
        };

        let res = apply_tier2_migrations(&blocker.join("client.db"), SchemaKind::Client, cfg).await;
        assert!(matches!(
            res,
            Err(DbError::MigrationFailed {
                name: "client_0001_initial",
                ..
            })
        ));
    }
}
