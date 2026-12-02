PRAGMA foreign_keys = ON;

-- #[toasty::breakpoint]
PRAGMA synchronous = NORMAL;

-- #[toasty::breakpoint]
CREATE TABLE IF NOT EXISTS books (
    id BLOB NOT NULL PRIMARY KEY,
    title TEXT NOT NULL,
    file_hash TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    archived_at TEXT
);

-- #[toasty::breakpoint]
CREATE UNIQUE INDEX IF NOT EXISTS idx_books_active_title
ON books(title)
WHERE archived_at IS NULL;
