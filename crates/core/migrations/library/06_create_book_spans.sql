CREATE TABLE IF NOT EXISTS book_spans (
    id BLOB NOT NULL PRIMARY KEY,
    book_id BLOB NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    section_key TEXT NOT NULL,
    unit_index INTEGER,
    progression REAL,
    locator TEXT NOT NULL,
    quote TEXT NOT NULL,
    style TEXT,
    color TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK (
        (style IS NULL AND color IS NULL)
        OR (style IN ('highlight', 'underline', 'wavy_underline') AND color IS NOT NULL)
        OR (style = 'strikethrough')
    )
);

-- #[toasty::breakpoint]
CREATE INDEX IF NOT EXISTS idx_book_spans_book_section ON book_spans(book_id, section_key);

-- #[toasty::breakpoint]
CREATE TABLE IF NOT EXISTS book_span_sections (
    span_id BLOB NOT NULL REFERENCES book_spans(id) ON DELETE CASCADE,
    book_id BLOB NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    section_key TEXT NOT NULL,
    PRIMARY KEY (span_id, section_key)
);

-- #[toasty::breakpoint]
CREATE INDEX IF NOT EXISTS idx_book_span_sections_book_section ON book_span_sections(book_id, section_key);
