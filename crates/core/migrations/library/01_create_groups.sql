PRAGMA foreign_keys = ON;

-- #[toasty::breakpoint]
PRAGMA synchronous = NORMAL;

-- #[toasty::breakpoint]
CREATE TABLE IF NOT EXISTS book_groups (
    id BLOB NOT NULL PRIMARY KEY,
    name TEXT NOT NULL,
    parent_id BLOB REFERENCES book_groups(id) ON DELETE RESTRICT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    archived_at TEXT,
    archived_root_group_id BLOB REFERENCES book_groups(id) ON DELETE RESTRICT
);

-- #[toasty::breakpoint]
CREATE INDEX IF NOT EXISTS idx_book_groups_parent_id ON book_groups(parent_id);

-- #[toasty::breakpoint]
CREATE INDEX IF NOT EXISTS idx_book_groups_archived_root_group_id ON book_groups(archived_root_group_id);

-- #[toasty::breakpoint]
CREATE UNIQUE INDEX IF NOT EXISTS idx_book_groups_active_root_name
ON book_groups(name)
WHERE parent_id IS NULL AND archived_at IS NULL;

-- #[toasty::breakpoint]
CREATE UNIQUE INDEX IF NOT EXISTS idx_book_groups_active_parent_name
ON book_groups(parent_id, name)
WHERE parent_id IS NOT NULL AND archived_at IS NULL;
