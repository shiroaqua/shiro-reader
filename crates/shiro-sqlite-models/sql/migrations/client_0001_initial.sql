-- ShiroReader Tier 2 client.db initial schema DDL (26 tables: 10 base_*, 10 work_*, 6 client meta).

-- 1. Client base-state table family (base_*, 10 tables)
CREATE TABLE IF NOT EXISTS base_book_groups (
    id BLOB PRIMARY KEY NOT NULL,
    parent_id BLOB NULL REFERENCES base_book_groups(id) ON DELETE RESTRICT,
    name TEXT NOT NULL,
    archived INTEGER NOT NULL,
    archived_at INTEGER NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_base_book_groups_parent_id ON base_book_groups(parent_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_base_book_groups_root_name ON base_book_groups(name) WHERE parent_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_base_book_groups_child_name ON base_book_groups(parent_id, name) WHERE parent_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS base_books (
    id BLOB PRIMARY KEY NOT NULL,
    group_id BLOB NULL REFERENCES base_book_groups(id) ON DELETE RESTRICT,
    file_hash BLOB NOT NULL,
    book_type TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    page_count INTEGER NOT NULL,
    title TEXT NOT NULL,
    archived INTEGER NOT NULL,
    archived_at INTEGER NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_base_books_group_id ON base_books(group_id);
CREATE INDEX IF NOT EXISTS idx_base_books_file_hash ON base_books(file_hash);
CREATE UNIQUE INDEX IF NOT EXISTS uq_base_books_root_title ON base_books(title) WHERE group_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_base_books_group_title ON base_books(group_id, title) WHERE group_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS base_book_metadata (
    book_id BLOB PRIMARY KEY NOT NULL REFERENCES base_books(id) ON DELETE CASCADE,
    subtitle TEXT NULL,
    authors TEXT NOT NULL,
    publisher TEXT NULL,
    published_date TEXT NULL,
    language TEXT NULL,
    description TEXT NULL,
    identifier TEXT NULL
);
CREATE TABLE IF NOT EXISTS base_tag_definitions (
    id BLOB PRIMARY KEY NOT NULL,
    parent_id BLOB NULL REFERENCES base_tag_definitions(id) ON DELETE RESTRICT,
    name TEXT NOT NULL,
    color TEXT NOT NULL,
    value_rule TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_base_tag_definitions_parent_id ON base_tag_definitions(parent_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_base_tag_definitions_root_name ON base_tag_definitions(name) WHERE parent_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_base_tag_definitions_child_name ON base_tag_definitions(parent_id, name) WHERE parent_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS base_book_tags (
    book_id BLOB NOT NULL REFERENCES base_books(id) ON DELETE CASCADE,
    tag_id BLOB NOT NULL REFERENCES base_tag_definitions(id) ON DELETE CASCADE,
    value TEXT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (book_id, tag_id)
);
CREATE INDEX IF NOT EXISTS idx_base_book_tags_tag_id ON base_book_tags(tag_id);
CREATE TABLE IF NOT EXISTS base_book_bookmarks (
    id BLOB PRIMARY KEY NOT NULL,
    book_id BLOB NOT NULL REFERENCES base_books(id) ON DELETE CASCADE,
    locator TEXT NOT NULL,
    progression REAL NULL,
    label TEXT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_base_book_bookmarks_book_locator ON base_book_bookmarks(book_id, locator);
CREATE TABLE IF NOT EXISTS base_book_spans (
    id BLOB PRIMARY KEY NOT NULL,
    book_id BLOB NOT NULL REFERENCES base_books(id) ON DELETE CASCADE,
    locator TEXT NOT NULL,
    progression REAL NULL,
    quote TEXT NOT NULL,
    appearance TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_base_book_spans_book_id ON base_book_spans(book_id);
CREATE TABLE IF NOT EXISTS base_book_span_sections (
    span_id BLOB NOT NULL REFERENCES base_book_spans(id) ON DELETE CASCADE,
    book_id BLOB NOT NULL REFERENCES base_books(id) ON DELETE CASCADE,
    section_key TEXT NOT NULL,
    PRIMARY KEY (span_id, section_key)
);
CREATE INDEX IF NOT EXISTS idx_base_book_span_sections_book_section ON base_book_span_sections(book_id, section_key);
CREATE TABLE IF NOT EXISTS base_attr_hlc (
    attr_key TEXT PRIMARY KEY NOT NULL,
    slice_scope TEXT NOT NULL,
    entity_scope TEXT NOT NULL,
    hlc BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_base_attr_hlc_slice_scope ON base_attr_hlc(slice_scope);
CREATE INDEX IF NOT EXISTS idx_base_attr_hlc_entity_scope ON base_attr_hlc(entity_scope);
CREATE TABLE IF NOT EXISTS base_tombstones (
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
CREATE INDEX IF NOT EXISTS idx_base_tombstones_kind ON base_tombstones(kind);
CREATE INDEX IF NOT EXISTS idx_base_tombstones_slice_scope ON base_tombstones(slice_scope);

-- 2. Client working-projection table family (work_*, 10 tables)
CREATE TABLE IF NOT EXISTS work_book_groups (
    id BLOB PRIMARY KEY NOT NULL,
    parent_id BLOB NULL REFERENCES work_book_groups(id) ON DELETE RESTRICT,
    name TEXT NOT NULL,
    archived INTEGER NOT NULL,
    archived_at INTEGER NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_work_book_groups_parent_id ON work_book_groups(parent_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_work_book_groups_root_name ON work_book_groups(name) WHERE parent_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_work_book_groups_child_name ON work_book_groups(parent_id, name) WHERE parent_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS work_books (
    id BLOB PRIMARY KEY NOT NULL,
    group_id BLOB NULL REFERENCES work_book_groups(id) ON DELETE RESTRICT,
    file_hash BLOB NOT NULL,
    book_type TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    page_count INTEGER NOT NULL,
    title TEXT NOT NULL,
    archived INTEGER NOT NULL,
    archived_at INTEGER NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_work_books_group_id ON work_books(group_id);
CREATE INDEX IF NOT EXISTS idx_work_books_file_hash ON work_books(file_hash);
CREATE UNIQUE INDEX IF NOT EXISTS uq_work_books_root_title ON work_books(title) WHERE group_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_work_books_group_title ON work_books(group_id, title) WHERE group_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS work_book_metadata (
    book_id BLOB PRIMARY KEY NOT NULL REFERENCES work_books(id) ON DELETE CASCADE,
    subtitle TEXT NULL,
    authors TEXT NOT NULL,
    publisher TEXT NULL,
    published_date TEXT NULL,
    language TEXT NULL,
    description TEXT NULL,
    identifier TEXT NULL
);
CREATE TABLE IF NOT EXISTS work_tag_definitions (
    id BLOB PRIMARY KEY NOT NULL,
    parent_id BLOB NULL REFERENCES work_tag_definitions(id) ON DELETE RESTRICT,
    name TEXT NOT NULL,
    color TEXT NOT NULL,
    value_rule TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_work_tag_definitions_parent_id ON work_tag_definitions(parent_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_work_tag_definitions_root_name ON work_tag_definitions(name) WHERE parent_id IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_work_tag_definitions_child_name ON work_tag_definitions(parent_id, name) WHERE parent_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS work_book_tags (
    book_id BLOB NOT NULL REFERENCES work_books(id) ON DELETE CASCADE,
    tag_id BLOB NOT NULL REFERENCES work_tag_definitions(id) ON DELETE CASCADE,
    value TEXT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (book_id, tag_id)
);
CREATE INDEX IF NOT EXISTS idx_work_book_tags_tag_id ON work_book_tags(tag_id);
CREATE TABLE IF NOT EXISTS work_book_bookmarks (
    id BLOB PRIMARY KEY NOT NULL,
    book_id BLOB NOT NULL REFERENCES work_books(id) ON DELETE CASCADE,
    locator TEXT NOT NULL,
    progression REAL NULL,
    label TEXT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_work_book_bookmarks_book_locator ON work_book_bookmarks(book_id, locator);
CREATE TABLE IF NOT EXISTS work_book_spans (
    id BLOB PRIMARY KEY NOT NULL,
    book_id BLOB NOT NULL REFERENCES work_books(id) ON DELETE CASCADE,
    locator TEXT NOT NULL,
    progression REAL NULL,
    quote TEXT NOT NULL,
    appearance TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_work_book_spans_book_id ON work_book_spans(book_id);
CREATE TABLE IF NOT EXISTS work_book_span_sections (
    span_id BLOB NOT NULL REFERENCES work_book_spans(id) ON DELETE CASCADE,
    book_id BLOB NOT NULL REFERENCES work_books(id) ON DELETE CASCADE,
    section_key TEXT NOT NULL,
    PRIMARY KEY (span_id, section_key)
);
CREATE INDEX IF NOT EXISTS idx_work_book_span_sections_book_section ON work_book_span_sections(book_id, section_key);
CREATE TABLE IF NOT EXISTS work_attr_hlc (
    attr_key TEXT PRIMARY KEY NOT NULL,
    slice_scope TEXT NOT NULL,
    entity_scope TEXT NOT NULL,
    hlc BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_work_attr_hlc_slice_scope ON work_attr_hlc(slice_scope);
CREATE INDEX IF NOT EXISTS idx_work_attr_hlc_entity_scope ON work_attr_hlc(entity_scope);
CREATE TABLE IF NOT EXISTS work_tombstones (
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
CREATE INDEX IF NOT EXISTS idx_work_tombstones_kind ON work_tombstones(kind);
CREATE INDEX IF NOT EXISTS idx_work_tombstones_slice_scope ON work_tombstones(slice_scope);

-- 3. Client-only synchronization metadata tables (6 tables)
CREATE TABLE IF NOT EXISTS base_sync_meta (
    singleton_id INTEGER PRIMARY KEY NOT NULL,
    server_id BLOB NULL,
    base_seq INTEGER NOT NULL,
    base_event_id BLOB NULL,
    base_chain_hash BLOB NULL,
    base_max_hlc BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS pending_outbox (
    command_id BLOB PRIMARY KEY NOT NULL,
    local_seq INTEGER NOT NULL,
    status_tag TEXT NOT NULL,
    ever_sent INTEGER NOT NULL,
    push_batch_id BLOB NULL,
    pending_blobs_json TEXT NULL,
    unmet_parent_count INTEGER NULL,
    envelope BLOB NOT NULL,
    hlc BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_pending_outbox_local_seq ON pending_outbox(local_seq);
CREATE INDEX IF NOT EXISTS idx_pending_outbox_status_tag ON pending_outbox(status_tag);
CREATE TABLE IF NOT EXISTS outbox_deps (
    parent_cmd_id BLOB NOT NULL REFERENCES pending_outbox(command_id) ON DELETE CASCADE,
    child_cmd_id BLOB NOT NULL REFERENCES pending_outbox(command_id) ON DELETE CASCADE,
    dep_kind TEXT NOT NULL,
    PRIMARY KEY (parent_cmd_id, child_cmd_id)
);
CREATE INDEX IF NOT EXISTS idx_outbox_deps_child_cmd_id ON outbox_deps(child_cmd_id);
CREATE TABLE IF NOT EXISTS conflict_inbox (
    command_id BLOB PRIMARY KEY NOT NULL,
    error_code TEXT NOT NULL,
    envelope BLOB NOT NULL,
    detected_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sync_state (
    singleton_id INTEGER PRIMARY KEY NOT NULL,
    hlc_watermark BLOB NOT NULL,
    clock_drift_paused INTEGER NOT NULL,
    pending_server_pause_epoch INTEGER NULL,
    next_local_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS pending_historical_cas (
    book_id BLOB PRIMARY KEY NOT NULL,
    file_hash BLOB NOT NULL,
    book_type TEXT NOT NULL,
    file_size INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pending_historical_cas_file_hash ON pending_historical_cas(file_hash);
