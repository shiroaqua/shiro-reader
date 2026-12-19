use std::{collections::{BTreeMap, BTreeSet}, num::NonZeroUsize};

use domain::{
    AnnotationId, ArchiveState, BookId, BookPublishedDate, BookSpanSnapshot, GroupId, TagId,
};
use sync_kernel::EntityRef;
use sqlite_models::{DbError, PersistedScalarError, RELATIONAL_BATCH_CHUNK_SIZE, scalars::*};
use sync_kernel::{AttrClearScope, AttrKey, DomainSliceSnapshot, HlcDelta, StateTransitionEffect, Tombstone};
use toasty::stmt::Expr;

use crate::rebase::{FourPhaseWritePlan, SentinelStagedRow};

fn json_err(column: &'static str, source: serde_json::Error) -> DbError {
    DbError::PersistedScalar(PersistedScalarError::InvalidJsonPayload { column, source })
}

fn encode_archive(state: ArchiveState) -> (bool, Option<DbTimestamp>) {
    match state {
        ArchiveState::Active => (false, None),
        ArchiveState::Archived { archived_at } => (true, Some(DbTimestamp::from(archived_at))),
    }
}

fn book_scope(id: BookId) -> String { format!("book:{}", id.into_inner()) }
fn rich_group_key(id: GroupId) -> String { format!("rich_group:{}", id.into_inner()) }

fn ann_scope(book_id: BookId, annotation_id: AnnotationId) -> String {
    match annotation_id {
        AnnotationId::Bookmark(id) => format!("ann:{}:bookmark:{}", book_id.into_inner(), id.into_inner()),
        AnnotationId::Span(id) => format!("ann:{}:span:{}", book_id.into_inner(), id.into_inner()),
    }
}

fn attr_scopes(key: AttrKey) -> (String, String) {
    match key {
        AttrKey::GroupCreate(id) | AttrKey::GroupName(id) | AttrKey::GroupParent(id)
        | AttrKey::GroupArchive(id) => ("group_tree".to_owned(), format!("group:{}", id.into_inner())),
        AttrKey::TagCreate(id) | AttrKey::TagName(id) | AttrKey::TagParent(id)
        | AttrKey::TagColor(id) => ("tag_tree".to_owned(), format!("tag:{}", id.into_inner())),
        AttrKey::BookCreate(id) | AttrKey::BookTitle(id) | AttrKey::BookGroup(id)
        | AttrKey::BookArchive(id) | AttrKey::BookSubtitle(id) | AttrKey::BookAuthors(id)
        | AttrKey::BookPublisher(id) | AttrKey::BookPublishedDate(id) | AttrKey::BookLanguage(id)
        | AttrKey::BookDescription(id) | AttrKey::BookIdentifier(id) => (book_scope(id), book_scope(id)),
        AttrKey::BookTagVal { book_id, tag_id } => (book_scope(book_id), format!("book_tag:{}:{}", book_id.into_inner(), tag_id.into_inner())),
        AttrKey::BookmarkCreate { book_id, bookmark_id } | AttrKey::BookmarkLabel { book_id, bookmark_id } => (book_scope(book_id), ann_scope(book_id, AnnotationId::Bookmark(bookmark_id))),
        AttrKey::SpanCreate { book_id, span_id } | AttrKey::SpanAppearance { book_id, span_id } => (book_scope(book_id), ann_scope(book_id, AnnotationId::Span(span_id))),
    }
}

fn collect_surviving<T, Id: Copy + Ord>(upserts: &[T], keep: impl Fn(&T) -> bool, id_of: impl Fn(&T) -> Id) -> BTreeMap<Id, &T> {
    upserts.iter().filter(|item| keep(item)).map(|item| (id_of(item), item)).collect()
}

fn collect_span_sections(spans: &[&BookSpanSnapshot]) -> Result<Vec<(DbSpanId, DbBookId, String)>, DbError> {
    let mut rows = Vec::new();
    for sp in spans {
        let mut seen = BTreeSet::new();
        for key in &sp.section_keys {
            let encoded = serde_json::to_string(key).map_err(|s| json_err("section_key", s))?;
            if seen.insert(encoded.clone()) { rows.push((DbSpanId::from(sp.id), DbBookId::from(sp.book_id), encoded)); }
        }
    }
    Ok(rows)
}

struct PreparedHlc { clear_slices: Vec<String>, clear_entities: Vec<String>, rows: Vec<(String, String, String, DbHlc)> }

fn prepare_hlc_delta(delta: &HlcDelta) -> Result<PreparedHlc, DbError> {
    let (mut clear_slices, mut clear_entities) = (Vec::new(), Vec::new());
    for &scope in &delta.cleared_scopes {
        match scope {
            AttrClearScope::BookSlice(bid) => clear_slices.push(book_scope(bid)),
            AttrClearScope::TagOwnAttrs(tid) => clear_entities.push(format!("tag:{}", tid.into_inner())),
            AttrClearScope::Annotation { book_id, annotation_id } => clear_entities.push(ann_scope(book_id, annotation_id)),
        }
    }
    let mut dedup: BTreeMap<String, (String, String, DbHlc)> = BTreeMap::new();
    for &(key, hlc) in &delta.upserted {
        let (ss, es) = attr_scopes(key);
        dedup.insert(serde_json::to_string(&key).map_err(|s| json_err("attr_key", s))?, (ss, es, DbHlc::from(hlc)));
    }
    let rows = dedup.into_iter().map(|(k, (ss, es, hlc))| (k, ss, es, hlc)).collect();
    Ok(PreparedHlc { clear_slices, clear_entities, rows })
}

struct EncodedTombstone {
    key: String, kind: DbTombstoneKind, slice_scope: String, entity_id: String,
    parent_book_id: Option<DbBookId>, deleted_hlc: DbHlc, last_name: Option<String>,
    last_parent_id: Option<String>, last_created_at: Option<DbTimestamp>,
    last_updated_at: Option<DbTimestamp>, last_archived: Option<bool>, last_archived_at: Option<DbTimestamp>,
}

fn base_tomb(key: String, kind: DbTombstoneKind, slice_scope: String, entity_id: String, parent_book_id: Option<DbBookId>, deleted_hlc: DbHlc) -> EncodedTombstone {
    EncodedTombstone { key, kind, slice_scope, entity_id, parent_book_id, deleted_hlc, last_name: None, last_parent_id: None, last_created_at: None, last_updated_at: None, last_archived: None, last_archived_at: None }
}

fn encode_tombstones(upserted: &[Tombstone]) -> Result<Vec<EncodedTombstone>, DbError> {
    let mut dedup: BTreeMap<String, EncodedTombstone> = BTreeMap::new();
    for tomb in upserted {
        let kind = DbTombstoneKind::from(tomb);
        let row = match tomb {
            Tombstone::Book { book_id, deleted_hlc } => base_tomb(book_scope(*book_id), kind, book_scope(*book_id), book_id.into_inner().to_string(), None, DbHlc::from(*deleted_hlc)),
            Tombstone::RichGroup(rg) => {
                let (archived, archived_at) = encode_archive(rg.last_archive_state);
                EncodedTombstone {
                    last_name: Some(rg.last_name.as_str().to_owned()), last_parent_id: rg.last_parent_id.map(|id| id.into_inner().to_string()),
                    last_created_at: Some(DbTimestamp::from(rg.last_created_at)), last_updated_at: Some(DbTimestamp::from(rg.last_updated_at)),
                    last_archived: Some(archived), last_archived_at: archived_at,
                    ..base_tomb(rich_group_key(rg.group_id), kind, "group_tree".to_owned(), rg.group_id.into_inner().to_string(), None, DbHlc::from(rg.deleted_hlc))
                }
            }
            Tombstone::Tag(tag) => EncodedTombstone {
                last_parent_id: tag.last_parent_id.map(|id| id.into_inner().to_string()),
                ..base_tomb(format!("tag:{}", tag.tag_id.into_inner()), kind, "tag_tree".to_owned(), tag.tag_id.into_inner().to_string(), None, DbHlc::from(tag.deleted_hlc))
            },
            Tombstone::Annotation { book_id, annotation_id, deleted_hlc } => base_tomb(
                ann_scope(*book_id, *annotation_id), kind, book_scope(*book_id),
                serde_json::to_string(annotation_id).map_err(|s| json_err("entity_id", s))?,
                Some(DbBookId::from(*book_id)), DbHlc::from(*deleted_hlc),
            ),
        };
        dedup.insert(row.key.clone(), row);
    }
    Ok(dedup.into_values().collect())
}

macro_rules! exec_delete_chunks {
    ($tx:expr, $Model:ident, $field:ident, $ids:expr, $chunk_sz:expr) => {
        for c in $ids.chunks($chunk_sz) { $Model::filter(Expr::in_list($Model::fields().$field(), c)).delete().exec($tx).await?; }
    };
}

macro_rules! exec_create_many {
    ($tx:expr, $Model:ident, $rows:expr, $chunk_sz:expr, |$row:pat_param| $build:expr) => {
        for c in $rows.chunks($chunk_sz) {
            let mut batch = $Model::create_many();
            for $row in c { batch = batch.item($build); }
            batch.exec($tx).await?;
        }
    };
}

macro_rules! opt_s { ($e:expr) => { $e.as_ref().map(|v| v.as_str().to_owned()) }; }

macro_rules! define_layer_four_phase_exec {
    ($mod_name:ident, $fn_name:ident, $with_chunk_fn_name:ident) => {
        pub(crate) async fn $fn_name(
            tx: &mut toasty::Transaction<'_>, before: &DomainSliceSnapshot,
            effect: &StateTransitionEffect,
        ) -> Result<(), DbError> {
            $with_chunk_fn_name(tx, before, effect, RELATIONAL_BATCH_CHUNK_SIZE).await
        }

        pub(crate) async fn $with_chunk_fn_name(
            tx: &mut toasty::Transaction<'_>, before: &DomainSliceSnapshot,
            effect: &StateTransitionEffect, chunk_size: NonZeroUsize,
        ) -> Result<(), DbError> {
            use sqlite_models::$mod_name::{
                AttrHlcRecord, BookBookmarkRecord, BookGroupRecord, BookMetadataRecord, BookRecord,
                BookSpanRecord, BookSpanSectionRecord, BookTagRecord, TagDefinitionRecord, TombstoneRecord,
            };
            let StateTransitionEffect { slice_delta, hlc_delta, tombstone_delta } = effect;
            let chunk_sz = chunk_size.get();

            if let Some(m) = slice_delta {
                let plan = FourPhaseWritePlan::build_for_mutation_with_chunk_size(before, m, chunk_size);
                let (del_books, del_groups, del_tags): (BTreeSet<BookId>, BTreeSet<GroupId>, BTreeSet<TagId>) = (
                    m.delete_books.iter().copied().collect(), m.delete_groups.iter().copied().collect(), m.delete_tags.iter().copied().collect(),
                );
                let (del_btags, del_bms, del_spans): (BTreeSet<_>, BTreeSet<_>, BTreeSet<_>) = (
                    m.delete_book_tags.iter().copied().collect(), m.delete_bookmarks.iter().copied().collect(), m.delete_spans.iter().copied().collect(),
                );
                let final_groups = collect_surviving(&m.upsert_groups, |g| !del_groups.contains(&g.id), |g| g.id);
                let final_tags = collect_surviving(&m.upsert_tags, |t| !del_tags.contains(&t.id), |t| t.id);
                let final_books = collect_surviving(&m.upsert_books, |b| !del_books.contains(&b.id), |b| b.id);
                let final_meta = collect_surviving(&m.upsert_book_metadata, |(id, _)| !del_books.contains(id), |(id, _)| *id);
                let final_btags = collect_surviving(&m.upsert_book_tags, |bt| !del_books.contains(&bt.book_id) && !del_tags.contains(&bt.tag_id) && !del_btags.contains(&(bt.book_id, bt.tag_id)), |bt| (bt.book_id, bt.tag_id));
                let final_bms = collect_surviving(&m.upsert_bookmarks, |bm| !del_books.contains(&bm.book_id) && !del_bms.contains(&bm.id), |bm| bm.id);
                let final_spans = collect_surviving(&m.upsert_spans, |sp| !del_books.contains(&sp.book_id) && !del_spans.contains(&sp.id), |sp| sp.id);
                let is_existing_book = |id: BookId| before.books.contains_key(&id) || before.book_directory.contains_key(&id);

                // Phase 1: atomic sentinel rename + changed-FK None unbind in the same UPDATE.
                for SentinelStagedRow { entity, sentinel_name } in &plan.phase1_sentinel_unbinds {
                    match *entity {
                        EntityRef::Group(gid) => {
                            let mut upd = BookGroupRecord::filter_by_id(DbGroupId::from(gid)).update().name(sentinel_name.clone());
                            if matches!((before.groups.get(&gid), final_groups.get(&gid)), (Some(o), Some(n)) if o.parent_id != n.parent_id) { upd = upd.parent_id(None); }
                            upd.exec(tx).await?;
                        }
                        EntityRef::Tag(tid) => {
                            let mut upd = TagDefinitionRecord::filter_by_id(DbTagId::from(tid)).update().name(sentinel_name.clone());
                            if matches!((before.tags.get(&tid), final_tags.get(&tid)), (Some(o), Some(n)) if o.parent_id != n.parent_id) { upd = upd.parent_id(None); }
                            upd.exec(tx).await?;
                        }
                        EntityRef::Book(bid) => {
                            let old_g = before.books.get(&bid).map(|b| b.group_id).or_else(|| before.book_directory.get(&bid).map(|(g, _)| *g));
                            let mut upd = BookRecord::filter_by_id(DbBookId::from(bid)).update().title(sentinel_name.clone());
                            if matches!((old_g, final_books.get(&bid)), (Some(og), Some(nb)) if og != nb.group_id) { upd = upd.group_id(None); }
                            upd.exec(tx).await?;
                        }
                        EntityRef::Bookmark(_) | EntityRef::Span(_) => {}
                    }
                }

                // Phase 2: strict child-to-parent & leaf-to-root chunked deletes.
                let del_span_ids: Vec<_> = del_spans.iter().copied().map(DbSpanId::from).collect();
                let del_bm_ids: Vec<_> = del_bms.iter().copied().map(DbBookmarkId::from).collect();
                let del_book_ids: Vec<_> = del_books.iter().copied().map(DbBookId::from).collect();
                let del_tag_ids: Vec<_> = del_tags.iter().copied().map(DbTagId::from).collect();
                exec_delete_chunks!(tx, BookSpanSectionRecord, span_id, del_span_ids, chunk_sz);
                exec_delete_chunks!(tx, BookSpanSectionRecord, book_id, del_book_ids, chunk_sz);
                exec_delete_chunks!(tx, BookSpanRecord, id, del_span_ids, chunk_sz);
                exec_delete_chunks!(tx, BookSpanRecord, book_id, del_book_ids, chunk_sz);
                exec_delete_chunks!(tx, BookBookmarkRecord, id, del_bm_ids, chunk_sz);
                exec_delete_chunks!(tx, BookBookmarkRecord, book_id, del_book_ids, chunk_sz);
                for &(bid, tid) in &del_btags { BookTagRecord::filter_by_book_id_and_tag_id(DbBookId::from(bid), DbTagId::from(tid)).delete().exec(tx).await?; }
                exec_delete_chunks!(tx, BookTagRecord, tag_id, del_tag_ids, chunk_sz);
                exec_delete_chunks!(tx, BookTagRecord, book_id, del_book_ids, chunk_sz);
                exec_delete_chunks!(tx, BookMetadataRecord, book_id, del_book_ids, chunk_sz);
                exec_delete_chunks!(tx, BookRecord, id, del_book_ids, chunk_sz);
                for c in &plan.phase2_leaf_to_root_group_deletes { let ids: Vec<_> = c.iter().copied().map(DbGroupId::from).collect(); exec_delete_chunks!(tx, BookGroupRecord, id, ids, chunk_sz); }
                for c in &plan.phase2_leaf_to_root_tag_deletes { let ids: Vec<_> = c.iter().copied().map(DbTagId::from).collect(); exec_delete_chunks!(tx, TagDefinitionRecord, id, ids, chunk_sz); }

                // Phase 3: root-to-leaf chunked create_many inserts for NEW rows only.
                for c in &plan.phase3_root_to_leaf_group_inserts { let rows: Vec<_> = c.iter().filter_map(|id| final_groups.get(id).copied()).collect(); exec_create_many!(tx, BookGroupRecord, &rows, chunk_sz, |g| { let (a, at) = encode_archive(g.archive_state); BookGroupRecord::create().id(DbGroupId::from(g.id)).parent_id(g.parent_id.map(DbGroupId::from)).name(g.name.as_str().to_owned()).archived(a).archived_at(at).created_at(DbTimestamp::from(g.created_at)).updated_at(DbTimestamp::from(g.updated_at)) }); }
                for c in &plan.phase3_root_to_leaf_tag_inserts { let rows: Vec<_> = c.iter().filter_map(|id| final_tags.get(id).copied()).collect(); exec_create_many!(tx, TagDefinitionRecord, &rows, chunk_sz, |t| TagDefinitionRecord::create().id(DbTagId::from(t.id)).parent_id(t.parent_id.map(DbTagId::from)).name(t.name.as_str().to_owned()).color(t.color.as_str().to_owned()).value_rule(DbTagValueRule::from(&t.value_rule)).created_at(DbTimestamp::from(t.created_at)).updated_at(DbTimestamp::from(t.updated_at))); }
                let new_books: Vec<_> = final_books.values().copied().filter(|b| !is_existing_book(b.id)).collect();
                exec_create_many!(tx, BookRecord, &new_books, chunk_sz, |b| { let (a, at) = encode_archive(b.archive_state); BookRecord::create().id(DbBookId::from(b.id)).group_id(b.group_id.map(DbGroupId::from)).file_hash(DbContentHash::from(b.file_hash)).book_type(DbBookType::from(b.book_type)).file_size(DbFileSize::from(b.file_size)).page_count(DbPageCount::from(b.page_count)).title(b.title.as_str().to_owned()).archived(a).archived_at(at).created_at(DbTimestamp::from(b.created_at)).updated_at(DbTimestamp::from(b.updated_at)) });
                let new_meta: Vec<_> = final_meta.values().copied().filter(|(bid, _)| !before.book_metadata.contains_key(bid)).collect();
                exec_create_many!(tx, BookMetadataRecord, &new_meta, chunk_sz, |(bid, meta)| BookMetadataRecord::create().book_id(DbBookId::from(*bid)).subtitle(opt_s!(meta.subtitle)).authors(DbBookAuthors::from(meta.authors.as_slice())).publisher(opt_s!(meta.publisher)).published_date(meta.published_date.as_ref().map(BookPublishedDate::format_iso)).language(opt_s!(meta.language)).description(opt_s!(meta.description)).identifier(opt_s!(meta.identifier)));
                let new_btags: Vec<_> = final_btags.values().copied().filter(|bt| !before.book_tags.contains_key(&(bt.book_id, bt.tag_id))).collect();
                exec_create_many!(tx, BookTagRecord, &new_btags, chunk_sz, |bt| BookTagRecord::create().book_id(DbBookId::from(bt.book_id)).tag_id(DbTagId::from(bt.tag_id)).value(opt_s!(bt.value)).created_at(DbTimestamp::from(bt.created_at)).updated_at(DbTimestamp::from(bt.updated_at)));
                let new_bms: Vec<_> = final_bms.values().copied().filter(|bm| !before.bookmarks.contains_key(&bm.id)).collect();
                exec_create_many!(tx, BookBookmarkRecord, &new_bms, chunk_sz, |bm| BookBookmarkRecord::create().id(DbBookmarkId::from(bm.id)).book_id(DbBookId::from(bm.book_id)).locator(DbBookmarkLocator::from(&bm.locator)).progression(bm.progression.map(|p| p.get())).label(opt_s!(bm.label)).created_at(DbTimestamp::from(bm.created_at)).updated_at(DbTimestamp::from(bm.updated_at)));
                let new_spans: Vec<_> = final_spans.values().copied().filter(|sp| !before.spans.contains_key(&sp.id)).collect();
                exec_create_many!(tx, BookSpanRecord, &new_spans, chunk_sz, |sp| BookSpanRecord::create().id(DbSpanId::from(sp.id)).book_id(DbBookId::from(sp.book_id)).locator(DbHighlightLocator::from(&sp.locator)).progression(sp.progression.map(|p| p.get())).quote(sp.quote.as_str().to_owned()).appearance(DbHighlightAppearance::from(&sp.appearance)).created_at(DbTimestamp::from(sp.created_at)).updated_at(DbTimestamp::from(sp.updated_at)));
                let new_secs = collect_span_sections(&new_spans)?;
                exec_create_many!(tx, BookSpanSectionRecord, &new_secs, chunk_sz, |(sid, bid, sk)| BookSpanSectionRecord::create().span_id(*sid).book_id(*bid).section_key(sk.clone()));

                // Phase 4: final updates for existing rows + narrow-column bystander title-only renames.
                for g in final_groups.values().copied().filter(|g| before.groups.contains_key(&g.id)) { let (a, at) = encode_archive(g.archive_state); BookGroupRecord::filter_by_id(DbGroupId::from(g.id)).update().parent_id(g.parent_id.map(DbGroupId::from)).name(g.name.as_str().to_owned()).archived(a).archived_at(at).created_at(DbTimestamp::from(g.created_at)).updated_at(DbTimestamp::from(g.updated_at)).exec(tx).await?; }
                for t in final_tags.values().copied().filter(|t| before.tags.contains_key(&t.id)) { TagDefinitionRecord::filter_by_id(DbTagId::from(t.id)).update().parent_id(t.parent_id.map(DbTagId::from)).name(t.name.as_str().to_owned()).color(t.color.as_str().to_owned()).value_rule(DbTagValueRule::from(&t.value_rule)).created_at(DbTimestamp::from(t.created_at)).updated_at(DbTimestamp::from(t.updated_at)).exec(tx).await?; }
                for b in final_books.values().copied().filter(|b| is_existing_book(b.id)) { let (a, at) = encode_archive(b.archive_state); BookRecord::filter_by_id(DbBookId::from(b.id)).update().group_id(b.group_id.map(DbGroupId::from)).file_hash(DbContentHash::from(b.file_hash)).book_type(DbBookType::from(b.book_type)).file_size(DbFileSize::from(b.file_size)).page_count(DbPageCount::from(b.page_count)).title(b.title.as_str().to_owned()).archived(a).archived_at(at).created_at(DbTimestamp::from(b.created_at)).updated_at(DbTimestamp::from(b.updated_at)).exec(tx).await?; }
                for (bid, new_title) in &plan.phase4_bystander_title_only_renames { BookRecord::filter_by_id(DbBookId::from(*bid)).update().title(new_title.as_str().to_owned()).exec(tx).await?; }
                for (bid, meta) in final_meta.values().copied().filter(|(bid, _)| before.book_metadata.contains_key(bid)) { BookMetadataRecord::filter_by_book_id(DbBookId::from(*bid)).update().subtitle(opt_s!(meta.subtitle)).authors(DbBookAuthors::from(meta.authors.as_slice())).publisher(opt_s!(meta.publisher)).published_date(meta.published_date.as_ref().map(BookPublishedDate::format_iso)).language(opt_s!(meta.language)).description(opt_s!(meta.description)).identifier(opt_s!(meta.identifier)).exec(tx).await?; }
                for bt in final_btags.values().copied().filter(|bt| before.book_tags.contains_key(&(bt.book_id, bt.tag_id))) { BookTagRecord::filter_by_book_id_and_tag_id(DbBookId::from(bt.book_id), DbTagId::from(bt.tag_id)).update().value(opt_s!(bt.value)).created_at(DbTimestamp::from(bt.created_at)).updated_at(DbTimestamp::from(bt.updated_at)).exec(tx).await?; }
                for bm in final_bms.values().copied().filter(|bm| before.bookmarks.contains_key(&bm.id)) { BookBookmarkRecord::filter_by_id(DbBookmarkId::from(bm.id)).update().book_id(DbBookId::from(bm.book_id)).locator(DbBookmarkLocator::from(&bm.locator)).progression(bm.progression.map(|p| p.get())).label(opt_s!(bm.label)).created_at(DbTimestamp::from(bm.created_at)).updated_at(DbTimestamp::from(bm.updated_at)).exec(tx).await?; }
                let upd_spans: Vec<_> = final_spans.values().copied().filter(|sp| before.spans.contains_key(&sp.id)).collect();
                for sp in &upd_spans { BookSpanRecord::filter_by_id(DbSpanId::from(sp.id)).update().book_id(DbBookId::from(sp.book_id)).locator(DbHighlightLocator::from(&sp.locator)).progression(sp.progression.map(|p| p.get())).quote(sp.quote.as_str().to_owned()).appearance(DbHighlightAppearance::from(&sp.appearance)).created_at(DbTimestamp::from(sp.created_at)).updated_at(DbTimestamp::from(sp.updated_at)).exec(tx).await?; }
                let upd_span_ids: Vec<_> = upd_spans.iter().map(|sp| DbSpanId::from(sp.id)).collect();
                exec_delete_chunks!(tx, BookSpanSectionRecord, span_id, upd_span_ids, chunk_sz);
                let upd_secs = collect_span_sections(&upd_spans)?;
                exec_create_many!(tx, BookSpanSectionRecord, &upd_secs, chunk_sz, |(sid, bid, sk)| BookSpanSectionRecord::create().span_id(*sid).book_id(*bid).section_key(sk.clone()));
            }

            // HLC & Tombstone delta sync (always executes even when slice_delta is None).
            let hlc = prepare_hlc_delta(hlc_delta)?;
            exec_delete_chunks!(tx, AttrHlcRecord, slice_scope, hlc.clear_slices, chunk_sz);
            exec_delete_chunks!(tx, AttrHlcRecord, entity_scope, hlc.clear_entities, chunk_sz);
            let hlc_keys: Vec<_> = hlc.rows.iter().map(|(k, _, _, _)| k.clone()).collect();
            exec_delete_chunks!(tx, AttrHlcRecord, attr_key, hlc_keys, chunk_sz);
            exec_create_many!(tx, AttrHlcRecord, &hlc.rows, chunk_sz, |(k, ss, es, v)| AttrHlcRecord::create().attr_key(k.clone()).slice_scope(ss.clone()).entity_scope(es.clone()).hlc(v.clone()));
            let rm_keys: Vec<_> = tombstone_delta.removed_rich_groups.iter().copied().map(rich_group_key).collect();
            exec_delete_chunks!(tx, TombstoneRecord, tombstone_key, rm_keys, chunk_sz);
            let tomb_vec = encode_tombstones(&tombstone_delta.upserted)?;
            let tomb_keys: Vec<_> = tomb_vec.iter().map(|t| t.key.clone()).collect();
            exec_delete_chunks!(tx, TombstoneRecord, tombstone_key, tomb_keys, chunk_sz);
            exec_create_many!(tx, TombstoneRecord, &tomb_vec, chunk_sz, |t| TombstoneRecord::create().tombstone_key(t.key.clone()).kind(t.kind.clone()).slice_scope(t.slice_scope.clone()).entity_id(t.entity_id.clone()).parent_book_id(t.parent_book_id).deleted_hlc(t.deleted_hlc.clone()).last_name(t.last_name.clone()).last_parent_id(t.last_parent_id.clone()).last_created_at(t.last_created_at).last_updated_at(t.last_updated_at).last_archived(t.last_archived).last_archived_at(t.last_archived_at));
            Ok(())
        }
    };
}

pub(crate) struct ScopedWorkRemovals {
    pub removed_book_metadata: Vec<BookId>,
    pub removed_attr_hlc_keys: Vec<AttrKey>,
    pub removed_book_tombstones: Vec<BookId>,
    pub removed_tag_tombstones: Vec<TagId>,
    pub removed_annotation_tombstones: Vec<(BookId, AnnotationId)>,
}

impl ScopedWorkRemovals {
    pub(crate) fn is_empty(&self) -> bool {
        self.removed_book_metadata.is_empty()
            && self.removed_attr_hlc_keys.is_empty()
            && self.removed_book_tombstones.is_empty()
            && self.removed_tag_tombstones.is_empty()
            && self.removed_annotation_tombstones.is_empty()
    }
}

pub(crate) async fn apply_work_scoped_removals_impl(
    tx: &mut toasty::Transaction<'_>,
    removals: &ScopedWorkRemovals,
) -> Result<(), DbError> {
    use sqlite_models::work_models::{AttrHlcRecord, BookMetadataRecord, TombstoneRecord};
    let chunk_sz = RELATIONAL_BATCH_CHUNK_SIZE.get();
    if !removals.removed_book_metadata.is_empty() {
        let ids: Vec<DbBookId> =
            removals.removed_book_metadata.iter().copied().map(DbBookId::from).collect();
        exec_delete_chunks!(tx, BookMetadataRecord, book_id, ids, chunk_sz);
    }
    if !removals.removed_attr_hlc_keys.is_empty() {
        let mut keys = Vec::with_capacity(removals.removed_attr_hlc_keys.len());
        for &key in &removals.removed_attr_hlc_keys {
            keys.push(serde_json::to_string(&key).map_err(|s| json_err("attr_key", s))?);
        }
        exec_delete_chunks!(tx, AttrHlcRecord, attr_key, keys, chunk_sz);
    }
    let total_tombs = removals.removed_book_tombstones.len()
        + removals.removed_tag_tombstones.len()
        + removals.removed_annotation_tombstones.len();
    if total_tombs > 0 {
        let mut tomb_keys = Vec::with_capacity(total_tombs);
        for &book_id in &removals.removed_book_tombstones {
            tomb_keys.push(book_scope(book_id));
        }
        for &tag_id in &removals.removed_tag_tombstones {
            tomb_keys.push(format!("tag:{}", tag_id.into_inner()));
        }
        for &(book_id, ann_id) in &removals.removed_annotation_tombstones {
            tomb_keys.push(ann_scope(book_id, ann_id));
        }
        exec_delete_chunks!(tx, TombstoneRecord, tombstone_key, tomb_keys, chunk_sz);
    }
    Ok(())
}

define_layer_four_phase_exec!(base_models, apply_base_slice_mutation_four_phase_impl, apply_base_slice_mutation_four_phase_with_chunk_size_impl);
define_layer_four_phase_exec!(work_models, apply_work_slice_mutation_four_phase_impl, apply_work_slice_mutation_four_phase_with_chunk_size_impl);
