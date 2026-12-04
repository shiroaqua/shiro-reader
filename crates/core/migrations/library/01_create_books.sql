PRAGMA foreign_keys = ON;

-- #[toasty::breakpoint]
PRAGMA synchronous = NORMAL;

-- #[toasty::breakpoint]
CREATE TABLE IF NOT EXISTS books (
    id BLOB NOT NULL PRIMARY KEY,
    title TEXT NOT NULL,
    file_hash TEXT NOT NULL,
    book_type TEXT NOT NULL CHECK (book_type IN ('EPUB', 'PDF')),
    file_size INTEGER NOT NULL CHECK (file_size >= 0),
    sync_state TEXT NOT NULL CHECK (sync_state IN ('local_only', 'cloud_synced')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    archived_at TEXT
);

-- #[toasty::breakpoint]
CREATE UNIQUE INDEX IF NOT EXISTS idx_books_active_title
ON books(title)
WHERE archived_at IS NULL;
