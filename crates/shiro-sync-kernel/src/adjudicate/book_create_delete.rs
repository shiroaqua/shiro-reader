use std::collections::BTreeMap;

use shiro_domain::{
    ArchiveState, BookId, BookSnapshot, BookTitle, BookType, BookmarkId, ContentHash, EntityRef,
    FileSize, GroupId, PageCount, SpanId, TagId,
};
use shiro_error_catalog::CatalogMappedError;
use shiro_protocol::{AttrKey, CommandEnvelope, Hlc, Tombstone};

use super::group_resurrect::resurrect_group_chain;
use super::name_split::{bump_updated_at, has_reserved_prefix, resolve_name_collision};
use crate::{
    AdjudicationOutcome, AttrClearScope, AttrHlcMap, CasLookup, DomainSliceSnapshot, HlcDelta,
    ReconciliationKind, RejectionReason, SliceMutation, StateTransitionEffect, TombstoneDelta,
    TombstoneSet,
};

#[derive(Clone, Copy)]
pub(super) struct BookCtx<'a> {
    pub(super) snapshot: &'a DomainSliceSnapshot,
    pub(super) attr_hlc: &'a AttrHlcMap,
    pub(super) tombstones: &'a TombstoneSet,
    pub(super) env: &'a CommandEnvelope,
}

#[derive(Clone, Copy)]
pub(super) struct AddBookInput<'a> {
    pub(super) book_id: BookId,
    pub(super) file_hash: ContentHash,
    pub(super) book_type: BookType,
    pub(super) file_size: FileSize,
    pub(super) page_count: PageCount,
    pub(super) title: &'a BookTitle,
    pub(super) group_id: Option<GroupId>,
}

pub(super) type BookTitleSplit = (BookTitle, Vec<(BookId, BookTitle)>, bool);

fn parse_book_title(raw: String) -> Result<BookTitle, RejectionReason> {
    BookTitle::parse(raw)
        .map_err(|err| RejectionReason::InvalidCommandPayload { code: err.error_code() })
}

fn reject(reason: RejectionReason) -> AdjudicationOutcome {
    AdjudicationOutcome::HardRejection(reason)
}

fn absorb(kind: ReconciliationKind) -> AdjudicationOutcome {
    AdjudicationOutcome::SemanticReconciliation { kind, effect: None }
}

fn reconcile(kind: ReconciliationKind, effect: StateTransitionEffect) -> AdjudicationOutcome {
    AdjudicationOutcome::SemanticReconciliation { kind, effect: Some(effect) }
}

/// Rule G-7(2) / Rule D-4(1): Resolve same-group book title collision using `book_directory`
/// as single source of truth for live bystanders; shifted bystanders emit pure title-only renames.
pub(super) fn resolve_book_title_in_group(
    book_id: BookId,
    title_hlc: Hlc,
    requested_title: &str,
    target_group: Option<GroupId>,
    snapshot: &DomainSliceSnapshot,
    attr_hlc: &AttrHlcMap,
) -> Result<BookTitleSplit, RejectionReason> {
    let mut sibling_map: BTreeMap<BookId, &str> = snapshot
        .book_directory
        .iter()
        .filter(|&(&id, (gid, _))| id != book_id && *gid == target_group)
        .map(|(&id, (_, dir_title))| (id, dir_title.as_str()))
        .collect();
    for (&id, book) in &snapshot.books {
        if id != book_id && book.group_id == target_group && !snapshot.book_directory.contains_key(&id) {
            sibling_map.insert(id, book.title.as_str());
        }
    }
    let siblings: Vec<(BookId, Hlc, String)> = sibling_map
        .into_iter()
        .map(|(id, title)| (id, attr_hlc.get(AttrKey::BookTitle(id)).unwrap_or(Hlc::ZERO), title.to_owned()))
        .collect();
    let split = resolve_name_collision(book_id, title_hlc, requested_title, &siblings);
    let final_title = parse_book_title(split.target_name)?;
    let mut bumped = Vec::with_capacity(split.bumped.len());
    for (other_id, raw_title) in split.bumped {
        bumped.push((other_id, parse_book_title(raw_title)?));
    }
    Ok((final_title, bumped, split.collided))
}

/// Row 1: AddBook with zero-side-effect State ③ validation prior to any resurrection or split.
pub(super) fn apply_add_book(
    ctx: BookCtx<'_>,
    cas: &impl CasLookup,
    input: AddBookInput<'_>,
) -> AdjudicationOutcome {
    if has_reserved_prefix(input.title.as_str()) {
        return reject(RejectionReason::ReservedNamePrefix);
    }
    match cas.lookup(input.file_hash) {
        Some((bt, sz)) if bt == input.book_type && sz == input.file_size => {}
        _ => return reject(RejectionReason::AssetNotInCas { hash: input.file_hash }),
    }
    let group_unknown = input.group_id.filter(|gid| {
        !ctx.snapshot.groups.contains_key(gid) && !ctx.tombstones.rich_groups.contains_key(gid)
    });
    if ctx.tombstones.books.contains_key(&input.book_id) {
        return reject(RejectionReason::AlreadyExists { entity: EntityRef::Book(input.book_id) });
    }
    if let Some(existing) = ctx.snapshot.books.get(&input.book_id) {
        if (existing.file_hash, existing.book_type, existing.file_size)
            != (input.file_hash, input.book_type, input.file_size)
        {
            return reject(RejectionReason::AlreadyExists { entity: EntityRef::Book(input.book_id) });
        }
        if let Some(gid) = group_unknown {
            return reject(RejectionReason::EntityNotFound { entity: EntityRef::Group(gid) });
        }
        return absorb(ReconciliationKind::IdempotentNoop);
    }
    if let Some(gid) = group_unknown {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Group(gid) });
    }

    let (final_title, bumped, collided) = match resolve_book_title_in_group(
        input.book_id, ctx.env.hlc, input.title.as_str(), input.group_id, ctx.snapshot, ctx.attr_hlc,
    ) {
        Ok(res) => res,
        Err(reason) => return reject(reason),
    };

    let (mut removed_rich, mut upserted_groups) = (Vec::new(), BTreeMap::new());
    let resurrected = match input.group_id {
        Some(gid) if ctx.tombstones.rich_groups.contains_key(&gid) => {
            let mut working = ctx.snapshot.groups.clone();
            resurrect_group_chain(
                gid, &mut working, ctx.attr_hlc, &ctx.tombstones.rich_groups,
                &mut removed_rich, &mut upserted_groups,
            )
        }
        _ => false,
    };

    let book = BookSnapshot {
        id: input.book_id,
        group_id: input.group_id,
        file_hash: input.file_hash,
        book_type: input.book_type,
        file_size: input.file_size,
        page_count: input.page_count,
        title: final_title,
        archive_state: ArchiveState::Active,
        created_at: ctx.env.occurred_at,
        updated_at: ctx.env.occurred_at,
    };
    let h = ctx.env.hlc;
    let effect = StateTransitionEffect {
        slice_delta: Some(SliceMutation {
            upsert_books: vec![book],
            rename_books_title_only: bumped,
            upsert_groups: upserted_groups.into_values().collect(),
            ..Default::default()
        }),
        hlc_delta: HlcDelta {
            upserted: vec![
                (AttrKey::BookCreate(input.book_id), h),
                (AttrKey::BookTitle(input.book_id), h),
                (AttrKey::BookGroup(input.book_id), h),
                (AttrKey::BookArchive(input.book_id), h),
            ],
            cleared_scopes: Vec::new(),
        },
        tombstone_delta: TombstoneDelta { upserted: Vec::new(), removed_rich_groups: removed_rich },
    };
    if resurrected {
        reconcile(ReconciliationKind::GroupResurrection, effect)
    } else if collided {
        reconcile(ReconciliationKind::NameSplit, effect)
    } else {
        AdjudicationOutcome::OrthogonalMerge(effect)
    }
}

/// Row 2: SetBookTitle with LWW guard, same-group collision split, and bystander isolation.
pub(super) fn apply_set_book_title(ctx: BookCtx<'_>, book_id: BookId, title: &BookTitle) -> AdjudicationOutcome {
    if has_reserved_prefix(title.as_str()) {
        return reject(RejectionReason::ReservedNamePrefix);
    }
    if ctx.tombstones.books.contains_key(&book_id) {
        return absorb(ReconciliationKind::DeleteWinsAbsorbed);
    }
    let Some(book) = ctx.snapshot.books.get(&book_id) else {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) });
    };
    if ctx.attr_hlc.get(AttrKey::BookTitle(book_id)).is_some_and(|cur| ctx.env.hlc <= cur) {
        return absorb(ReconciliationKind::StaleHlcAbsorbed);
    }
    let (final_title, bumped, collided) = match resolve_book_title_in_group(
        book_id, ctx.env.hlc, title.as_str(), book.group_id, ctx.snapshot, ctx.attr_hlc,
    ) {
        Ok(res) => res,
        Err(reason) => return reject(reason),
    };
    let mut updated = book.clone();
    updated.title = final_title;
    updated.updated_at = bump_updated_at(ctx.env.occurred_at, book.created_at, book.updated_at);
    let effect = StateTransitionEffect {
        slice_delta: Some(SliceMutation {
            upsert_books: vec![updated],
            rename_books_title_only: bumped,
            ..Default::default()
        }),
        hlc_delta: HlcDelta {
            upserted: vec![(AttrKey::BookTitle(book_id), ctx.env.hlc)],
            cleared_scopes: Vec::new(),
        },
        tombstone_delta: TombstoneDelta::default(),
    };
    if collided { reconcile(ReconciliationKind::NameSplit, effect) } else { AdjudicationOutcome::OrthogonalMerge(effect) }
}

/// Row 5: ArchiveBook visibility toggle with LWW guard and monotonic timestamps.
pub(super) fn apply_archive_book(ctx: BookCtx<'_>, book_id: BookId, archived: bool) -> AdjudicationOutcome {
    if ctx.tombstones.books.contains_key(&book_id) {
        return absorb(ReconciliationKind::DeleteWinsAbsorbed);
    }
    let Some(book) = ctx.snapshot.books.get(&book_id) else {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) });
    };
    if ctx.attr_hlc.get(AttrKey::BookArchive(book_id)).is_some_and(|cur| ctx.env.hlc <= cur) {
        return absorb(ReconciliationKind::StaleHlcAbsorbed);
    }
    let mut updated = book.clone();
    updated.archive_state = if archived {
        ArchiveState::Archived { archived_at: ctx.env.occurred_at.max(book.created_at) }
    } else {
        ArchiveState::Active
    };
    updated.updated_at = bump_updated_at(ctx.env.occurred_at, book.created_at, book.updated_at);
    AdjudicationOutcome::OrthogonalMerge(StateTransitionEffect {
        slice_delta: Some(SliceMutation { upsert_books: vec![updated], ..Default::default() }),
        hlc_delta: HlcDelta {
            upserted: vec![(AttrKey::BookArchive(book_id), ctx.env.hlc)],
            cleared_scopes: Vec::new(),
        },
        tombstone_delta: TombstoneDelta::default(),
    })
}

/// Row 6: DeleteBook cascading child rows, clearing BookSlice HLCs, and advancing tombstone HLC.
pub(super) fn apply_delete_book(ctx: BookCtx<'_>, book_id: BookId) -> AdjudicationOutcome {
    if let Some(&old_hlc) = ctx.tombstones.books.get(&book_id) {
        let effect = (ctx.env.hlc > old_hlc).then(|| StateTransitionEffect {
            slice_delta: None,
            hlc_delta: HlcDelta::default(),
            tombstone_delta: TombstoneDelta {
                upserted: vec![Tombstone::Book { book_id, deleted_hlc: ctx.env.hlc }],
                removed_rich_groups: Vec::new(),
            },
        });
        return AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect };
    }
    if !ctx.snapshot.books.contains_key(&book_id) {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) });
    }
    let delete_book_tags: Vec<(BookId, TagId)> =
        ctx.snapshot.book_tags.keys().copied().filter(|&(bid, _)| bid == book_id).collect();
    let delete_bookmarks: Vec<BookmarkId> =
        ctx.snapshot.bookmarks.iter().filter(|(_, bm)| bm.book_id == book_id).map(|(&id, _)| id).collect();
    let delete_spans: Vec<SpanId> =
        ctx.snapshot.spans.iter().filter(|(_, sp)| sp.book_id == book_id).map(|(&id, _)| id).collect();
    AdjudicationOutcome::OrthogonalMerge(StateTransitionEffect {
        slice_delta: Some(SliceMutation {
            delete_books: vec![book_id],
            delete_book_tags,
            delete_bookmarks,
            delete_spans,
            ..Default::default()
        }),
        hlc_delta: HlcDelta { upserted: Vec::new(), cleared_scopes: vec![AttrClearScope::BookSlice(book_id)] },
        tombstone_delta: TombstoneDelta {
            upserted: vec![Tombstone::Book { book_id, deleted_hlc: ctx.env.hlc }],
            removed_rich_groups: Vec::new(),
        },
    })
}
