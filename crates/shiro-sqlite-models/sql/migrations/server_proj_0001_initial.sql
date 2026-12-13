-- ShiroReader Tier 2 per-user server library.db initial schema DDL (11 tables: 10 proj_models + projection_meta).

-- 1. Server projection library table family (unprefixed proj_models, 10 tables)
CREATE TABLE IF NOT EXISTS book_groups (
    id BLOB PRIMARY KEY NOT NULL,
    parent_id BLOB NULL,
    name TEXT NOT NULL,
    archived INTEGER NOT NULL,
    archived_at INTEGER NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (parent_id) REFERENCES book_groups(id) ON DELETE RESTRICT
);
CREATE INDEX IF NOT EXISTS idx_book_groups_parent_id ON book_groups(parent_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_book_groups_root_name ON book_groups(name) WHERE parent_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_book_groups_child_name ON book_groups(parent_id, name) WHERE parent_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS books (
    id BLOB PRIMARY KEY NOT NULL,
    group_id BLOB NULL,
    file_hash BLOB NOT NULL,
    book_type TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    page_count INTEGER NOT NULL,
    title TEXT NOT NULL,
    archived INTEGER NOT NULL,
    archived_at INTEGER NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (group_id) REFERENCES book_groups(id) ON DELETE RESTRICT
);
CREATE INDEX IF NOT EXISTS idx_books_group_id ON books(group_id);
CREATE INDEX IF NOT EXISTS idx_books_file_hash ON books(file_hash);
CREATE UNIQUE INDEX IF NOT EXISTS uq_books_root_title ON books(title) WHERE group_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_books_group_title ON books(group_id, title) WHERE group_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS book_metadata (
    book_id BLOB PRIMARY KEY NOT NULL,
    subtitle TEXT NULL,
    authors TEXT NOT NULL,
    publisher TEXT NULL,
    published_date TEXT NULL,
    language TEXT NULL,
    description TEXT NULL,
    identifier TEXT NULL,
    FOREIGN KEY (book_id) REFERENCES books(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS tag_definitions (
    id BLOB PRIMARY KEY NOT NULL,
    parent_id BLOB NULL,
    name TEXT NOT NULL,
    color TEXT NOT NULL,
    value_rule TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (parent_id) REFERENCES tag_definitions(id) ON DELETE RESTRICT
);
CREATE INDEX IF NOT EXISTS idx_tag_definitions_parent_id ON tag_definitions(parent_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_tag_definitions_root_name ON tag_definitions(name) WHERE parent_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_tag_definitions_child_name ON tag_definitions(parent_id, name) WHERE parent_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS book_tags (
    book_id BLOB NOT NULL,
    tag_id BLOB NOT NULL,
    value TEXT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (book_id, tag_id),
    FOREIGN KEY (book_id) REFERENCES books(id) ON DELETE CASCADE,
    FOREIGN KEY (tag_id) REFERENCES tag_definitions(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_book_tags_tag_id ON book_tags(tag_id);

CREATE TABLE IF NOT EXISTS book_bookmarks (
    id BLOB PRIMARY KEY NOT NULL,
    book_id BLOB NOT NULL,
    locator TEXT NOT NULL,
    progression REAL NULL,
    label TEXT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (book_id) REFERENCES books(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_book_bookmarks_book_locator ON book_bookmarks(book_id, locator);

CREATE TABLE IF NOT EXISTS book_spans (
    id BLOB PRIMARY KEY NOT NULL,
    book_id BLOB NOT NULL,
    locator TEXT NOT NULL,
    progression REAL NULL,
    quote TEXT NOT NULL,
    appearance TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (book_id) REFERENCES books(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_book_spans_book_id ON book_spans(book_id);

CREATE TABLE IF NOT EXISTS book_span_sections (
    span_id BLOB NOT NULL,
    book_id BLOB NOT NULL,
    section_key TEXT NOT NULL,
    PRIMARY KEY (span_id, section_key),
    FOREIGN KEY (span_id) REFERENCES book_spans(id) ON DELETE CASCADE,
    FOREIGN KEY (book_id) REFERENCES books(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_book_span_sections_book_section ON book_span_sections(book_id, section_key);

CREATE TABLE IF NOT EXISTS attr_hlc (
    attr_key TEXT PRIMARY KEY NOT NULL,
    slice_scope TEXT NOT NULL,
    entity_scope TEXT NOT NULL,
    hlc BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_attr_hlc_slice_scope ON attr_hlc(slice_scope);
CREATE INDEX IF NOT EXISTS idx_attr_hlc_entity_scope ON attr_hlc(entity_scope);

CREATE TABLE IF NOT EXISTS tombstones (
    tombstone_key TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    slice_scope TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    parent_book_id BLOB NULL,
    deleted_hlc BLOB NOT NULL,
    last_name TEXT NULL,
    last_parent_id TEXT NULL,
    last_created_at INTEGER NULL,
    last_updated_at INTEGER NULL,
    last_archived INTEGER NULL,
    last_archived_at INTEGER NULL
);
CREATE INDEX IF NOT EXISTS idx_tombstones_kind ON tombstones(kind);
CREATE INDEX IF NOT EXISTS idx_tombstones_slice_scope ON tombstones(slice_scope);

-- 2. Server-only projection watermark metadata table (1 table)
CREATE TABLE IF NOT EXISTS projection_meta (
    singleton_id INTEGER PRIMARY KEY NOT NULL,
    projected_seq INTEGER NOT NULL,
    projected_chain_hash BLOB NULL,
    projected_max_hlc BLOB NOT NULL
);
