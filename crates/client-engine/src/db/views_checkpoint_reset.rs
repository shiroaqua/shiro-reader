use std::collections::{BTreeMap, BTreeSet};

use domain::{
    AnnotationId, ArchiveState, BookId, BookMetadataSnapshot, BookPublishedDate, BookSnapshot,
    BookSpanSnapshot, BookTagSnapshot, BookmarkId, BookmarkSnapshot, GroupId, GroupSnapshot,
    SpanId, TagId, TagSnapshot,
};
use sync_kernel::EntityRef;
use sqlite_models::temp_sentinel_name;
use protocol::{AttrKey, SnapshotChunkPayload, Tombstone};
use sqlite_models::{DbError, PersistedScalarError, RELATIONAL_BATCH_CHUNK_SIZE, scalars::*};
use toasty::stmt::Expr;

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

fn leaf_to_root_waves<K: Copy + Ord>(edges: &[(K, Option<K>)]) -> (Vec<Vec<K>>, Vec<K>) {
    let mut nodes: BTreeMap<K, Option<K>> = edges.iter().copied().collect();
    let mut child_count: BTreeMap<K, usize> = nodes.keys().map(|&id| (id, 0)).collect();
    for &parent in nodes.values().flatten() { if let Some(c) = child_count.get_mut(&parent) { *c += 1; } }
    let mut leaves: Vec<K> = child_count.iter().filter_map(|(&id, &c)| (c == 0).then_some(id)).collect();
    let mut waves = Vec::new();
    while !leaves.is_empty() {
        let mut next = Vec::new();
        for &id in &leaves {
            if let Some(Some(pid)) = nodes.remove(&id) && let Some(c) = child_count.get_mut(&pid) {
                *c = c.saturating_sub(1);
                if *c == 0 { next.push(pid); }
            }
        }
        waves.push(leaves);
        leaves = next;
    }
    (waves, nodes.into_keys().collect())
}

fn root_to_leaf_waves<K: Copy + Ord, V>(items: &BTreeMap<K, &V>, parent_of: impl Fn(&V) -> Option<K>) -> Vec<Vec<K>> {
    let (mut children, mut frontier) = (BTreeMap::<K, Vec<K>>::new(), Vec::new());
    for (&id, &item) in items {
        match parent_of(item) {
            Some(pid) if items.contains_key(&pid) => children.entry(pid).or_default().push(id),
            _ => frontier.push(id),
        }
    }
    let (mut waves, mut visited) = (Vec::new(), BTreeSet::new());
    while !frontier.is_empty() {
        let (mut wave, mut next) = (Vec::with_capacity(frontier.len()), Vec::new());
        for id in frontier {
            if visited.insert(id) {
                wave.push(id);
                if let Some(kids) = children.get(&id) { next.extend(kids.iter().copied()); }
            }
        }
        if !wave.is_empty() { waves.push(wave); }
        frontier = next;
    }
    let leftover: Vec<K> = items.keys().copied().filter(|id| !visited.contains(id)).collect();
    if !leftover.is_empty() { waves.push(leftover); }
    waves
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

fn encode_tombstone(tomb: &Tombstone) -> Result<EncodedTombstone, DbError> {
    let kind = DbTombstoneKind::from(tomb);
    Ok(match tomb {
        Tombstone::Book { book_id, deleted_hlc } => base_tomb(book_scope(*book_id), kind, book_scope(*book_id), book_id.into_inner().to_string(), None, DbHlc::from(*deleted_hlc)),
        Tombstone::RichGroup(rg) => {
            let (archived, archived_at) = encode_archive(rg.last_archive_state);
            EncodedTombstone {
                last_name: Some(rg.last_name.as_str().to_owned()), last_parent_id: rg.last_parent_id.map(|id| id.into_inner().to_string()),
                last_created_at: Some(DbTimestamp::from(rg.last_created_at)), last_updated_at: Some(DbTimestamp::from(rg.last_updated_at)),
                last_archived: Some(archived), last_archived_at: archived_at,
                ..base_tomb(format!("rich_group:{}", rg.group_id.into_inner()), kind, "group_tree".to_owned(), rg.group_id.into_inner().to_string(), None, DbHlc::from(rg.deleted_hlc))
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
    })
}

struct PreparedCheckpoint<'a> {
    groups: BTreeMap<GroupId, &'a GroupSnapshot>, tags: BTreeMap<TagId, &'a TagSnapshot>,
    books: Vec<&'a BookSnapshot>, book_meta: Vec<(BookId, &'a BookMetadataSnapshot)>,
    book_tags: Vec<&'a BookTagSnapshot>, bookmarks: Vec<&'a BookmarkSnapshot>,
    spans: Vec<&'a BookSpanSnapshot>, span_sections: Vec<(DbSpanId, DbBookId, String)>,
    attr_hlcs: Vec<(String, String, String, DbHlc)>, tombstones: Vec<EncodedTombstone>,
}

fn prepare_checkpoint(chunks: &[SnapshotChunkPayload]) -> Result<PreparedCheckpoint<'_>, DbError> {
    let (mut groups, mut tags) = (BTreeMap::<GroupId, &GroupSnapshot>::new(), BTreeMap::<TagId, &TagSnapshot>::new());
    let (mut books, mut book_meta) = (BTreeMap::<BookId, &BookSnapshot>::new(), BTreeMap::<BookId, &BookMetadataSnapshot>::new());
    let (mut book_tags, mut bookmarks) = (BTreeMap::<(BookId, TagId), &BookTagSnapshot>::new(), BTreeMap::<BookmarkId, &BookmarkSnapshot>::new());
    let (mut spans, mut hlc_map, mut tomb_map) = (BTreeMap::<SpanId, &BookSpanSnapshot>::new(), BTreeMap::<String, (String, String, DbHlc)>::new(), BTreeMap::<String, EncodedTombstone>::new());

    for chunk in chunks {
        match chunk {
            SnapshotChunkPayload::Groups(rows) => { for g in rows { groups.insert(g.id, g); } }
            SnapshotChunkPayload::Tags(rows) => { for t in rows { tags.insert(t.id, t); } }
            SnapshotChunkPayload::Books(rows) => { for b in rows { books.insert(b.id, b); } }
            SnapshotChunkPayload::BookMetadata(rows) => { for (bid, meta) in rows { book_meta.insert(*bid, meta); } }
            SnapshotChunkPayload::BookTags(rows) => { for bt in rows { book_tags.insert((bt.book_id, bt.tag_id), bt); } }
            SnapshotChunkPayload::Bookmarks(rows) => { for bm in rows { bookmarks.insert(bm.id, bm); } }
            SnapshotChunkPayload::BookSpans(rows) => { for sp in rows { spans.insert(sp.id, sp); } }
            SnapshotChunkPayload::AttrHlcs(rows) => {
                for &(key, hlc) in rows {
                    let (ss, es) = attr_scopes(key);
                    hlc_map.insert(serde_json::to_string(&key).map_err(|s| json_err("attr_key", s))?, (ss, es, DbHlc::from(hlc)));
                }
            }
            SnapshotChunkPayload::Tombstones(rows) => {
                for tomb in rows { let row = encode_tombstone(tomb)?; tomb_map.insert(row.key.clone(), row); }
            }
        }
    }

    let span_list: Vec<&BookSpanSnapshot> = spans.into_values().collect();
    let mut span_sections = Vec::new();
    for sp in &span_list {
        let mut seen = BTreeSet::new();
        for key in &sp.section_keys {
            let encoded = serde_json::to_string(key).map_err(|s| json_err("section_key", s))?;
            if seen.insert(encoded.clone()) { span_sections.push((DbSpanId::from(sp.id), DbBookId::from(sp.book_id), encoded)); }
        }
    }
    Ok(PreparedCheckpoint {
        groups, tags, books: books.into_values().collect(), book_meta: book_meta.into_iter().collect(),
        book_tags: book_tags.into_values().collect(), bookmarks: bookmarks.into_values().collect(),
        spans: span_list, span_sections,
        attr_hlcs: hlc_map.into_iter().map(|(k, (ss, es, h))| (k, ss, es, h)).collect(),
        tombstones: tomb_map.into_values().collect(),
    })
}

macro_rules! exec_delete_chunks {
    ($tx:expr, $Model:ident, $field:ident, $ids:expr, $chunk_sz:expr) => {
        for c in $ids.chunks($chunk_sz) { $Model::filter(Expr::in_list($Model::fields().$field(), c)).delete().exec($tx).await?; }
    };
}

macro_rules! clear_tree_table {
    ($tx:expr, $Model:ident, $Id:ty, $DbId:ty, $variant:ident, $chunk_sz:expr) => {{
        let f = $Model::fields();
        let edges: Vec<($Id, Option<$Id>)> = $Model::all().select((f.id(), f.parent_id())).exec($tx).await?.into_iter().map(|(id, pid)| (id.into(), pid.map(Into::into))).collect();
        let (waves, cycles) = leaf_to_root_waves(&edges);
        for wave in waves { let ids: Vec<_> = wave.into_iter().map(<$DbId>::from).collect(); exec_delete_chunks!($tx, $Model, id, ids, $chunk_sz); }
        for &id in &cycles { $Model::filter_by_id(<$DbId>::from(id)).update().name(temp_sentinel_name(EntityRef::$variant(id))).parent_id(None).exec($tx).await?; }
        let cyc_ids: Vec<_> = cycles.into_iter().map(<$DbId>::from).collect();
        exec_delete_chunks!($tx, $Model, id, cyc_ids, $chunk_sz);
    }};
}

macro_rules! exec_create_many {
    ($tx:expr, $Model:ident, $rows:expr, $chunk_sz:expr, |$row:pat_param| $build:expr) => {
        for c in $rows.chunks($chunk_sz) { let mut b = $Model::create_many(); for $row in c { b = b.item($build); } b.exec($tx).await?; }
    };
}

macro_rules! opt_s { ($e:expr) => { $e.as_ref().map(|v| v.as_str().to_owned()) }; }

macro_rules! define_layer_checkpoint_reset {
    ($mod_name:ident, $fn_name:ident) => {
        pub(crate) async fn $fn_name(
            tx: &mut toasty::Transaction<'_>, chunks: &[SnapshotChunkPayload],
        ) -> Result<(), DbError> {
            use sqlite_models::$mod_name::{
                AttrHlcRecord, BookBookmarkRecord, BookGroupRecord, BookMetadataRecord, BookRecord,
                BookSpanRecord, BookSpanSectionRecord, BookTagRecord, TagDefinitionRecord, TombstoneRecord,
            };
            let (snap, chunk_sz) = (prepare_checkpoint(chunks)?, RELATIONAL_BATCH_CHUNK_SIZE.get());

            // Step 1: Safe child-to-parent clear of all 10 tables (zero bare parent_id = None).
            BookSpanSectionRecord::all().delete().exec(tx).await?;
            BookSpanRecord::all().delete().exec(tx).await?;
            BookBookmarkRecord::all().delete().exec(tx).await?;
            BookTagRecord::all().delete().exec(tx).await?;
            BookMetadataRecord::all().delete().exec(tx).await?;
            BookRecord::all().delete().exec(tx).await?;
            AttrHlcRecord::all().delete().exec(tx).await?;
            TombstoneRecord::all().delete().exec(tx).await?;
            clear_tree_table!(tx, BookGroupRecord, GroupId, DbGroupId, Group, chunk_sz);
            clear_tree_table!(tx, TagDefinitionRecord, TagId, DbTagId, Tag, chunk_sz);

            // Step 2: Strict FK-ordered, root-to-leaf chunked insert of all 9 SnapshotChunkPayload variants.
            for wave in root_to_leaf_waves(&snap.groups, |g| g.parent_id) {
                let rows: Vec<_> = wave.iter().filter_map(|id| snap.groups.get(id).copied()).collect();
                exec_create_many!(tx, BookGroupRecord, &rows, chunk_sz, |g| { let (a, at) = encode_archive(g.archive_state); BookGroupRecord::create().id(DbGroupId::from(g.id)).parent_id(g.parent_id.map(DbGroupId::from)).name(g.name.as_str().to_owned()).archived(a).archived_at(at).created_at(DbTimestamp::from(g.created_at)).updated_at(DbTimestamp::from(g.updated_at)) });
            }
            for wave in root_to_leaf_waves(&snap.tags, |t| t.parent_id) {
                let rows: Vec<_> = wave.iter().filter_map(|id| snap.tags.get(id).copied()).collect();
                exec_create_many!(tx, TagDefinitionRecord, &rows, chunk_sz, |t| TagDefinitionRecord::create().id(DbTagId::from(t.id)).parent_id(t.parent_id.map(DbTagId::from)).name(t.name.as_str().to_owned()).color(t.color.as_str().to_owned()).value_rule(DbTagValueRule::from(&t.value_rule)).created_at(DbTimestamp::from(t.created_at)).updated_at(DbTimestamp::from(t.updated_at)));
            }
            exec_create_many!(tx, BookRecord, &snap.books, chunk_sz, |b| { let (a, at) = encode_archive(b.archive_state); BookRecord::create().id(DbBookId::from(b.id)).group_id(b.group_id.map(DbGroupId::from)).file_hash(DbContentHash::from(b.file_hash)).book_type(DbBookType::from(b.book_type)).file_size(DbFileSize::from(b.file_size)).page_count(DbPageCount::from(b.page_count)).title(b.title.as_str().to_owned()).archived(a).archived_at(at).created_at(DbTimestamp::from(b.created_at)).updated_at(DbTimestamp::from(b.updated_at)) });
            exec_create_many!(tx, BookMetadataRecord, &snap.book_meta, chunk_sz, |(bid, meta)| BookMetadataRecord::create().book_id(DbBookId::from(*bid)).subtitle(opt_s!(meta.subtitle)).authors(DbBookAuthors::from(meta.authors.as_slice())).publisher(opt_s!(meta.publisher)).published_date(meta.published_date.as_ref().map(BookPublishedDate::format_iso)).language(opt_s!(meta.language)).description(opt_s!(meta.description)).identifier(opt_s!(meta.identifier)));
            exec_create_many!(tx, BookTagRecord, &snap.book_tags, chunk_sz, |bt| BookTagRecord::create().book_id(DbBookId::from(bt.book_id)).tag_id(DbTagId::from(bt.tag_id)).value(opt_s!(bt.value)).created_at(DbTimestamp::from(bt.created_at)).updated_at(DbTimestamp::from(bt.updated_at)));
            exec_create_many!(tx, BookBookmarkRecord, &snap.bookmarks, chunk_sz, |bm| BookBookmarkRecord::create().id(DbBookmarkId::from(bm.id)).book_id(DbBookId::from(bm.book_id)).locator(DbBookmarkLocator::from(&bm.locator)).progression(bm.progression.map(|p| p.get())).label(opt_s!(bm.label)).created_at(DbTimestamp::from(bm.created_at)).updated_at(DbTimestamp::from(bm.updated_at)));
            exec_create_many!(tx, BookSpanRecord, &snap.spans, chunk_sz, |sp| BookSpanRecord::create().id(DbSpanId::from(sp.id)).book_id(DbBookId::from(sp.book_id)).locator(DbHighlightLocator::from(&sp.locator)).progression(sp.progression.map(|p| p.get())).quote(sp.quote.as_str().to_owned()).appearance(DbHighlightAppearance::from(&sp.appearance)).created_at(DbTimestamp::from(sp.created_at)).updated_at(DbTimestamp::from(sp.updated_at)));
            exec_create_many!(tx, BookSpanSectionRecord, &snap.span_sections, chunk_sz, |(sid, bid, sk)| BookSpanSectionRecord::create().span_id(*sid).book_id(*bid).section_key(sk.clone()));
            exec_create_many!(tx, AttrHlcRecord, &snap.attr_hlcs, chunk_sz, |(k, ss, es, v)| AttrHlcRecord::create().attr_key(k.clone()).slice_scope(ss.clone()).entity_scope(es.clone()).hlc(v.clone()));
            exec_create_many!(tx, TombstoneRecord, &snap.tombstones, chunk_sz, |t| TombstoneRecord::create().tombstone_key(t.key.clone()).kind(t.kind.clone()).slice_scope(t.slice_scope.clone()).entity_id(t.entity_id.clone()).parent_book_id(t.parent_book_id).deleted_hlc(t.deleted_hlc.clone()).last_name(t.last_name.clone()).last_parent_id(t.last_parent_id.clone()).last_created_at(t.last_created_at).last_updated_at(t.last_updated_at).last_archived(t.last_archived).last_archived_at(t.last_archived_at));
            Ok(())
        }
    };
}

define_layer_checkpoint_reset!(base_models, replace_base_from_checkpoint_chunked_impl);
define_layer_checkpoint_reset!(work_models, clear_and_reset_work_from_snapshot_chunked_impl);
