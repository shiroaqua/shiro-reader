use std::{fs, io::Read, path::Path};

use anyhow::{Context, bail};
use toasty::{Db, sql};
use toasty_driver_sqlite::Sqlite;

use super::models::{
    BookBookmarkRecord, BookGroupRecord, BookMetadataRecord, BookRecord, BookSpanRecord,
    BookSpanSectionRecord, BookTagRecord, TagDefinitionRecord,
};

#[cfg(feature = "identity")]
use super::models::{AuthAccessTokenRecord, AuthSessionRecord, UserRecord};

const SQLITE_HEADER_MAGIC: &[u8; 16] = b"SQLite format 3\0";

/// Validates that an existing SQLite database path is a readable, well-formed SQLite file.
///
/// Rejects directories and non-SQLite files up front so startup never silently overwrites
/// or masks corrupted data.
fn validate_existing_sqlite_path(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return Ok(());
    }

    let metadata = fs::metadata(path)
        .with_context(|| format!("cannot inspect database path {}", path.display()))?;
    if !metadata.is_file() {
        bail!("database path is not a regular file: {}", path.display());
    }
    if metadata.len() == 0 {
        return Ok(());
    }

    let mut file = fs::File::open(path)
        .with_context(|| format!("cannot open database file {}", path.display()))?;
    let mut header = [0u8; 16];
    if file.read_exact(&mut header).is_err() || &header != SQLITE_HEADER_MAGIC {
        bail!(
            "database file is corrupted or not a valid SQLite 3 database: {}",
            path.display()
        );
    }

    Ok(())
}

#[cfg(feature = "identity")]
pub async fn connect_identity(path: &Path) -> anyhow::Result<Db> {
    validate_existing_sqlite_path(path)?;

    // SQLite pragmas (busy_timeout, foreign_keys) are connection-local; apply them directly
    // on this single-connection Toasty pool so every query inherits them.
    let mut db = Db::builder()
        .models(toasty::models!(
            UserRecord,
            AuthSessionRecord,
            AuthAccessTokenRecord
        ))
        .max_pool_size(1)
        .build(Sqlite::open(path))
        .await
        .with_context(|| format!("failed to open identity database {}", path.display()))?;
    exec_pragma_queries(
        &mut db,
        &[include_str!("../../../migrations/identity/00_sqlite_pragmas.sql")],
    )
    .await?;
    migrate(
        &mut db,
        &[
            include_str!("../../../migrations/identity/01_create_users.sql"),
            include_str!("../../../migrations/identity/02_create_auth_sessions.sql"),
        ],
    )
    .await?;
    Ok(db)
}

pub async fn connect_library(path: &Path) -> anyhow::Result<Db> {
    validate_existing_sqlite_path(path)?;

    // Keep the library on the single pooled connection where busy_timeout, WAL, and foreign_keys
    // are configured directly.
    let mut db = Db::builder()
        .models(toasty::models!(
            BookGroupRecord,
            BookRecord,
            BookMetadataRecord,
            TagDefinitionRecord,
            BookTagRecord,
            BookBookmarkRecord,
            BookSpanRecord,
            BookSpanSectionRecord
        ))
        .max_pool_size(1)
        .build(Sqlite::open(path))
        .await
        .with_context(|| format!("failed to open library database {}", path.display()))?;
    exec_pragma_queries(
        &mut db,
        &[include_str!("../../../migrations/library/00_sqlite_wal.sql")],
    )
    .await?;
    migrate(
        &mut db,
        &[
            include_str!("../../../migrations/library/01_create_groups.sql"),
            include_str!("../../../migrations/library/02_create_books.sql"),
            include_str!("../../../migrations/library/03_create_tags.sql"),
            include_str!("../../../migrations/library/04_create_book_metadata.sql"),
            include_str!("../../../migrations/library/05_create_book_bookmarks.sql"),
            include_str!("../../../migrations/library/06_create_book_spans.sql"),
        ],
    )
    .await?;
    Ok(db)
}

async fn exec_pragma_queries(db: &mut Db, files: &[&str]) -> anyhow::Result<()> {
    for file in files {
        for statement in file.split("-- #[toasty::breakpoint]") {
            let statement = statement.trim();
            if !statement.is_empty() {
                sql::query(statement).exec(db).await?;
            }
        }
    }
    Ok(())
}

/// Flushes and truncates the SQLite WAL file into the main database file before closing.
///
/// Keeps the library directory self-consistent for clean shutdown and future offline copies.
pub async fn checkpoint_library_wal(path: &Path) -> anyhow::Result<()> {
    let db_path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let conn = rusqlite::Connection::open(&db_path)
            .with_context(|| format!("failed to open sqlite database {}", db_path.display()))?;
        conn.execute_batch(include_str!("../../../migrations/library/wal_checkpoint.sql"))
            .with_context(|| format!("failed to checkpoint WAL for {}", db_path.display()))?;
        Ok(())
    })
    .await
    .context("SQLite WAL checkpoint task panicked")?
}

async fn migrate(db: &mut Db, files: &[&str]) -> anyhow::Result<()> {
    // Each breakpoint separates complete SQLite statements.
    for file in files {
        for statement in file.split("-- #[toasty::breakpoint]") {
            let statement = statement.trim();
            if !statement.is_empty() {
                sql::statement(statement).exec(db).await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn validate_existing_sqlite_path_accepts_zero_byte_and_rejects_truncated_or_directory() {
        let dir = tempfile::tempdir().unwrap();

        // Missing file is accepted.
        let missing = dir.path().join("missing.db");
        validate_existing_sqlite_path(&missing).unwrap();

        // 0-byte pre-existing file is accepted and can be migrated by connect_library.
        let zero_byte = dir.path().join("empty.db");
        fs::write(&zero_byte, b"").unwrap();
        validate_existing_sqlite_path(&zero_byte).unwrap();
        let db = connect_library(&zero_byte).await.unwrap();
        drop(db);
        validate_existing_sqlite_path(&zero_byte).unwrap();

        // <16-byte truncated headers (1 byte and 15 bytes) are rejected.
        let truncated_short = dir.path().join("truncated_short.db");
        fs::write(&truncated_short, b"S").unwrap();
        let err_short = validate_existing_sqlite_path(&truncated_short)
            .unwrap_err()
            .to_string();
        assert!(err_short.contains("corrupted or not a valid SQLite 3 database"));

        let truncated_15 = dir.path().join("truncated_15.db");
        fs::write(&truncated_15, &SQLITE_HEADER_MAGIC[..15]).unwrap();
        let err_15 = connect_library(&truncated_15)
            .await
            .unwrap_err()
            .to_string();
        assert!(err_15.contains("corrupted or not a valid SQLite 3 database"));

        // Directory colliding with the database path is rejected without overwriting it.
        let dir_collision = dir.path().join("library.db");
        fs::create_dir(&dir_collision).unwrap();
        let err_dir = connect_library(&dir_collision)
            .await
            .unwrap_err()
            .to_string();
        assert!(err_dir.contains("database path is not a regular file"));
        assert!(dir_collision.is_dir());
    }
}
