use std::collections::BTreeMap;

use shiro_domain::{BookId, BookMetadataSnapshot, DomainError, EntityRef, GroupId, MAX_BOOK_AUTHORS};
use shiro_error_catalog::CatalogMappedError;
use shiro_protocol::{AttrKey, BookMetadataFieldPatch, Hlc};

use super::book_create_delete::{BookCtx, resolve_book_title_in_group};
use super::group_resurrect::resurrect_group_chain;
use super::name_split::bump_updated_at;
use crate::{
    AdjudicationOutcome, HlcDelta, ReconciliationKind, RejectionReason, SliceMutation,
    StateTransitionEffect, TombstoneDelta,
};

fn reject(reason: RejectionReason) -> AdjudicationOutcome {
    AdjudicationOutcome::HardRejection(reason)
}

fn absorb(kind: ReconciliationKind) -> AdjudicationOutcome {
    AdjudicationOutcome::SemanticReconciliation { kind, effect: None }
}

fn reconcile(kind: ReconciliationKind, effect: StateTransitionEffect) -> AdjudicationOutcome {
    AdjudicationOutcome::SemanticReconciliation { kind, effect: Some(effect) }
}

fn metadata_attr_key(book_id: BookId, patch: &BookMetadataFieldPatch) -> AttrKey {
    match patch {
        BookMetadataFieldPatch::Subtitle(_) => AttrKey::BookSubtitle(book_id),
        BookMetadataFieldPatch::Authors(_) => AttrKey::BookAuthors(book_id),
        BookMetadataFieldPatch::Publisher(_) => AttrKey::BookPublisher(book_id),
        BookMetadataFieldPatch::PublishedDate(_) => AttrKey::BookPublishedDate(book_id),
        BookMetadataFieldPatch::Language(_) => AttrKey::BookLanguage(book_id),
        BookMetadataFieldPatch::Description(_) => AttrKey::BookDescription(book_id),
        BookMetadataFieldPatch::Identifier(_) => AttrKey::BookIdentifier(book_id),
    }
}

fn apply_metadata_patch(meta: &mut BookMetadataSnapshot, patch: &BookMetadataFieldPatch) {
    match patch {
        BookMetadataFieldPatch::Subtitle(val) => meta.subtitle = val.clone(),
        BookMetadataFieldPatch::Authors(val) => meta.authors = val.clone(),
        BookMetadataFieldPatch::Publisher(val) => meta.publisher = val.clone(),
        BookMetadataFieldPatch::PublishedDate(val) => meta.published_date = *val,
        BookMetadataFieldPatch::Language(val) => meta.language = val.clone(),
        BookMetadataFieldPatch::Description(val) => meta.description = val.clone(),
        BookMetadataFieldPatch::Identifier(val) => meta.identifier = val.clone(),
    }
}

/// Row 3: SetBookMetadata with static author-count guard, 7-field orthogonal LWW,
/// zero archive write-lock, and monotonic `updated_at` advancement.
pub(super) fn apply_set_book_metadata(
    ctx: BookCtx<'_>,
    book_id: BookId,
    patch: &BookMetadataFieldPatch,
) -> AdjudicationOutcome {
    if let BookMetadataFieldPatch::Authors(authors) = patch
        && authors.len() > MAX_BOOK_AUTHORS
    {
        return reject(RejectionReason::InvalidCommandPayload {
            code: DomainError::InvalidBookMetadata { field: "authors" }.error_code(),
        });
    }
    if ctx.tombstones.books.contains_key(&book_id) {
        return absorb(ReconciliationKind::DeleteWinsAbsorbed);
    }
    let Some(book) = ctx.snapshot.books.get(&book_id) else {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) });
    };
    let key = metadata_attr_key(book_id, patch);
    if ctx.attr_hlc.get(key).is_some_and(|cur| ctx.env.hlc <= cur) {
        return absorb(ReconciliationKind::StaleHlcAbsorbed);
    }

    let mut meta = match ctx.snapshot.book_metadata.get(&book_id) {
        Some(existing) => existing.clone(),
        None => BookMetadataSnapshot::default(),
    };
    apply_metadata_patch(&mut meta, patch);

    let mut updated_book = book.clone();
    updated_book.updated_at = bump_updated_at(ctx.env.occurred_at, book.created_at, book.updated_at);

    AdjudicationOutcome::OrthogonalMerge(StateTransitionEffect {
        slice_delta: Some(SliceMutation {
            upsert_books: vec![updated_book],
            upsert_book_metadata: vec![(book_id, meta)],
            ..Default::default()
        }),
        hlc_delta: HlcDelta {
            upserted: vec![(key, ctx.env.hlc)],
            cleared_scopes: Vec::new(),
        },
        tombstone_delta: TombstoneDelta::default(),
    })
}

/// Row 4: MoveBook with zero-side-effect dual-end State ③ guards, Rule G-8(2) rich-group
/// resurrection, and Rule G-7(2) title collision using preserved `BookTitle(B)` HLC.
pub(super) fn apply_move_book(
    ctx: BookCtx<'_>,
    book_id: BookId,
    group_id: Option<GroupId>,
) -> AdjudicationOutcome {
    if !ctx.snapshot.books.contains_key(&book_id) && !ctx.tombstones.books.contains_key(&book_id) {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) });
    }
    if let Some(gid) = group_id
        && !ctx.snapshot.groups.contains_key(&gid)
        && !ctx.tombstones.rich_groups.contains_key(&gid)
    {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Group(gid) });
    }
    if ctx.tombstones.books.contains_key(&book_id) {
        return absorb(ReconciliationKind::DeleteWinsAbsorbed);
    }
    let Some(book) = ctx.snapshot.books.get(&book_id) else {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) });
    };
    if ctx.attr_hlc.get(AttrKey::BookGroup(book_id)).is_some_and(|cur| ctx.env.hlc <= cur) {
        return absorb(ReconciliationKind::StaleHlcAbsorbed);
    }

    let preserved_title_hlc = ctx.attr_hlc.get(AttrKey::BookTitle(book_id)).unwrap_or(Hlc::ZERO);
    let (final_title, bumped, collided) = match resolve_book_title_in_group(
        book_id,
        preserved_title_hlc,
        book.title.as_str(),
        group_id,
        ctx.snapshot,
        ctx.attr_hlc,
    ) {
        Ok(res) => res,
        Err(reason) => return reject(reason),
    };

    let (mut removed_rich, mut upserted_groups) = (Vec::new(), BTreeMap::new());
    let resurrected = match group_id {
        Some(gid) if ctx.tombstones.rich_groups.contains_key(&gid) => {
            let mut working_groups = ctx.snapshot.groups.clone();
            resurrect_group_chain(
                gid,
                &mut working_groups,
                ctx.attr_hlc,
                &ctx.tombstones.rich_groups,
                &mut removed_rich,
                &mut upserted_groups,
            )
        }
        _ => false,
    };

    let mut updated_book = book.clone();
    updated_book.group_id = group_id;
    updated_book.title = final_title;
    updated_book.updated_at = bump_updated_at(ctx.env.occurred_at, book.created_at, book.updated_at);

    let effect = StateTransitionEffect {
        slice_delta: Some(SliceMutation {
            upsert_books: vec![updated_book],
            rename_books_title_only: bumped,
            upsert_groups: upserted_groups.into_values().collect(),
            ..Default::default()
        }),
        hlc_delta: HlcDelta {
            upserted: vec![(AttrKey::BookGroup(book_id), ctx.env.hlc)],
            cleared_scopes: Vec::new(),
        },
        tombstone_delta: TombstoneDelta {
            upserted: Vec::new(),
            removed_rich_groups: removed_rich,
        },
    };
    if resurrected {
        reconcile(ReconciliationKind::GroupResurrection, effect)
    } else if collided {
        reconcile(ReconciliationKind::NameSplit, effect)
    } else {
        AdjudicationOutcome::OrthogonalMerge(effect)
    }
}
