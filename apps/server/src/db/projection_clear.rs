//! Server projection 10-table leaf-to-root safe clear, topology lookup, and live catalog snapshot
//! extraction helpers (`Rule D-9(2)`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use shiro_domain as dom;
use shiro_protocol::{Hlc, ServerSeq, ValidatedRuntimeConfig};
use shiro_sqlite_models::{
    DbError, PersistedScalarError, proj_models as pm, scalars as sc,
    server_proj_meta_models::ProjectionMetaRecord,
};
use shiro_sync_kernel::FootprintTopologyLookup;
use shiro_telemetry::BookCatalogSnapshotRecord;
use toasty::stmt::in_list;

const PROJECTION_META_SINGLETON_ID: u32 = 1;

/// Narrow-column server projection topology view used to compute command footprints.
#[derive(Debug, Default)]
pub(crate) struct ServerTopologyView {
    book_directory: BTreeMap<dom::BookId, (Option<dom::GroupId>, dom::BookTitle)>,
    books_by_tag: HashMap<dom::TagId, Vec<dom::BookId>>,
}

impl FootprintTopologyLookup for ServerTopologyView {
    fn live_books_in_group(&self, group_id: Option<dom::GroupId>) -> Vec<(dom::BookId, dom::BookTitle)> {
        self.book_directory.iter()
            .filter(|&(_, (gid, _))| *gid == group_id)
            .map(|(&id, (_, title))| (id, title.clone())).collect()
    }

    fn book_group_and_title(&self, book_id: dom::BookId) -> Option<(Option<dom::GroupId>, dom::BookTitle)> {
        self.book_directory.get(&book_id).cloned()
    }

    fn live_book_ids_with_tag(&self, tag_id: dom::TagId) -> Vec<dom::BookId> {
        match self.books_by_tag.get(&tag_id) { Some(ids) => ids.clone(), None => Vec::new() }
    }
}

fn parse_dom<T, E: std::fmt::Display>(res: Result<T, E>, column: &'static str) -> Result<T, DbError> {
    res.map_err(|err| PersistedScalarError::InvalidDomainValue { column, reason: err.to_string() }.into())
}

fn plan_leaf_to_root_waves<Id: Copy + Ord>(rows: Vec<(Id, Option<Id>)>) -> (Vec<Vec<Id>>, Vec<Id>) {
    let (mut parents, mut child_counts) = (BTreeMap::new(), BTreeMap::new());
    for (id, parent_id) in rows {
        parents.insert(id, parent_id);
        child_counts.insert(id, 0usize);
    }
    for parent_id in parents.values().flatten() {
        if let Some(cnt) = child_counts.get_mut(parent_id) { *cnt = cnt.saturating_add(1); }
    }
    let mut waves = Vec::new();
    let mut current: Vec<Id> = child_counts.iter().filter_map(|(&id, &cnt)| (cnt == 0).then_some(id)).collect();
    while !current.is_empty() {
        let mut next = Vec::new();
        for &id in &current {
            child_counts.remove(&id);
            if let Some(Some(parent_id)) = parents.get(&id)
                && let Some(cnt) = child_counts.get_mut(parent_id)
            {
                *cnt = cnt.saturating_sub(1);
                if *cnt == 0 { next.push(*parent_id); }
            }
        }
        waves.push(current);
        next.sort_unstable();
        current = next;
    }
    (waves, child_counts.into_keys().collect())
}

macro_rules! clear_tree_table {
    ($tx:expr, $rec:ty, $dom_id:ty, $db_id:ty, $entity_ref:path, $chunk_sz:expr) => {{
        let fields = <$rec>::fields();
        let rows: Vec<($dom_id, Option<$dom_id>)> = <$rec>::all()
            .select((fields.id(), fields.parent_id())).exec(&mut *$tx).await?
            .into_iter().map(|(id, pid)| (<$dom_id>::from(id), pid.map(<$dom_id>::from))).collect();
        let (waves, cycles) = plan_leaf_to_root_waves(rows);
        for wave in waves {
            for chunk in wave.chunks($chunk_sz) {
                let ids: Vec<$db_id> = chunk.iter().copied().map(<$db_id>::from).collect();
                <$rec>::filter(in_list(fields.id(), ids)).delete().exec(&mut *$tx).await?;
            }
        }
        for &id in &cycles {
            let sentinel = dom::temp_sentinel_name($entity_ref(id));
            <$rec>::filter_by_id(<$db_id>::from(id))
                .update().name(sentinel.as_str()).parent_id(None::<$db_id>).exec(&mut *$tx).await?;
        }
        for chunk in cycles.chunks($chunk_sz) {
            let ids: Vec<$db_id> = chunk.iter().copied().map(<$db_id>::from).collect();
            <$rec>::filter(in_list(fields.id(), ids)).delete().exec(&mut *$tx).await?;
        }
    }};
}

/// Clears all 10 `proj_models::*` tables in strict child-before-parent and leaf-to-root order,
/// then resets `ProjectionMetaRecord` (`singleton_id = 1`) to `Genesis` with `Hlc::ZERO`.
pub(crate) async fn clear_all_proj_tables_leaf_to_root_impl(
    tx: &mut toasty::Transaction<'_>,
    cfg: &ValidatedRuntimeConfig,
) -> Result<(), DbError> {
    let chunk_sz = cfg.relational_batch_chunk_size().get().max(1);
    pm::BookSpanSectionRecord::all().delete().exec(&mut *tx).await?;
    pm::BookSpanRecord::all().delete().exec(&mut *tx).await?;
    pm::BookBookmarkRecord::all().delete().exec(&mut *tx).await?;
    pm::BookTagRecord::all().delete().exec(&mut *tx).await?;
    pm::BookMetadataRecord::all().delete().exec(&mut *tx).await?;
    pm::BookRecord::all().delete().exec(&mut *tx).await?;
    pm::AttrHlcRecord::all().delete().exec(&mut *tx).await?;
    pm::TombstoneRecord::all().delete().exec(&mut *tx).await?;
    clear_tree_table!(tx, pm::BookGroupRecord, dom::GroupId, sc::DbGroupId, dom::EntityRef::Group, chunk_sz);
    clear_tree_table!(tx, pm::TagDefinitionRecord, dom::TagId, sc::DbTagId, dom::EntityRef::Tag, chunk_sz);
    let has_meta = !ProjectionMetaRecord::filter_by_singleton_id(PROJECTION_META_SINGLETON_ID)
        .select(ProjectionMetaRecord::fields().singleton_id()).exec(&mut *tx).await?.is_empty();
    let (zero_seq, zero_hlc) = (sc::DbServerSeq::from(ServerSeq::ZERO), sc::DbHlc::from(Hlc::ZERO));
    if has_meta {
        ProjectionMetaRecord::filter_by_singleton_id(PROJECTION_META_SINGLETON_ID).update()
            .projected_seq(zero_seq).projected_chain_hash(None::<sc::DbChainHash>)
            .projected_max_hlc(zero_hlc).exec(&mut *tx).await?;
    } else {
        ProjectionMetaRecord::create().singleton_id(PROJECTION_META_SINGLETON_ID)
            .projected_seq(zero_seq).projected_chain_hash(None::<sc::DbChainHash>)
            .projected_max_hlc(zero_hlc).exec(&mut *tx).await?;
    }
    Ok(())
}

/// Loads narrow-column `(book_id -> (group_id, title))` and `(tag_id -> book_ids)` topology.
pub(crate) async fn load_projection_topology_impl(
    tx: &mut toasty::Transaction<'_>,
) -> Result<ServerTopologyView, DbError> {
    let (mut book_directory, mut books_by_tag) = (BTreeMap::new(), HashMap::<dom::TagId, Vec<dom::BookId>>::new());
    let (bf, btf) = (pm::BookRecord::fields(), pm::BookTagRecord::fields());
    for (id, gid, title) in pm::BookRecord::all().select((bf.id(), bf.group_id(), bf.title())).exec(&mut *tx).await? {
        book_directory.insert(dom::BookId::from(id), (gid.map(dom::GroupId::from), parse_dom(dom::BookTitle::parse(title), "title")?));
    }
    for (book_id, tag_id) in pm::BookTagRecord::all().select((btf.book_id(), btf.tag_id())).exec(&mut *tx).await? {
        let bid = dom::BookId::from(book_id);
        if book_directory.contains_key(&bid) { books_by_tag.entry(dom::TagId::from(tag_id)).or_default().push(bid); }
    }
    for ids in books_by_tag.values_mut() { ids.sort_unstable(); ids.dedup(); }
    Ok(ServerTopologyView { book_directory, books_by_tag })
}

/// Extracts authoritative 6-field [`BookCatalogSnapshotRecord`] rows for live books in `book_ids`.
pub(crate) async fn extract_live_catalog_snapshots_impl(
    tx: &mut toasty::Transaction<'_>,
    book_ids: &[dom::BookId],
    cfg: &ValidatedRuntimeConfig,
) -> Result<Vec<BookCatalogSnapshotRecord>, DbError> {
    if book_ids.is_empty() { return Ok(Vec::new()); }
    let unique_ids: Vec<dom::BookId> = book_ids.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
    let chunk_sz = cfg.relational_batch_chunk_size().get().max(1);
    let mut snapshots = Vec::with_capacity(unique_ids.len());
    let (bf, mf) = (pm::BookRecord::fields(), pm::BookMetadataRecord::fields());
    for chunk in unique_ids.chunks(chunk_sz) {
        let db_ids: Vec<sc::DbBookId> = chunk.iter().copied().map(sc::DbBookId::from).collect();
        let mut meta_by_book: HashMap<dom::BookId, (Vec<dom::BookAuthor>, Option<dom::BookLanguage>)> = HashMap::new();
        for (bid, authors, lang) in pm::BookMetadataRecord::filter(in_list(mf.book_id(), db_ids.clone()))
            .select((mf.book_id(), mf.authors(), mf.language())).exec(&mut *tx).await?
        {
            let parsed_lang = lang.map(|raw| parse_dom(dom::BookLanguage::parse(raw), "language")).transpose()?;
            meta_by_book.insert(dom::BookId::from(bid), (Vec::<dom::BookAuthor>::try_from(authors)?, parsed_lang));
        }
        let mut by_id: BTreeMap<dom::BookId, BookCatalogSnapshotRecord> = BTreeMap::new();
        for (id, file_hash, title, book_type) in pm::BookRecord::filter(in_list(bf.id(), db_ids))
            .select((bf.id(), bf.file_hash(), bf.title(), bf.book_type())).exec(&mut *tx).await?
        {
            let book_id = dom::BookId::from(id);
            let (mut authors_snapshot, mut language) = (Vec::new(), None);
            if let Some((a, l)) = meta_by_book.remove(&book_id) { authors_snapshot = a; language = l; }
            by_id.insert(book_id, BookCatalogSnapshotRecord {
                book_id, file_hash: dom::ContentHash::try_from(file_hash)?,
                title_snapshot: parse_dom(dom::BookTitle::parse(title), "title")?,
                authors_snapshot, book_type: dom::BookType::try_from(book_type)?, language,
            });
        }
        snapshots.extend(by_id.into_values());
    }
    Ok(snapshots)
}
