//! Server projection 10-table slice loader and 4-phase sentinel writeback executor.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
};
use domain as dom;
use protocol::Hlc;
use sqlite_models::{
    DbError, PersistedScalarError, RELATIONAL_BATCH_CHUNK_SIZE, proj_models as pm, scalars as sc,
};
use sync_kernel as sk;
use toasty::stmt::in_list;
use crate::db::projection_writeback::ServerFourPhasePlan;

macro_rules! del_in { ($tx:expr, $m:ty, $f:ident, $vals:expr, $sz:expr) => { for c in ($vals).chunks($sz) { <$m>::filter(in_list(<$m>::fields().$f(), c.to_vec())).delete().exec(&mut *$tx).await?; } }; }
macro_rules! ins_many { ($tx:expr, $m:ty, $items:expr, $sz:expr, |$x:ident| $body:expr) => { for c in ($items).chunks($sz) { let mut cm = <$m>::create_many(); for $x in c { cm = cm.item($body); } cm.exec(&mut *$tx).await?; } }; }
macro_rules! set_row {
    (group, $q:expr, $g:expr) => { $q.parent_id($g.parent_id.map(sc::DbGroupId::from)).name($g.name.as_str()).archived($g.archive_state.is_archived()).archived_at($g.archive_state.archived_at().map(sc::DbTimestamp::from)).created_at(sc::DbTimestamp::from($g.created_at)).updated_at(sc::DbTimestamp::from($g.updated_at)) };
    (tag, $q:expr, $t:expr) => { $q.parent_id($t.parent_id.map(sc::DbTagId::from)).name($t.name.as_str()).color($t.color.as_str()).value_rule(sc::DbTagValueRule::from(&$t.value_rule)).created_at(sc::DbTimestamp::from($t.created_at)).updated_at(sc::DbTimestamp::from($t.updated_at)) };
    (book, $q:expr, $b:expr) => { $q.group_id($b.group_id.map(sc::DbGroupId::from)).file_hash(sc::DbContentHash::from($b.file_hash)).book_type(sc::DbBookType::from($b.book_type)).file_size(sc::DbFileSize::from($b.file_size)).page_count(sc::DbPageCount::from($b.page_count)).title($b.title.as_str()).archived($b.archive_state.is_archived()).archived_at($b.archive_state.archived_at().map(sc::DbTimestamp::from)).created_at(sc::DbTimestamp::from($b.created_at)).updated_at(sc::DbTimestamp::from($b.updated_at)) };
    (meta, $q:expr, $m:expr) => { $q.subtitle($m.subtitle.as_ref().map(|s| s.as_str().to_owned())).authors(sc::DbBookAuthors::from($m.authors.as_slice())).publisher($m.publisher.as_ref().map(|s| s.as_str().to_owned())).published_date($m.published_date.map(|d| d.format_iso())).language($m.language.as_ref().map(|s| s.as_str().to_owned())).description($m.description.as_ref().map(|s| s.as_str().to_owned())).identifier($m.identifier.as_ref().map(|s| s.as_str().to_owned())) };
    (btag, $q:expr, $x:expr) => { $q.value($x.value.as_ref().map(|v| v.as_str().to_owned())).created_at(sc::DbTimestamp::from($x.created_at)).updated_at(sc::DbTimestamp::from($x.updated_at)) };
    (bm, $q:expr, $x:expr) => { $q.book_id(sc::DbBookId::from($x.book_id)).locator(sc::DbBookmarkLocator::from(&$x.locator)).progression($x.progression.map(dom::BookProgression::get)).label($x.label.as_ref().map(|l| l.as_str().to_owned())).created_at(sc::DbTimestamp::from($x.created_at)).updated_at(sc::DbTimestamp::from($x.updated_at)) };
    (span, $q:expr, $x:expr) => { $q.book_id(sc::DbBookId::from($x.book_id)).locator(sc::DbHighlightLocator::from(&$x.locator)).progression($x.progression.map(dom::BookProgression::get)).quote($x.quote.as_str()).appearance(sc::DbHighlightAppearance::from(&$x.appearance)).created_at(sc::DbTimestamp::from($x.created_at)).updated_at(sc::DbTimestamp::from($x.updated_at)) };
}

fn pdom<T, E: std::fmt::Display>(r: Result<T, E>, column: &'static str) -> Result<T, DbError> { r.map_err(|e| PersistedScalarError::InvalidDomainValue { column, reason: e.to_string() }.into()) }
fn odom<S, T, E: std::fmt::Display>(v: Option<S>, col: &'static str, f: impl FnOnce(S) -> Result<T, E>) -> Result<Option<T>, DbError> { v.map(|x| pdom(f(x), col)).transpose() }
fn djson<T: serde::de::DeserializeOwned>(raw: &str, column: &'static str) -> Result<T, DbError> { serde_json::from_str(raw).map_err(|source| PersistedScalarError::InvalidJsonPayload { column, source }.into()) }
fn ejson<T: serde::Serialize>(val: &T, column: &'static str) -> Result<String, DbError> { serde_json::to_string(val).map_err(|source| PersistedScalarError::InvalidJsonPayload { column, source }.into()) }
fn req<T>(opt: Option<T>, column: &'static str) -> Result<T, DbError> { opt.ok_or_else(|| PersistedScalarError::InvalidDomainValue { column, reason: "missing required column".to_owned() }.into()) }
fn dec_arch(archived: bool, at: Option<sc::DbTimestamp>) -> Result<dom::ArchiveState, DbError> {
    match (archived, at) {
        (false, None) => Ok(dom::ArchiveState::Active),
        (true, Some(ts)) => Ok(dom::ArchiveState::Archived { archived_at: ts.into() }),
        _ => Err(PersistedScalarError::InvalidDomainValue { column: "archived_at", reason: "inconsistent archive state".to_owned() }.into()),
    }
}
fn book_scope(id: dom::BookId) -> String { format!("book:{}", id.into_inner()) }
fn ann_scope(bid: dom::BookId, ann: dom::AnnotationId) -> String {
    match ann { dom::AnnotationId::Bookmark(id) => format!("ann:{}:bookmark:{}", bid.into_inner(), id.into_inner()), dom::AnnotationId::Span(id) => format!("ann:{}:span:{}", bid.into_inner(), id.into_inner()) }
}
fn attr_scopes(key: sk::AttrKey) -> (String, String) {
    match key {
        sk::AttrKey::GroupCreate(g) | sk::AttrKey::GroupName(g) | sk::AttrKey::GroupParent(g) | sk::AttrKey::GroupArchive(g) => ("group_tree".to_owned(), format!("group:{}", g.into_inner())),
        sk::AttrKey::TagCreate(t) | sk::AttrKey::TagName(t) | sk::AttrKey::TagParent(t) | sk::AttrKey::TagColor(t) => ("tag_tree".to_owned(), format!("tag:{}", t.into_inner())),
        sk::AttrKey::BookCreate(b) | sk::AttrKey::BookTitle(b) | sk::AttrKey::BookGroup(b) | sk::AttrKey::BookArchive(b) | sk::AttrKey::BookSubtitle(b) | sk::AttrKey::BookAuthors(b) | sk::AttrKey::BookPublisher(b) | sk::AttrKey::BookPublishedDate(b) | sk::AttrKey::BookLanguage(b) | sk::AttrKey::BookDescription(b) | sk::AttrKey::BookIdentifier(b) => { let s = book_scope(b); (s.clone(), s) }
        sk::AttrKey::BookTagVal { book_id, tag_id } => (book_scope(book_id), format!("book_tag:{}:{}", book_id.into_inner(), tag_id.into_inner())),
        sk::AttrKey::BookmarkCreate { book_id, bookmark_id } | sk::AttrKey::BookmarkLabel { book_id, bookmark_id } => (book_scope(book_id), ann_scope(book_id, dom::AnnotationId::Bookmark(bookmark_id))),
        sk::AttrKey::SpanCreate { book_id, span_id } | sk::AttrKey::SpanAppearance { book_id, span_id } => (book_scope(book_id), ann_scope(book_id, dom::AnnotationId::Span(span_id))),
    }
}
fn tomb_key(ts: &sk::Tombstone) -> String {
    match ts {
        sk::Tombstone::Book { book_id, .. } => book_scope(*book_id),
        sk::Tombstone::RichGroup(rg) => format!("rich_group:{}", rg.group_id.into_inner()),
        sk::Tombstone::Tag(t) => format!("tag:{}", t.tag_id.into_inner()),
        sk::Tombstone::Annotation { book_id, annotation_id, .. } => ann_scope(*book_id, *annotation_id),
    }
}
fn load_hlcs(rows: Vec<pm::AttrHlcRecord>, dst: &mut sk::AttrHlcMap) -> Result<(), DbError> { for r in rows { dst.insert(djson(&r.attr_key, "attr_key")?, Hlc::try_from(r.hlc)?); } Ok(()) }
fn load_tombs(rows: Vec<pm::TombstoneRecord>, dst: &mut sk::TombstoneSet) -> Result<(), DbError> {
    for r in rows {
        let deleted_hlc = Hlc::try_from(r.deleted_hlc)?;
        match r.kind.parse_kind()? {
            "book" => { dst.books.insert(pdom(dom::BookId::parse(&r.entity_id), "entity_id")?, deleted_hlc); }
            "rich_group" => {
                let group_id = pdom(dom::GroupId::parse(&r.entity_id), "entity_id")?;
                dst.rich_groups.insert(group_id, sk::RichGroupTombstone {
                    group_id, deleted_hlc, last_name: pdom(dom::GroupName::parse(req(r.last_name, "last_name")?), "last_name")?,
                    last_parent_id: odom(r.last_parent_id, "last_parent_id", |s| dom::GroupId::parse(&s))?,
                    last_created_at: req(r.last_created_at, "last_created_at")?.into(), last_updated_at: req(r.last_updated_at, "last_updated_at")?.into(),
                    last_archive_state: dec_arch(req(r.last_archived, "last_archived")?, r.last_archived_at)?,
                });
            }
            "tag" => { let tag_id = pdom(dom::TagId::parse(&r.entity_id), "entity_id")?; dst.tags.insert(tag_id, sk::TagTombstone { tag_id, deleted_hlc, last_parent_id: odom(r.last_parent_id, "last_parent_id", |s| dom::TagId::parse(&s))? }); }
            "annotation" => { dst.annotations.insert((dom::BookId::from(req(r.parent_book_id, "parent_book_id")?), djson(&r.entity_id, "entity_id")?), deleted_hlc); }
            found => return Err(PersistedScalarError::InvalidTombstoneKind { found: found.to_owned() }.into()),
        }
    }
    Ok(())
}
fn split_dep<Id: Copy + Ord>(ids: &[Id], parent_of: impl Fn(Id) -> Option<Id>, leaf_to_root: bool) -> Vec<Vec<Id>> {
    let (mut out, mut cur, mut blocked) = (Vec::new(), Vec::new(), BTreeSet::new());
    for &id in ids {
        let clash = if leaf_to_root { blocked.contains(&id) } else { parent_of(id).is_some_and(|p| blocked.contains(&p)) };
        if clash && !cur.is_empty() { out.push(std::mem::take(&mut cur)); blocked.clear(); }
        cur.push(id);
        if leaf_to_root { if let Some(p) = parent_of(id) { blocked.insert(p); } } else { blocked.insert(id); }
    }
    if !cur.is_empty() { out.push(cur); }
    out
}
async fn ins_span_sections(tx: &mut toasty::Transaction<'_>, spans: &[&dom::BookSpanSnapshot], sz: usize) -> Result<(), DbError> {
    let mut rows = Vec::new();
    for sp in spans {
        let mut seen = BTreeSet::new();
        for k in &sp.section_keys { if seen.insert(k) { rows.push((sc::DbSpanId::from(sp.id), sc::DbBookId::from(sp.book_id), ejson(k, "section_key")?)); } }
    }
    ins_many!(tx, pm::BookSpanSectionRecord, &rows, sz, |r| pm::BookSpanSectionRecord::create().span_id(r.0).book_id(r.1).section_key(r.2.as_str()));
    Ok(())
}

pub(crate) async fn load_adjudication_slice_impl(
    tx: &mut toasty::Transaction<'_>, footprint: &sk::Footprint,
) -> Result<(sk::DomainSliceSnapshot, sk::AttrHlcMap, sk::TombstoneSet), DbError> {
    let sz = RELATIONAL_BATCH_CHUNK_SIZE.get().max(1);
    let (mut has_g, mut has_t, mut bids) = (false, false, Vec::new());
    for &s in &footprint.slices {
        match s { sk::StateSliceId::GroupTree => has_g = true, sk::StateSliceId::TagTree => has_t = true, sk::StateSliceId::BookSlice(b) => bids.push(b) }
    }
    let (mut snap, mut hlcs, mut tombs) = (sk::DomainSliceSnapshot::default(), sk::AttrHlcMap::default(), sk::TombstoneSet::default());
    if has_g {
        for r in pm::BookGroupRecord::all().exec(&mut *tx).await? {
            let id = dom::GroupId::from(r.id);
            snap.groups.insert(id, dom::GroupSnapshot { id, parent_id: r.parent_id.map(dom::GroupId::from), name: pdom(dom::GroupName::parse(r.name), "name")?, archive_state: dec_arch(r.archived, r.archived_at)?, created_at: r.created_at.into(), updated_at: r.updated_at.into() });
        }
        let bf = pm::BookRecord::fields();
        for (id, gid, title) in pm::BookRecord::all().select((bf.id(), bf.group_id(), bf.title())).exec(&mut *tx).await? {
            snap.book_directory.insert(dom::BookId::from(id), (gid.map(dom::GroupId::from), pdom(dom::BookTitle::parse(title), "title")?));
        }
        load_hlcs(pm::AttrHlcRecord::filter_by_slice_scope("group_tree").exec(&mut *tx).await?, &mut hlcs)?;
        let mut tkeys = Vec::new();
        for &bid in snap.book_directory.keys() { if bids.binary_search(&bid).is_err() { tkeys.push(ejson(&sk::AttrKey::BookTitle(bid), "attr_key")?); } }
        for c in tkeys.chunks(sz) { load_hlcs(pm::AttrHlcRecord::filter(in_list(pm::AttrHlcRecord::fields().attr_key(), c.to_vec())).exec(&mut *tx).await?, &mut hlcs)?; }
        load_tombs(pm::TombstoneRecord::filter_by_slice_scope("group_tree").exec(&mut *tx).await?, &mut tombs)?;
    }
    if has_t {
        for r in pm::TagDefinitionRecord::all().exec(&mut *tx).await? {
            let id = dom::TagId::from(r.id);
            snap.tags.insert(id, dom::TagSnapshot { id, parent_id: r.parent_id.map(dom::TagId::from), name: pdom(dom::TagName::parse(r.name), "name")?, color: pdom(dom::TagColor::parse(r.color), "color")?, value_rule: dom::TagValueRule::try_from(r.value_rule)?, created_at: r.created_at.into(), updated_at: r.updated_at.into() });
        }
        load_hlcs(pm::AttrHlcRecord::filter_by_slice_scope("tag_tree").exec(&mut *tx).await?, &mut hlcs)?;
        load_tombs(pm::TombstoneRecord::filter_by_slice_scope("tag_tree").exec(&mut *tx).await?, &mut tombs)?;
    }
    for c in bids.chunks(sz) {
        let (db_ids, scopes): (Vec<_>, Vec<_>) = (c.iter().copied().map(sc::DbBookId::from).collect(), c.iter().map(|&b| book_scope(b)).collect());
        for r in pm::BookRecord::filter(in_list(pm::BookRecord::fields().id(), db_ids.clone())).exec(&mut *tx).await? {
            let (id, gid, title) = (dom::BookId::from(r.id), r.group_id.map(dom::GroupId::from), pdom(dom::BookTitle::parse(r.title), "title")?);
            snap.book_directory.insert(id, (gid, title.clone()));
            snap.books.insert(id, dom::BookSnapshot { id, group_id: gid, file_hash: dom::ContentHash::try_from(r.file_hash)?, book_type: dom::BookType::try_from(r.book_type)?, file_size: dom::FileSize::from(r.file_size), page_count: dom::PageCount::from(r.page_count), title, archive_state: dec_arch(r.archived, r.archived_at)?, created_at: r.created_at.into(), updated_at: r.updated_at.into() });
        }
        for r in pm::BookMetadataRecord::filter(in_list(pm::BookMetadataRecord::fields().book_id(), db_ids.clone())).exec(&mut *tx).await? {
            snap.book_metadata.insert(dom::BookId::from(r.book_id), dom::BookMetadataSnapshot { subtitle: odom(r.subtitle, "subtitle", dom::BookSubtitle::parse)?, authors: Vec::<dom::BookAuthor>::try_from(r.authors)?, publisher: odom(r.publisher, "publisher", dom::BookPublisher::parse)?, published_date: odom(r.published_date, "published_date", |s| dom::BookPublishedDate::parse(&s))?, language: odom(r.language, "language", dom::BookLanguage::parse)?, description: odom(r.description, "description", dom::BookDescription::parse)?, identifier: odom(r.identifier, "identifier", dom::BookIdentifier::parse)? });
        }
        for r in pm::BookTagRecord::filter(in_list(pm::BookTagRecord::fields().book_id(), db_ids.clone())).exec(&mut *tx).await? {
            let (bid, tid) = (dom::BookId::from(r.book_id), dom::TagId::from(r.tag_id));
            snap.book_tags.insert((bid, tid), dom::BookTagSnapshot { book_id: bid, tag_id: tid, value: odom(r.value, "value", dom::TagValue::parse)?, created_at: r.created_at.into(), updated_at: r.updated_at.into() });
        }
        for r in pm::BookBookmarkRecord::filter(in_list(pm::BookBookmarkRecord::fields().book_id(), db_ids.clone())).exec(&mut *tx).await? {
            let id = dom::BookmarkId::from(r.id);
            snap.bookmarks.insert(id, dom::BookmarkSnapshot { id, book_id: dom::BookId::from(r.book_id), locator: dom::BookmarkLocator::try_from(r.locator)?, progression: odom(r.progression, "progression", dom::BookProgression::try_new)?, label: odom(r.label, "label", dom::BookmarkLabel::parse)?, created_at: r.created_at.into(), updated_at: r.updated_at.into() });
        }
        let mut smap: BTreeMap<dom::SpanId, Vec<dom::SectionKey>> = BTreeMap::new();
        for r in pm::BookSpanSectionRecord::filter(in_list(pm::BookSpanSectionRecord::fields().book_id(), db_ids.clone())).exec(&mut *tx).await? {
            smap.entry(dom::SpanId::from(r.span_id)).or_default().push(djson(&r.section_key, "section_key")?);
        }
        for r in pm::BookSpanRecord::filter(in_list(pm::BookSpanRecord::fields().book_id(), db_ids)).exec(&mut *tx).await? {
            let id = dom::SpanId::from(r.id);
            let section_keys = if let Some(mut v) = smap.remove(&id) { v.sort(); v.dedup(); v } else { Vec::new() };
            snap.spans.insert(id, dom::BookSpanSnapshot { id, book_id: dom::BookId::from(r.book_id), locator: dom::HighlightLocator::try_from(r.locator)?, progression: odom(r.progression, "progression", dom::BookProgression::try_new)?, quote: pdom(dom::SpanQuote::parse(r.quote), "quote")?, appearance: dom::HighlightAppearance::try_from(r.appearance)?, section_keys, created_at: r.created_at.into(), updated_at: r.updated_at.into() });
        }
        load_hlcs(pm::AttrHlcRecord::filter(in_list(pm::AttrHlcRecord::fields().slice_scope(), scopes.clone())).exec(&mut *tx).await?, &mut hlcs)?;
        load_tombs(pm::TombstoneRecord::filter(in_list(pm::TombstoneRecord::fields().slice_scope(), scopes)).exec(&mut *tx).await?, &mut tombs)?;
    }
    Ok((snap, hlcs, tombs))
}

pub(crate) async fn apply_transition_four_phase_with_chunk_size_impl(
    tx: &mut toasty::Transaction<'_>, before: &sk::DomainSliceSnapshot, effect: &sk::StateTransitionEffect, chunk_size: NonZeroUsize,
) -> Result<(), DbError> {
    let sz = chunk_size.get().max(1);
    if let Some(m) = &effect.slice_delta {
        let plan = ServerFourPhasePlan::plan_with_chunk_size(before, m, chunk_size);
        let (del_b, del_g, del_t): (BTreeSet<_>, BTreeSet<_>, BTreeSet<_>) = (m.delete_books.iter().copied().collect(), m.delete_groups.iter().copied().collect(), m.delete_tags.iter().copied().collect());
        let (del_bt, del_bm, del_sp): (BTreeSet<_>, BTreeSet<_>, BTreeSet<_>) = (m.delete_book_tags.iter().copied().collect(), m.delete_bookmarks.iter().copied().collect(), m.delete_spans.iter().copied().collect());
        let up_g: BTreeMap<_, _> = m.upsert_groups.iter().filter(|g| !del_g.contains(&g.id)).map(|g| (g.id, g)).collect();
        let up_t: BTreeMap<_, _> = m.upsert_tags.iter().filter(|t| !del_t.contains(&t.id)).map(|t| (t.id, t)).collect();
        let up_b: BTreeMap<_, _> = m.upsert_books.iter().filter(|b| !del_b.contains(&b.id)).map(|b| (b.id, b)).collect();
        let up_m: BTreeMap<_, _> = m.upsert_book_metadata.iter().filter(|(id, _)| !del_b.contains(id)).map(|(id, v)| (*id, v)).collect();
        let up_bt: BTreeMap<_, _> = m.upsert_book_tags.iter().filter(|x| !del_b.contains(&x.book_id) && !del_t.contains(&x.tag_id) && !del_bt.contains(&(x.book_id, x.tag_id))).map(|x| ((x.book_id, x.tag_id), x)).collect();
        let up_bm: BTreeMap<_, _> = m.upsert_bookmarks.iter().filter(|x| !del_b.contains(&x.book_id) && !del_bm.contains(&x.id)).map(|x| (x.id, x)).collect();
        let up_sp: BTreeMap<_, _> = m.upsert_spans.iter().filter(|x| !del_b.contains(&x.book_id) && !del_sp.contains(&x.id)).map(|x| (x.id, x)).collect();
        let book_exists = |id: &dom::BookId| before.books.contains_key(id) || before.book_directory.contains_key(id);
        for (entity, sent) in &plan.sentinel_renames {
            match *entity {
                sk::EntityRef::Group(gid) => { let q = pm::BookGroupRecord::filter_by_id(sc::DbGroupId::from(gid)).update().name(sent.as_str()); if up_g.get(&gid).is_some_and(|g| before.groups.get(&gid).is_some_and(|o| o.parent_id != g.parent_id)) { q.parent_id(None::<sc::DbGroupId>).exec(&mut *tx).await?; } else { q.exec(&mut *tx).await?; } }
                sk::EntityRef::Tag(tid) => { let q = pm::TagDefinitionRecord::filter_by_id(sc::DbTagId::from(tid)).update().name(sent.as_str()); if up_t.get(&tid).is_some_and(|t| before.tags.get(&tid).is_some_and(|o| o.parent_id != t.parent_id)) { q.parent_id(None::<sc::DbTagId>).exec(&mut *tx).await?; } else { q.exec(&mut *tx).await?; } }
                sk::EntityRef::Book(bid) => { let q = pm::BookRecord::filter_by_id(sc::DbBookId::from(bid)).update().title(sent.as_str()); let og = before.books.get(&bid).map(|o| o.group_id).or_else(|| before.book_directory.get(&bid).map(|(g, _)| *g)); if up_b.get(&bid).is_some_and(|b| og.is_some_and(|g| g != b.group_id)) { q.group_id(None::<sc::DbGroupId>).exec(&mut *tx).await?; } else { q.exec(&mut *tx).await?; } }
                sk::EntityRef::Bookmark(_) | sk::EntityRef::Span(_) => {}
            }
        }
        let (db_b, db_sp, db_bm, db_t): (Vec<_>, Vec<_>, Vec<_>, Vec<_>) = (del_b.iter().copied().map(sc::DbBookId::from).collect(), del_sp.iter().copied().map(sc::DbSpanId::from).collect(), del_bm.iter().copied().map(sc::DbBookmarkId::from).collect(), del_t.iter().copied().map(sc::DbTagId::from).collect());
        del_in!(tx, pm::BookSpanSectionRecord, book_id, &db_b, sz); del_in!(tx, pm::BookSpanSectionRecord, span_id, &db_sp, sz);
        del_in!(tx, pm::BookSpanRecord, book_id, &db_b, sz); del_in!(tx, pm::BookSpanRecord, id, &db_sp, sz);
        del_in!(tx, pm::BookBookmarkRecord, book_id, &db_b, sz); del_in!(tx, pm::BookBookmarkRecord, id, &db_bm, sz);
        del_in!(tx, pm::BookTagRecord, book_id, &db_b, sz); del_in!(tx, pm::BookTagRecord, tag_id, &db_t, sz);
        for &(bid, tid) in &del_bt { pm::BookTagRecord::filter_by_book_id_and_tag_id(sc::DbBookId::from(bid), sc::DbTagId::from(tid)).delete().exec(&mut *tx).await?; }
        del_in!(tx, pm::BookMetadataRecord, book_id, &db_b, sz); del_in!(tx, pm::BookRecord, id, &db_b, sz);
        for c in &plan.leaf_to_root_group_deletes { for b in split_dep(c, |id| before.groups.get(&id).and_then(|g| g.parent_id), true) { let ids: Vec<_> = b.into_iter().map(sc::DbGroupId::from).collect(); del_in!(tx, pm::BookGroupRecord, id, &ids, sz); } }
        for c in &plan.leaf_to_root_tag_deletes { for b in split_dep(c, |id| before.tags.get(&id).and_then(|t| t.parent_id), true) { let ids: Vec<_> = b.into_iter().map(sc::DbTagId::from).collect(); del_in!(tx, pm::TagDefinitionRecord, id, &ids, sz); } }
        for c in &plan.root_to_leaf_group_inserts { for b in split_dep(c, |id| up_g.get(&id).and_then(|g| g.parent_id), false) { let items: Vec<_> = b.iter().filter_map(|id| up_g.get(id).copied()).collect(); ins_many!(tx, pm::BookGroupRecord, &items, sz, |g| set_row!(group, pm::BookGroupRecord::create().id(sc::DbGroupId::from(g.id)), g)); } }
        for c in &plan.root_to_leaf_tag_inserts { for b in split_dep(c, |id| up_t.get(&id).and_then(|t| t.parent_id), false) { let items: Vec<_> = b.iter().filter_map(|id| up_t.get(id).copied()).collect(); ins_many!(tx, pm::TagDefinitionRecord, &items, sz, |t| set_row!(tag, pm::TagDefinitionRecord::create().id(sc::DbTagId::from(t.id)), t)); } }
        let nb: Vec<_> = up_b.values().copied().filter(|b| !book_exists(&b.id)).collect(); ins_many!(tx, pm::BookRecord, &nb, sz, |b| set_row!(book, pm::BookRecord::create().id(sc::DbBookId::from(b.id)), b));
        let nm: Vec<_> = up_m.iter().filter(|(id, _)| !before.book_metadata.contains_key(id)).map(|(id, v)| (*id, *v)).collect(); ins_many!(tx, pm::BookMetadataRecord, &nm, sz, |x| set_row!(meta, pm::BookMetadataRecord::create().book_id(sc::DbBookId::from(x.0)), x.1));
        let nbt: Vec<_> = up_bt.values().copied().filter(|x| !before.book_tags.contains_key(&(x.book_id, x.tag_id))).collect(); ins_many!(tx, pm::BookTagRecord, &nbt, sz, |x| set_row!(btag, pm::BookTagRecord::create().book_id(sc::DbBookId::from(x.book_id)).tag_id(sc::DbTagId::from(x.tag_id)), x));
        let nbm: Vec<_> = up_bm.values().copied().filter(|x| !before.bookmarks.contains_key(&x.id)).collect(); ins_many!(tx, pm::BookBookmarkRecord, &nbm, sz, |x| set_row!(bm, pm::BookBookmarkRecord::create().id(sc::DbBookmarkId::from(x.id)), x));
        let nsp: Vec<_> = up_sp.values().copied().filter(|x| !before.spans.contains_key(&x.id)).collect(); ins_many!(tx, pm::BookSpanRecord, &nsp, sz, |x| set_row!(span, pm::BookSpanRecord::create().id(sc::DbSpanId::from(x.id)), x));
        ins_span_sections(tx, &nsp, sz).await?;
        for g in up_g.values().filter(|g| before.groups.contains_key(&g.id)) { set_row!(group, pm::BookGroupRecord::filter_by_id(sc::DbGroupId::from(g.id)).update(), g).exec(&mut *tx).await?; }
        for t in up_t.values().filter(|t| before.tags.contains_key(&t.id)) { set_row!(tag, pm::TagDefinitionRecord::filter_by_id(sc::DbTagId::from(t.id)).update(), t).exec(&mut *tx).await?; }
        for b in up_b.values().filter(|b| book_exists(&b.id)) { set_row!(book, pm::BookRecord::filter_by_id(sc::DbBookId::from(b.id)).update(), b).exec(&mut *tx).await?; }
        let renames: BTreeMap<_, _> = m
            .rename_books_title_only
            .iter()
            .filter(|(id, new_title)| {
                if del_b.contains(id) || up_b.contains_key(id) {
                    return false;
                }
                let old_title = before
                    .books
                    .get(id)
                    .map(|b| &b.title)
                    .or_else(|| before.book_directory.get(id).map(|(_, t)| t));
                old_title != Some(new_title)
            })
            .map(|(id, t)| (*id, t))
            .collect();
        for (bid, title) in renames { pm::BookRecord::filter_by_id(sc::DbBookId::from(bid)).update().title(title.as_str()).exec(&mut *tx).await?; }
        for (bid, meta) in up_m.iter().filter(|(id, _)| before.book_metadata.contains_key(id)) { set_row!(meta, pm::BookMetadataRecord::filter_by_book_id(sc::DbBookId::from(*bid)).update(), meta).exec(&mut *tx).await?; }
        for x in up_bt.values().filter(|x| before.book_tags.contains_key(&(x.book_id, x.tag_id))) { set_row!(btag, pm::BookTagRecord::filter_by_book_id_and_tag_id(sc::DbBookId::from(x.book_id), sc::DbTagId::from(x.tag_id)).update(), x).exec(&mut *tx).await?; }
        for x in up_bm.values().filter(|x| before.bookmarks.contains_key(&x.id)) { set_row!(bm, pm::BookBookmarkRecord::filter_by_id(sc::DbBookmarkId::from(x.id)).update(), x).exec(&mut *tx).await?; }
        let usp: Vec<_> = up_sp.values().copied().filter(|x| before.spans.contains_key(&x.id)).collect();
        for x in &usp { set_row!(span, pm::BookSpanRecord::filter_by_id(sc::DbSpanId::from(x.id)).update(), x).exec(&mut *tx).await?; }
        let usids: Vec<_> = usp.iter().map(|x| sc::DbSpanId::from(x.id)).collect();
        del_in!(tx, pm::BookSpanSectionRecord, span_id, &usids, sz); ins_span_sections(tx, &usp, sz).await?;
    }
    let (mut cs, mut ce) = (Vec::new(), Vec::new());
    for &sc_item in &effect.hlc_delta.cleared_scopes {
        match sc_item {
            sk::AttrClearScope::BookSlice(bid) => cs.push(book_scope(bid)),
            sk::AttrClearScope::TagOwnAttrs(tid) => ce.push(format!("tag:{}", tid.into_inner())),
            sk::AttrClearScope::Annotation { book_id, annotation_id } => ce.push(ann_scope(book_id, annotation_id)),
        }
    }
    del_in!(tx, pm::AttrHlcRecord, slice_scope, &cs, sz); del_in!(tx, pm::AttrHlcRecord, entity_scope, &ce, sz);
    let up_hlc: BTreeMap<_, _> = effect.hlc_delta.upserted.iter().copied().collect();
    let mut hrows = Vec::with_capacity(up_hlc.len());
    for (k, h) in up_hlc { let (s, e) = attr_scopes(k); hrows.push((ejson(&k, "attr_key")?, s, e, sc::DbHlc::from(h))); }
    for c in hrows.chunks(sz) {
        let keys: Vec<_> = c.iter().map(|x| x.0.clone()).collect();
        del_in!(tx, pm::AttrHlcRecord, attr_key, &keys, sz);
        ins_many!(tx, pm::AttrHlcRecord, c, sz, |x| pm::AttrHlcRecord::create().attr_key(x.0.as_str()).slice_scope(x.1.as_str()).entity_scope(x.2.as_str()).hlc(x.3.clone()));
    }
    let rem_g: Vec<_> = effect.tombstone_delta.removed_rich_groups.iter().map(|g| format!("rich_group:{}", g.into_inner())).collect();
    del_in!(tx, pm::TombstoneRecord, tombstone_key, &rem_g, sz);
    let up_t: Vec<_> = effect.tombstone_delta.upserted.iter().map(|t| (tomb_key(t), t)).collect::<BTreeMap<_, _>>().into_iter().collect();
    for c in up_t.chunks(sz) {
        let keys: Vec<_> = c.iter().map(|x| x.0.clone()).collect();
        del_in!(tx, pm::TombstoneRecord, tombstone_key, &keys, sz);
        let mut cm = pm::TombstoneRecord::create_many();
        for (key, ts) in c {
            let (ss, eid, pbid, dhlc, ln, lp, lc, lu, la, lat) = match ts {
                sk::Tombstone::Book { book_id, deleted_hlc } => (book_scope(*book_id), book_id.into_inner().to_string(), None, *deleted_hlc, None, None, None, None, None, None),
                sk::Tombstone::RichGroup(rg) => ("group_tree".to_owned(), rg.group_id.into_inner().to_string(), None, rg.deleted_hlc, Some(rg.last_name.as_str().to_owned()), rg.last_parent_id.map(|id| id.into_inner().to_string()), Some(sc::DbTimestamp::from(rg.last_created_at)), Some(sc::DbTimestamp::from(rg.last_updated_at)), Some(rg.last_archive_state.is_archived()), rg.last_archive_state.archived_at().map(sc::DbTimestamp::from)),
                sk::Tombstone::Tag(t) => ("tag_tree".to_owned(), t.tag_id.into_inner().to_string(), None, t.deleted_hlc, None, t.last_parent_id.map(|id| id.into_inner().to_string()), None, None, None, None),
                sk::Tombstone::Annotation { book_id, annotation_id, deleted_hlc } => (book_scope(*book_id), ejson(annotation_id, "entity_id")?, Some(sc::DbBookId::from(*book_id)), *deleted_hlc, None, None, None, None, None, None),
            };
            cm = cm.item(pm::TombstoneRecord::create().tombstone_key(key.as_str()).kind(sc::DbTombstoneKind::from(*ts)).slice_scope(ss).entity_id(eid).parent_book_id(pbid).deleted_hlc(sc::DbHlc::from(dhlc)).last_name(ln).last_parent_id(lp).last_created_at(lc).last_updated_at(lu).last_archived(la).last_archived_at(lat));
        }
        cm.exec(&mut *tx).await?;
    }
    Ok(())
}
