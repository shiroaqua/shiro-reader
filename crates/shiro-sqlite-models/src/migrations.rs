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

/// Applies embedded Tier 2 SQL migrations for `kind` at `path` (Phase 2 skeleton).
pub async fn apply_tier2_migrations(
    path: &Path,
    kind: SchemaKind,
    cfg: SqliteDriverConfig,
) -> Result<(), DbError> {
    let _ = (path, kind, cfg);
    todo!()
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
}
