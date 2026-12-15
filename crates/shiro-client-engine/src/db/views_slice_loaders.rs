use std::collections::BTreeMap;

use shiro_domain::{
    AnnotationId, ArchiveState, BookDescription, BookId, BookIdentifier, BookLanguage,
    BookMetadataSnapshot, BookProgression, BookPublishedDate, BookPublisher, BookSnapshot,
    BookSpanSnapshot, BookSubtitle, BookTagSnapshot, BookTitle, BookmarkLabel, BookmarkSnapshot,
    GroupId, GroupName, GroupSnapshot, SectionKey, SpanId, SpanQuote, TagColor, TagId, TagName,
    TagSnapshot, TagValue,
};
use shiro_protocol::{Hlc, ValidatedRuntimeConfig};
use shiro_sqlite_models::{
    DbError, PersistedScalarError,
    scalars::{DbBookId, DbHlc, DbTimestamp, DbTombstoneKind},
};
use shiro_sync_kernel::{
    AttrHlcMap, AttrKey, DomainSliceSnapshot, Footprint, RichGroupTombstone, StateSliceId,
    TagTombstone, TombstoneSet,
};
use toasty::stmt::Expr;

use crate::db::views::ClientSliceBundle;

fn invalid_val(column: &'static str, reason: impl ToString) -> DbError {
    DbError::PersistedScalar(PersistedScalarError::InvalidDomainValue { column, reason: reason.to_string() })
}

fn invalid_json(column: &'static str, source: serde_json::Error) -> DbError {
    DbError::PersistedScalar(PersistedScalarError::InvalidJsonPayload { column, source })
}

fn req<T>(val: Option<T>, col: &'static str) -> Result<T, DbError> {
    val.ok_or_else(|| invalid_val(col, "missing required column"))
}

fn parse_opt<T, E: ToString>(raw: Option<String>, col: &'static str, parse: impl FnOnce(String) -> Result<T, E>) -> Result<Option<T>, DbError> {
    raw.map(|v| parse(v).map_err(|e| invalid_val(col, e))).transpose()
}

fn parse_opt_ref<T, E: ToString>(raw: Option<&str>, col: &'static str, parse: impl FnOnce(&str) -> Result<T, E>) -> Result<Option<T>, DbError> {
    raw.map(|v| parse(v).map_err(|e| invalid_val(col, e))).transpose()
}

fn decode_archive_state(archived: bool, archived_at: Option<DbTimestamp>) -> Result<ArchiveState, DbError> {
    match (archived, archived_at) {
        (false, None) => Ok(ArchiveState::Active),
        (true, Some(ts)) => Ok(ArchiveState::Archived { archived_at: ts.into() }),
        (true, None) => Err(invalid_val("archived_at", "archived row missing archived_at")),
        (false, Some(_)) => Err(invalid_val("archived_at", "active row has unexpected archived_at")),
    }
}

fn decode_progression(raw: Option<f64>) -> Result<Option<BookProgression>, DbError> {
    raw.map(|v| BookProgression::try_new(v).map_err(|e| invalid_val("progression", e))).transpose()
}

fn encode_book_title_attr_key(book_id: BookId) -> Result<String, DbError> {
    serde_json::to_string(&AttrKey::BookTitle(book_id)).map_err(|e| invalid_val("attr_key", e))
}

fn insert_attr_hlc_row(map: &mut AttrHlcMap, raw_key: &str, raw_hlc: DbHlc) -> Result<(), DbError> {
    let key: AttrKey = serde_json::from_str(raw_key).map_err(|s| invalid_json("attr_key", s))?;
    map.insert(key, raw_hlc.try_into()?);
    Ok(())
}

type RawTombstoneFields = (
    DbTombstoneKind, String, Option<DbBookId>, DbHlc, Option<String>, Option<String>,
    Option<DbTimestamp>, Option<DbTimestamp>, Option<bool>, Option<DbTimestamp>,
);

fn insert_tombstone_row(set: &mut TombstoneSet, fields: RawTombstoneFields) -> Result<(), DbError> {
    let (kind, entity_id, parent_book_id, deleted_hlc, last_name, last_parent_id, last_created_at, last_updated_at, last_archived, last_archived_at) = fields;
    let deleted_hlc: Hlc = deleted_hlc.try_into()?;
    match kind.parse_kind()? {
        "book" => { set.books.insert(BookId::parse(&entity_id).map_err(|e| invalid_val("entity_id", e))?, deleted_hlc); }
        "rich_group" => {
            let group_id = GroupId::parse(&entity_id).map_err(|e| invalid_val("entity_id", e))?;
            let last_name = GroupName::parse(req(last_name, "last_name")?).map_err(|e| invalid_val("last_name", e))?;
            let last_parent_id = parse_opt_ref(last_parent_id.as_deref(), "last_parent_id", GroupId::parse)?;
            let last_created_at = req(last_created_at, "last_created_at")?.into();
            let last_updated_at = req(last_updated_at, "last_updated_at")?.into();
            let last_archive_state = decode_archive_state(req(last_archived, "last_archived")?, last_archived_at)?;
            set.rich_groups.insert(group_id, RichGroupTombstone {
                group_id, deleted_hlc, last_name, last_parent_id, last_created_at, last_updated_at, last_archive_state,
            });
        }
        "tag" => {
            let tag_id = TagId::parse(&entity_id).map_err(|e| invalid_val("entity_id", e))?;
            let last_parent_id = parse_opt_ref(last_parent_id.as_deref(), "last_parent_id", TagId::parse)?;
            set.tags.insert(tag_id, TagTombstone { tag_id, deleted_hlc, last_parent_id });
        }
        "annotation" => {
            let book_id: BookId = req(parent_book_id, "parent_book_id")?.into();
            let annotation_id: AnnotationId = serde_json::from_str(&entity_id).map_err(|s| invalid_json("entity_id", s))?;
            set.annotations.insert((book_id, annotation_id), deleted_hlc);
        }
        other => return Err(DbError::PersistedScalar(PersistedScalarError::InvalidTombstoneKind { found: other.to_owned() })),
    }
    Ok(())
}

macro_rules! define_layer_slice_loaders {
    ($mod_name:ident, $load_slice_fn:ident, $load_dir_fn:ident, $load_book_tag_pairs_fn:ident, $load_groups_fn:ident, $load_tags_fn:ident) => {
        pub(crate) async fn $load_dir_fn(tx: &mut toasty::Transaction<'_>) -> Result<BTreeMap<BookId, (Option<GroupId>, BookTitle)>, DbError> {
            use shiro_sqlite_models::$mod_name::BookRecord as B;
            let f = B::fields();
            let mut dir = BTreeMap::new();
            for (id, group_id, title) in B::all().select((f.id(), f.group_id(), f.title())).exec(tx).await? {
                dir.insert(id.into(), (group_id.map(Into::into), BookTitle::parse(title).map_err(|e| invalid_val("title", e))?));
            }
            Ok(dir)
        }

        pub(crate) async fn $load_book_tag_pairs_fn(tx: &mut toasty::Transaction<'_>) -> Result<Vec<(BookId, TagId)>, DbError> {
            use shiro_sqlite_models::$mod_name::BookTagRecord as BT;
            let f = BT::fields();
            let rows = BT::all().select((f.book_id(), f.tag_id())).exec(tx).await?;
            Ok(rows.into_iter().map(|(bid, tid)| (bid.into(), tid.into())).collect())
        }

        pub(crate) async fn $load_groups_fn(tx: &mut toasty::Transaction<'_>) -> Result<Vec<GroupSnapshot>, DbError> {
            use shiro_sqlite_models::$mod_name::BookGroupRecord as G;
            G::all().order_by(G::fields().id().asc()).exec(tx).await?.into_iter().map(|r| Ok(GroupSnapshot {
                id: r.id.into(), parent_id: r.parent_id.map(Into::into),
                name: GroupName::parse(r.name).map_err(|e| invalid_val("name", e))?,
                archive_state: decode_archive_state(r.archived, r.archived_at)?,
                created_at: r.created_at.into(), updated_at: r.updated_at.into(),
            })).collect()
        }

        pub(crate) async fn $load_tags_fn(tx: &mut toasty::Transaction<'_>) -> Result<Vec<TagSnapshot>, DbError> {
            use shiro_sqlite_models::$mod_name::TagDefinitionRecord as T;
            T::all().order_by(T::fields().id().asc()).exec(tx).await?.into_iter().map(|r| Ok(TagSnapshot {
                id: r.id.into(), parent_id: r.parent_id.map(Into::into),
                name: TagName::parse(r.name).map_err(|e| invalid_val("name", e))?,
                color: TagColor::parse(r.color).map_err(|e| invalid_val("color", e))?,
                value_rule: r.value_rule.try_into()?,
                created_at: r.created_at.into(), updated_at: r.updated_at.into(),
            })).collect()
        }

        pub(crate) async fn $load_slice_fn(
            tx: &mut toasty::Transaction<'_>,
            footprint: &Footprint,
            cfg: &ValidatedRuntimeConfig,
        ) -> Result<ClientSliceBundle, DbError> {
            use shiro_sqlite_models::$mod_name::{
                AttrHlcRecord, BookBookmarkRecord, BookMetadataRecord, BookRecord,
                BookSpanRecord, BookSpanSectionRecord, BookTagRecord, TombstoneRecord,
            };
            let chunk_size = cfg.relational_batch_chunk_size().get();
            let need_group_tree = footprint.slices.contains(&StateSliceId::GroupTree);
            let need_tag_tree = footprint.slices.contains(&StateSliceId::TagTree);
            let book_ids: Vec<BookId> = footprint.slices.iter().filter_map(|s| match s {
                StateSliceId::BookSlice(id) => Some(*id),
                StateSliceId::GroupTree | StateSliceId::TagTree => None,
            }).collect();

            let (mut snapshot, mut attr_hlcs, mut tombstones) = (DomainSliceSnapshot::default(), AttrHlcMap::default(), TombstoneSet::default());
            let mut slice_scopes = Vec::with_capacity(book_ids.len() + 2);
            if need_group_tree {
                for g in $load_groups_fn(tx).await? { snapshot.groups.insert(g.id, g); }
                snapshot.book_directory = $load_dir_fn(tx).await?;
                slice_scopes.push("group_tree".to_owned());
            }
            if need_tag_tree {
                for t in $load_tags_fn(tx).await? { snapshot.tags.insert(t.id, t); }
                slice_scopes.push("tag_tree".to_owned());
            }

            let db_book_ids: Vec<DbBookId> = book_ids.iter().copied().map(DbBookId::from).collect();
            for &bid in &book_ids { slice_scopes.push(format!("book:{}", bid.as_uuid())); }
            for chunk in db_book_ids.chunks(chunk_size) {
                for r in BookRecord::all().filter(Expr::in_list(BookRecord::fields().id(), chunk)).exec(tx).await? {
                    let book = BookSnapshot {
                        id: r.id.into(), group_id: r.group_id.map(Into::into),
                        file_hash: r.file_hash.try_into()?, book_type: r.book_type.try_into()?,
                        file_size: r.file_size.into(), page_count: r.page_count.into(),
                        title: BookTitle::parse(r.title).map_err(|e| invalid_val("title", e))?,
                        archive_state: decode_archive_state(r.archived, r.archived_at)?,
                        created_at: r.created_at.into(), updated_at: r.updated_at.into(),
                    };
                    snapshot.book_directory.insert(book.id, (book.group_id, book.title.clone()));
                    snapshot.books.insert(book.id, book);
                }
                for r in BookMetadataRecord::all().filter(Expr::in_list(BookMetadataRecord::fields().book_id(), chunk)).exec(tx).await? {
                    snapshot.book_metadata.insert(r.book_id.into(), BookMetadataSnapshot {
                        subtitle: parse_opt(r.subtitle, "subtitle", BookSubtitle::parse)?,
                        authors: r.authors.try_into()?,
                        publisher: parse_opt(r.publisher, "publisher", BookPublisher::parse)?,
                        published_date: parse_opt_ref(r.published_date.as_deref(), "published_date", BookPublishedDate::parse)?,
                        language: parse_opt(r.language, "language", BookLanguage::parse)?,
                        description: parse_opt(r.description, "description", BookDescription::parse)?,
                        identifier: parse_opt(r.identifier, "identifier", BookIdentifier::parse)?,
                    });
                }
                for r in BookTagRecord::all().filter(Expr::in_list(BookTagRecord::fields().book_id(), chunk)).exec(tx).await? {
                    let (book_id, tag_id): (BookId, TagId) = (r.book_id.into(), r.tag_id.into());
                    snapshot.book_tags.insert((book_id, tag_id), BookTagSnapshot {
                        book_id, tag_id, value: parse_opt(r.value, "value", TagValue::parse)?,
                        created_at: r.created_at.into(), updated_at: r.updated_at.into(),
                    });
                }
                for r in BookBookmarkRecord::all().filter(Expr::in_list(BookBookmarkRecord::fields().book_id(), chunk)).exec(tx).await? {
                    let id = r.id.into();
                    snapshot.bookmarks.insert(id, BookmarkSnapshot {
                        id, book_id: r.book_id.into(), locator: r.locator.try_into()?,
                        progression: decode_progression(r.progression)?,
                        label: parse_opt(r.label, "label", BookmarkLabel::parse)?,
                        created_at: r.created_at.into(), updated_at: r.updated_at.into(),
                    });
                }
                let span_rows = BookSpanRecord::all().filter(Expr::in_list(BookSpanRecord::fields().book_id(), chunk)).exec(tx).await?;
                if !span_rows.is_empty() {
                    let sf = BookSpanSectionRecord::fields();
                    let sec_rows = BookSpanSectionRecord::all().filter(Expr::in_list(sf.book_id(), chunk)).select((sf.span_id(), sf.section_key())).exec(tx).await?;
                    let mut sections_by_span: BTreeMap<SpanId, Vec<SectionKey>> = BTreeMap::new();
                    for (span_id, raw_key) in sec_rows {
                        let key: SectionKey = serde_json::from_str(&raw_key).map_err(|s| invalid_json("section_key", s))?;
                        sections_by_span.entry(span_id.into()).or_default().push(key);
                    }
                    for r in span_rows {
                        let id: SpanId = r.id.into();
                        let section_keys = match sections_by_span.remove(&id) {
                            Some(mut keys) => { keys.sort(); keys.dedup(); keys }
                            None => Vec::new(),
                        };
                        snapshot.spans.insert(id, BookSpanSnapshot {
                            id, book_id: r.book_id.into(), locator: r.locator.try_into()?,
                            progression: decode_progression(r.progression)?,
                            quote: SpanQuote::parse(r.quote).map_err(|e| invalid_val("quote", e))?,
                            appearance: r.appearance.try_into()?, section_keys,
                            created_at: r.created_at.into(), updated_at: r.updated_at.into(),
                        });
                    }
                }
            }

            let af = AttrHlcRecord::fields();
            for scope_chunk in slice_scopes.chunks(chunk_size) {
                for (raw_key, raw_hlc) in AttrHlcRecord::all().filter(Expr::in_list(af.slice_scope(), scope_chunk)).select((af.attr_key(), af.hlc())).exec(tx).await? {
                    insert_attr_hlc_row(&mut attr_hlcs, &raw_key, raw_hlc)?;
                }
                for r in TombstoneRecord::all().filter(Expr::in_list(TombstoneRecord::fields().slice_scope(), scope_chunk)).exec(tx).await? {
                    insert_tombstone_row(&mut tombstones, (
                        r.kind, r.entity_id, r.parent_book_id, r.deleted_hlc, r.last_name,
                        r.last_parent_id, r.last_created_at, r.last_updated_at, r.last_archived, r.last_archived_at,
                    ))?;
                }
            }
            if need_group_tree {
                let mut title_keys = Vec::new();
                for &bid in snapshot.book_directory.keys() {
                    if !footprint.slices.contains(&StateSliceId::BookSlice(bid)) { title_keys.push(encode_book_title_attr_key(bid)?); }
                }
                for key_chunk in title_keys.chunks(chunk_size) {
                    for (raw_key, raw_hlc) in AttrHlcRecord::all().filter(Expr::in_list(af.attr_key(), key_chunk)).select((af.attr_key(), af.hlc())).exec(tx).await? {
                        insert_attr_hlc_row(&mut attr_hlcs, &raw_key, raw_hlc)?;
                    }
                }
            }
            Ok((snapshot, attr_hlcs, tombstones))
        }
    };
}

define_layer_slice_loaders!(base_models, load_base_slice_impl, load_base_book_directory_impl, load_base_book_tag_pairs_impl, load_base_group_tree_impl, load_base_tag_tree_impl);
define_layer_slice_loaders!(work_models, load_work_slice_impl, load_work_book_directory_impl, load_work_book_tag_pairs_impl, load_work_group_tree_impl, load_work_tag_tree_impl);

pub(crate) async fn load_work_book_archive_status_impl(
    tx: &mut toasty::Transaction<'_>,
) -> Result<BTreeMap<BookId, (Option<GroupId>, bool)>, DbError> {
    use shiro_sqlite_models::work_models::BookRecord as B;
    let f = B::fields();
    let mut out = BTreeMap::new();
    for (id, group_id, archived) in B::all().select((f.id(), f.group_id(), f.archived())).exec(tx).await? {
        out.insert(id.into(), (group_id.map(Into::into), archived));
    }
    Ok(out)
}
