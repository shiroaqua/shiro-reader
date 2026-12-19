//! L4 pure Toasty relational foundation crate (`sqlite-models`).
//!
//! Provides:
//! - Persisted `#[derive(toasty::Embed)]` scalar wrappers (`Db*`) and structured errors.
//! - Declarative `define_library_table_family!` macro for the three library table families
//!   (`base_*`, `work_*`, `proj_*`) plus client/server meta and identity models.
//! - Custom `ShiroSqliteDriver` and `ShiroSqliteConnection` over `rusqlite`, with blocking
//!   isolation and strict read-only enforcement.
//! - Connection drain barrier (`ConnectionDrainBarrier`, `DrainedSqlitePath`),
//!   `run_wal_checkpoint`, and Tier 2 `.sql` lifecycle scripts / migration executor.
//!
//! Business database handles remain outside this crate (owned exclusively by L5 and L6).

pub mod client_meta_models;
pub mod drain;
pub mod driver;
pub(crate) mod driver_codec;
pub mod error;
pub mod families;
pub mod family_macro;
pub mod migrations;
pub mod scalars;
pub mod sentinel;
pub mod server_identity_models;
pub mod server_proj_meta_models;
pub mod views;

pub use drain::{
    ConnectionDrainBarrier, DrainedSqlitePath, SqliteDriverConfig, WalCheckpointReport,
    run_wal_checkpoint,
};
pub use driver::{ShiroSqliteConnection, ShiroSqliteDriver};
pub use error::{DbError, PersistedScalarError};
pub use families::{base_models, proj_models, work_models};
pub use family_macro::{DB_MAX_BIND_PARAMS, MAX_COLS_PER_MODEL, RELATIONAL_BATCH_CHUNK_SIZE};
pub use migrations::{
    SchemaKind, Tier2MigrationSpec, apply_tier2_migrations, initial_migration_for,
};
pub use scalars::{
    DbBookId, DbBookmarkId, DbCommandId, DbDeviceId, DbGroupId, DbServerId, DbSessionId, DbSpanId,
    DbTagId, DbUserId,
};
pub use sentinel::temp_sentinel_name;
pub use views::BookAuthorsView;
