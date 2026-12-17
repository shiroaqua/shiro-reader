//! Declarative macro expanding the 10-table ShiroReader library relational model family.
//!
//! All table name arguments use `:tt` token trees rather than literal-fragment captures so
//! `toasty-macros` receives bare string literal tokens in `#[table = ...]`. Callers must supply
//! full table name string literals directly.

use std::num::NonZeroUsize;

/// Maximum column count across all Toasty models in `sqlite-models` (`TombstoneRecord` = 12).
pub const MAX_COLS_PER_MODEL: NonZeroUsize = match NonZeroUsize::new(12) {
    Some(n) => n,
    None => NonZeroUsize::MIN,
};

/// Fixed batch chunk size for relational SQLite read/write pagination across client and server.
pub const RELATIONAL_BATCH_CHUNK_SIZE: NonZeroUsize = match NonZeroUsize::new(500) {
    Some(n) => n,
    None => NonZeroUsize::MIN,
};

/// SQLite default `SQLITE_MAX_VARIABLE_NUMBER` ceiling checked at compile time against batch chunks.
pub const DB_MAX_BIND_PARAMS: NonZeroUsize = match NonZeroUsize::new(32_766) {
    Some(n) => n,
    None => NonZeroUsize::MIN,
};

const _: () = assert!(
    RELATIONAL_BATCH_CHUNK_SIZE.get() * MAX_COLS_PER_MODEL.get() <= DB_MAX_BIND_PARAMS.get()
);

/// Expands the 10 library relational `toasty::Model` structs into `pub mod $mod_name`.
///
/// Enforced schema invariants:
/// 1. Parent models on `ON DELETE RESTRICT` edges (`BookGroupRecord`, `TagDefinitionRecord`) do
///    not declare child collection relation attributes.
/// 2. `BookRecord` and `BookGroupRecord` do not persist derived ancestor archive state.
/// 3. `BookRecord` owns `page_count: DbPageCount`; `BookMetadataRecord` holds only the 7 metadata
///    columns.
/// 4. `BookBookmarkRecord` uses a non-unique composite `#[index(book_id, locator)]`.
/// 5. `TombstoneRecord` carries all 6 rich tombstone and tag parent-chain columns.
#[macro_export]
macro_rules! define_library_table_family {
    (
        mod $mod_name:ident {
            books: $books_tbl:tt,
            book_metadata: $meta_tbl:tt,
            book_groups: $groups_tbl:tt,
            tag_definitions: $tags_tbl:tt,
            book_tags: $book_tags_tbl:tt,
            book_bookmarks: $bookmarks_tbl:tt,
            book_spans: $spans_tbl:tt,
            book_span_sections: $span_sections_tbl:tt,
            attr_hlc: $attr_hlc_tbl:tt,
            tombstones: $tombstones_tbl:tt,
        }
    ) => {
        pub mod $mod_name {
            use $crate::scalars::*;

            #[derive(Debug, toasty::Model)]
            #[table = $books_tbl]
            pub struct BookRecord {
                #[key]
                pub id: DbBookId,
                #[index]
                pub group_id: Option<DbGroupId>,
                #[index]
                pub file_hash: DbContentHash,
                pub book_type: DbBookType,
                pub file_size: DbFileSize,
                pub page_count: DbPageCount,
                pub title: String,
                pub archived: bool,
                pub archived_at: Option<DbTimestamp>,
                pub created_at: DbTimestamp,
                pub updated_at: DbTimestamp,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $meta_tbl]
            pub struct BookMetadataRecord {
                #[key]
                pub book_id: DbBookId,
                pub subtitle: Option<String>,
                pub authors: DbBookAuthors,
                pub publisher: Option<String>,
                pub published_date: Option<String>,
                pub language: Option<String>,
                pub description: Option<String>,
                pub identifier: Option<String>,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $groups_tbl]
            pub struct BookGroupRecord {
                #[key]
                pub id: DbGroupId,
                #[index]
                pub parent_id: Option<DbGroupId>,
                pub name: String,
                pub archived: bool,
                pub archived_at: Option<DbTimestamp>,
                pub created_at: DbTimestamp,
                pub updated_at: DbTimestamp,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $tags_tbl]
            pub struct TagDefinitionRecord {
                #[key]
                pub id: DbTagId,
                #[index]
                pub parent_id: Option<DbTagId>,
                pub name: String,
                pub color: String,
                pub value_rule: DbTagValueRule,
                pub created_at: DbTimestamp,
                pub updated_at: DbTimestamp,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $book_tags_tbl]
            #[key(book_id, tag_id)]
            pub struct BookTagRecord {
                pub book_id: DbBookId,
                #[index]
                pub tag_id: DbTagId,
                pub value: Option<String>,
                pub created_at: DbTimestamp,
                pub updated_at: DbTimestamp,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $bookmarks_tbl]
            #[index(book_id, locator)]
            pub struct BookBookmarkRecord {
                #[key]
                pub id: DbBookmarkId,
                pub book_id: DbBookId,
                pub locator: DbBookmarkLocator,
                pub progression: Option<f64>,
                pub label: Option<String>,
                pub created_at: DbTimestamp,
                pub updated_at: DbTimestamp,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $spans_tbl]
            pub struct BookSpanRecord {
                #[key]
                pub id: DbSpanId,
                #[index]
                pub book_id: DbBookId,
                pub locator: DbHighlightLocator,
                pub progression: Option<f64>,
                pub quote: String,
                pub appearance: DbHighlightAppearance,
                pub created_at: DbTimestamp,
                pub updated_at: DbTimestamp,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $span_sections_tbl]
            #[key(span_id, section_key)]
            #[index(book_id, section_key)]
            pub struct BookSpanSectionRecord {
                pub span_id: DbSpanId,
                pub book_id: DbBookId,
                pub section_key: String,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $attr_hlc_tbl]
            pub struct AttrHlcRecord {
                #[key]
                pub attr_key: String,
                #[index]
                pub slice_scope: String,
                #[index]
                pub entity_scope: String,
                pub hlc: DbHlc,
            }

            #[derive(Debug, toasty::Model)]
            #[table = $tombstones_tbl]
            pub struct TombstoneRecord {
                #[key]
                pub tombstone_key: String,
                #[index]
                pub kind: DbTombstoneKind,
                #[index]
                pub slice_scope: String,
                pub entity_id: String,
                pub parent_book_id: Option<DbBookId>,
                pub deleted_hlc: DbHlc,
                pub last_name: Option<String>,
                pub last_parent_id: Option<String>,
                pub last_created_at: Option<DbTimestamp>,
                pub last_updated_at: Option<DbTimestamp>,
                pub last_archived: Option<bool>,
                pub last_archived_at: Option<DbTimestamp>,
            }
        }
    };
}
