use std::{collections::{HashMap, HashSet}, num::NonZeroUsize};

use domain::{ArchiveState, BookId, BookProgression, GroupId, SectionKey, SpanId, TagId};
use sqlite_models::BookAuthorsView;
use error_catalog::ErrorCode;
use sqlite_models::{
    DbError, PersistedScalarError,
    client_meta_models::{ConflictInboxRecord, PendingHistoricalCasRecord},
    scalars::{DbBookAuthors, DbBookId, DbBookType, DbContentHash, DbFileSize, DbGroupId, DbPageCount, DbTagId, DbTimestamp},
    work_models,
};
use toasty::stmt::{List, Query};

use crate::db::projections::{
    BookDetailView, BookSpanItemView, BookTagBindingView, BookmarkItemView, BookshelfCardView,
    ConflictInboxItemView, GroupTreeNodeView, PendingHistoricalCasView, TagTreeNodeView,
};

type BookCardRow = (DbBookId, Option<DbGroupId>, DbContentHash, DbBookType, DbFileSize, DbPageCount, String, bool, Option<DbTimestamp>, DbTimestamp, DbTimestamp);
type BookTagRow = (DbBookId, DbTagId, Option<String>, DbTimestamp, DbTimestamp);

fn compute_effective_archived(groups: &HashMap<GroupId, (Option<GroupId>, bool)>) -> HashMap<GroupId, bool> {
    let mut cache = HashMap::with_capacity(groups.len());
    for &start_id in groups.keys() {
        if cache.contains_key(&start_id) { continue; }
        let (mut chain, mut visited, mut cur, mut eff) = (Vec::new(), HashSet::new(), Some(start_id), false);
        while let Some(gid) = cur {
            if let Some(&cached) = cache.get(&gid) { eff = cached; break; }
            if !visited.insert(gid) { break; }
            let Some(&(parent_id, archived)) = groups.get(&gid) else { break; };
            chain.push((gid, archived));
            if archived { eff = true; break; }
            cur = parent_id;
        }
        for (gid, archived) in chain.into_iter().rev() {
            eff = archived || eff;
            cache.insert(gid, eff);
        }
    }
    cache
}

fn decode_archive_state(archived: bool, archived_at: Option<DbTimestamp>) -> Result<ArchiveState, DbError> {
    match (archived, archived_at) {
        (false, None) => Ok(ArchiveState::Active),
        (true, Some(ts)) => Ok(ArchiveState::Archived { archived_at: ts.into() }),
        (true, None) => Err(PersistedScalarError::InvalidDomainValue { column: "archived_at", reason: "archived row missing archived_at".into() }.into()),
        (false, Some(_)) => Err(PersistedScalarError::InvalidDomainValue { column: "archived_at", reason: "active row has unexpected archived_at".into() }.into()),
    }
}

fn decode_progression(raw: Option<f64>) -> Result<Option<BookProgression>, DbError> {
    raw.map(|v| BookProgression::try_new(v).map_err(|err| {
        DbError::PersistedScalar(PersistedScalarError::InvalidDomainValue { column: "progression", reason: err.to_string() })
    })).transpose()
}

fn project_book_cards(q: Query<List<work_models::BookRecord>>) -> Query<List<BookCardRow>> {
    use work_models::BookRecord as B;
    q.select((B::fields().id(), B::fields().group_id(), B::fields().file_hash(), B::fields().book_type(), B::fields().file_size(), B::fields().page_count(), B::fields().title(), B::fields().archived(), B::fields().archived_at(), B::fields().created_at(), B::fields().updated_at()))
}

fn project_book_tags(q: Query<List<work_models::BookTagRecord>>) -> Query<List<BookTagRow>> {
    use work_models::BookTagRecord as BT;
    q.select((BT::fields().book_id(), BT::fields().tag_id(), BT::fields().value(), BT::fields().created_at(), BT::fields().updated_at()))
}

fn build_book_card(row: BookCardRow, meta: Option<(Option<String>, DbBookAuthors)>, effective_archived: bool) -> Result<BookshelfCardView, DbError> {
    let (id, group_id, file_hash, book_type, file_size, page_count, title, archived, archived_at, created_at, updated_at) = row;
    let (subtitle, authors) = match meta {
        Some((subtitle, db_authors)) => (subtitle, db_authors.try_into_view()?),
        None => (None, BookAuthorsView::default()),
    };
    Ok(BookshelfCardView {
        id: id.into(), group_id: group_id.map(Into::into), file_hash: file_hash.try_into()?,
        title, subtitle, authors, book_type: book_type.try_into()?, file_size: file_size.into(),
        page_count: page_count.into(), archive_state: decode_archive_state(archived, archived_at)?,
        effective_archived, created_at: created_at.into(), updated_at: updated_at.into(),
    })
}

fn map_book_tag_binding((book_id, tag_id, value, created_at, updated_at): BookTagRow) -> BookTagBindingView {
    BookTagBindingView { book_id: book_id.into(), tag_id: tag_id.into(), value, created_at: created_at.into(), updated_at: updated_at.into() }
}

async fn load_group_effective_archived(tx: &mut toasty::Transaction<'_>) -> Result<HashMap<GroupId, bool>, DbError> {
    use work_models::BookGroupRecord as G;
    let rows = G::all().select((G::fields().id(), G::fields().parent_id(), G::fields().archived())).exec(tx).await?;
    let groups = rows.into_iter().map(|(id, p, a)| (id.into(), (p.map(Into::into), a))).collect();
    Ok(compute_effective_archived(&groups))
}

pub(crate) async fn select_bookshelf_cards_impl(tx: &mut toasty::Transaction<'_>, archived_only: bool) -> Result<Vec<BookshelfCardView>, DbError> {
    use work_models::{BookMetadataRecord as M, BookRecord as B};
    let group_eff = load_group_effective_archived(tx).await?;
    let meta_rows = M::all().select((M::fields().book_id(), M::fields().subtitle(), M::fields().authors())).exec(tx).await?;
    let mut meta_map: HashMap<BookId, (Option<String>, DbBookAuthors)> =
        meta_rows.into_iter().map(|(id, sub, authors)| (id.into(), (sub, authors))).collect();
    let book_rows = project_book_cards(Query::<List<B>>::all().order_by(B::fields().id().asc())).exec(tx).await?;
    let mut cards = Vec::with_capacity(book_rows.len());
    for row in book_rows {
        let book_id: BookId = row.0.into();
        let eff = row.7 || row.1.is_some_and(|gid| matches!(group_eff.get(&gid.into()), Some(&true)));
        if eff == archived_only {
            cards.push(build_book_card(row, meta_map.remove(&book_id), eff)?);
        }
    }
    Ok(cards)
}

pub(crate) async fn select_group_tree_impl(tx: &mut toasty::Transaction<'_>) -> Result<Vec<GroupTreeNodeView>, DbError> {
    use work_models::{BookGroupRecord as G, BookRecord as B};
    let rows = G::all().order_by(G::fields().id().asc())
        .select((G::fields().id(), G::fields().parent_id(), G::fields().name(), G::fields().archived(), G::fields().archived_at(), G::fields().created_at(), G::fields().updated_at()))
        .exec(tx).await?;
    let mut direct_counts: HashMap<GroupId, u64> = HashMap::new();
    for gid in B::all().select(B::fields().group_id()).exec(tx).await?.into_iter().flatten() {
        *direct_counts.entry(gid.into()).or_insert(0) += 1;
    }
    let groups_map: HashMap<GroupId, (Option<GroupId>, bool)> =
        rows.iter().map(|(id, p, _, a, _, _, _)| ((*id).into(), (p.map(Into::into), *a))).collect();
    let group_eff = compute_effective_archived(&groups_map);
    rows.into_iter().map(|(id, parent_id, name, archived, archived_at, created_at, updated_at)| {
        let gid: GroupId = id.into();
        Ok(GroupTreeNodeView {
            id: gid, parent_id: parent_id.map(Into::into), name, archive_state: decode_archive_state(archived, archived_at)?,
            effective_archived: matches!(group_eff.get(&gid), Some(&true)), direct_book_count: direct_counts.get(&gid).map_or(0, |&n| n),
            created_at: created_at.into(), updated_at: updated_at.into(),
        })
    }).collect()
}

pub(crate) async fn select_tag_tree_impl(tx: &mut toasty::Transaction<'_>) -> Result<Vec<TagTreeNodeView>, DbError> {
    use work_models::{BookTagRecord as BT, TagDefinitionRecord as T};
    let rows = T::all().order_by(T::fields().id().asc())
        .select((T::fields().id(), T::fields().parent_id(), T::fields().name(), T::fields().color(), T::fields().value_rule(), T::fields().created_at(), T::fields().updated_at()))
        .exec(tx).await?;
    let mut counts: HashMap<TagId, u64> = HashMap::new();
    for tid in BT::all().select(BT::fields().tag_id()).exec(tx).await? {
        *counts.entry(tid.into()).or_insert(0) += 1;
    }
    rows.into_iter().map(|(id, parent_id, name, color, value_rule, created_at, updated_at)| {
        let tid: TagId = id.into();
        Ok(TagTreeNodeView {
            id: tid, parent_id: parent_id.map(Into::into), name, color, value_rule: value_rule.try_into()?,
            bound_book_count: counts.get(&tid).map_or(0, |&n| n), created_at: created_at.into(), updated_at: updated_at.into(),
        })
    }).collect()
}

pub(crate) async fn select_book_detail_impl(tx: &mut toasty::Transaction<'_>, book_id: BookId) -> Result<Option<BookDetailView>, DbError> {
    use work_models::{BookMetadataRecord as M, BookRecord as B, BookTagRecord as BT};
    let db_id = DbBookId::from(book_id);
    let Some(row) = project_book_cards(Query::<List<B>>::all().filter(B::fields().id().eq(db_id))).first().exec(tx).await? else { return Ok(None); };
    let meta_row = M::all().filter(M::fields().book_id().eq(db_id))
        .select((M::fields().subtitle(), M::fields().authors(), M::fields().publisher(), M::fields().published_date(), M::fields().language(), M::fields().description(), M::fields().identifier()))
        .first().exec(tx).await?;
    let eff = if row.7 { true } else if let Some(gid) = row.1 {
        matches!(load_group_effective_archived(tx).await?.get(&gid.into()), Some(&true))
    } else { false };
    let tag_rows = project_book_tags(Query::<List<BT>>::all().filter(BT::fields().book_id().eq(db_id)).order_by(BT::fields().tag_id().asc())).exec(tx).await?;
    let (meta_card, publisher, published_date, language, description, identifier) = match meta_row {
        Some((sub, authors, pub_, date, lang, desc, ident)) => (Some((sub, authors)), pub_, date, lang, desc, ident),
        None => (None, None, None, None, None, None),
    };
    Ok(Some(BookDetailView {
        card: build_book_card(row, meta_card, eff)?, publisher, published_date, language, description, identifier,
        tags: tag_rows.into_iter().map(map_book_tag_binding).collect(),
    }))
}

pub(crate) async fn select_book_tag_index_impl(tx: &mut toasty::Transaction<'_>) -> Result<Vec<BookTagBindingView>, DbError> {
    use work_models::BookTagRecord as BT;
    let rows = project_book_tags(Query::<List<BT>>::all().order_by((BT::fields().book_id().asc(), BT::fields().tag_id().asc()))).exec(tx).await?;
    Ok(rows.into_iter().map(map_book_tag_binding).collect())
}

pub(crate) async fn select_book_bookmarks_impl(tx: &mut toasty::Transaction<'_>, book_id: BookId) -> Result<Vec<BookmarkItemView>, DbError> {
    use work_models::BookBookmarkRecord as BM;
    let rows = BM::all().filter(BM::fields().book_id().eq(DbBookId::from(book_id))).order_by(BM::fields().id().asc())
        .select((BM::fields().id(), BM::fields().book_id(), BM::fields().locator(), BM::fields().progression(), BM::fields().label(), BM::fields().created_at(), BM::fields().updated_at()))
        .exec(tx).await?;
    rows.into_iter().map(|(id, bid, locator, progression, label, created_at, updated_at)| {
        Ok(BookmarkItemView {
            id: id.into(), book_id: bid.into(), locator: locator.try_into()?, progression: decode_progression(progression)?,
            label, created_at: created_at.into(), updated_at: updated_at.into(),
        })
    }).collect()
}

pub(crate) async fn select_book_spans_impl(tx: &mut toasty::Transaction<'_>, book_id: BookId) -> Result<Vec<BookSpanItemView>, DbError> {
    use work_models::{BookSpanRecord as S, BookSpanSectionRecord as SS};
    let db_id = DbBookId::from(book_id);
    let span_rows = S::all().filter(S::fields().book_id().eq(db_id)).order_by(S::fields().id().asc())
        .select((S::fields().id(), S::fields().book_id(), S::fields().locator(), S::fields().progression(), S::fields().quote(), S::fields().appearance(), S::fields().created_at(), S::fields().updated_at()))
        .exec(tx).await?;
    let mut sections_by_span: HashMap<SpanId, Vec<SectionKey>> = HashMap::new();
    for (span_id, raw_key) in SS::all().filter(SS::fields().book_id().eq(db_id)).select((SS::fields().span_id(), SS::fields().section_key())).exec(tx).await? {
        let key: SectionKey = serde_json::from_str(&raw_key).map_err(|source| DbError::PersistedScalar(PersistedScalarError::InvalidJsonPayload { column: "section_key", source }))?;
        sections_by_span.entry(span_id.into()).or_default().push(key);
    }
    span_rows.into_iter().map(|(id, bid, locator, progression, quote, appearance, created_at, updated_at)| {
        let sid: SpanId = id.into();
        let section_keys = if let Some(mut keys) = sections_by_span.remove(&sid) { keys.sort(); keys.dedup(); keys } else { Vec::new() };
        Ok(BookSpanItemView {
            id: sid, book_id: bid.into(), locator: locator.try_into()?, progression: decode_progression(progression)?,
            quote, appearance: appearance.try_into()?, section_keys, created_at: created_at.into(), updated_at: updated_at.into(),
        })
    }).collect()
}

pub(crate) async fn select_conflict_inbox_impl(tx: &mut toasty::Transaction<'_>) -> Result<Vec<ConflictInboxItemView>, DbError> {
    type C = ConflictInboxRecord;
    let rows = C::all().order_by((C::fields().detected_at().asc(), C::fields().command_id().asc()))
        .select((C::fields().command_id(), C::fields().error_code(), C::fields().detected_at()))
        .exec(tx).await?;
    rows.into_iter().map(|(command_id, raw_code, detected_at)| {
        let error_code = ErrorCode::from_key(&raw_code).ok_or_else(|| DbError::PersistedScalar(PersistedScalarError::InvalidDomainValue {
            column: "error_code", reason: format!("unknown error_code key: {raw_code}"),
        }))?;
        Ok(ConflictInboxItemView { command_id: command_id.into(), error_code, detected_at: detected_at.into() })
    }).collect()
}

pub(crate) async fn select_pending_historical_cas_impl(tx: &mut toasty::Transaction<'_>, limit: NonZeroUsize) -> Result<Vec<PendingHistoricalCasView>, DbError> {
    type P = PendingHistoricalCasRecord;
    let rows = P::all().order_by(P::fields().book_id().asc()).limit(limit.get().min(i64::MAX as usize))
        .select((P::fields().book_id(), P::fields().file_hash(), P::fields().book_type(), P::fields().file_size()))
        .exec(tx).await?;
    rows.into_iter().map(|(book_id, file_hash, book_type, file_size)| {
        Ok(PendingHistoricalCasView { book_id: book_id.into(), file_hash: file_hash.try_into()?, book_type: book_type.try_into()?, file_size: file_size.into() })
    }).collect()
}
