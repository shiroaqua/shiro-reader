CREATE TABLE IF NOT EXISTS books (
    id BLOB NOT NULL PRIMARY KEY,
    title TEXT NOT NULL,
    file_hash TEXT NOT NULL,
    book_type TEXT NOT NULL CHECK (book_type IN ('EPUB', 'PDF')),
    file_size INTEGER NOT NULL CHECK (file_size >= 0),
    sync_state TEXT NOT NULL CHECK (sync_state IN ('local_only', 'cloud_synced')),
    group_id BLOB REFERENCES book_groups(id) ON DELETE RESTRICT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    archived_at TEXT,
    archived_root_group_id BLOB REFERENCES book_groups(id) ON DELETE RESTRICT
);

-- #[toasty::breakpoint]
CREATE INDEX IF NOT EXISTS idx_books_group_id ON books(group_id);

-- #[toasty::breakpoint]
CREATE INDEX IF NOT EXISTS idx_books_archived_root_group_id ON books(archived_root_group_id);

-- #[toasty::breakpoint]
CREATE UNIQUE INDEX IF NOT EXISTS idx_books_active_root_title
ON books(title)
WHERE group_id IS NULL AND archived_at IS NULL;

-- #[toasty::breakpoint]
CREATE UNIQUE INDEX IF NOT EXISTS idx_books_active_group_title
ON books(group_id, title)
WHERE group_id IS NOT NULL AND archived_at IS NULL;
