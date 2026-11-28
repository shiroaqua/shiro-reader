CREATE TABLE IF NOT EXISTS book_bookmarks (
    id BLOB NOT NULL PRIMARY KEY,
    book_id BLOB NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    section_key TEXT NOT NULL,
    unit_index INTEGER,
    progression REAL,
    locator TEXT NOT NULL,
    label TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- #[toasty::breakpoint]
CREATE INDEX IF NOT EXISTS idx_book_bookmarks_book_section ON book_bookmarks(book_id, section_key);

-- #[toasty::breakpoint]
CREATE UNIQUE INDEX IF NOT EXISTS idx_book_bookmarks_book_locator ON book_bookmarks(book_id, locator);
