use std::collections::BTreeSet;

use shiro_domain::{
    AnnotationId, BookId, BookProgression, BookSpanSnapshot, BookmarkId, BookmarkLabel,
    BookmarkLocator, BookmarkSnapshot, EntityRef, HighlightAppearance, HighlightLocator,
    SectionKey, SpanId, SpanQuote,
};
use shiro_protocol::{AttrKey, CommandEnvelope, Hlc, Tombstone};

use super::name_split::bump_updated_at;
use crate::{
    AdjudicationOutcome, AttrClearScope, AttrHlcMap, DomainSliceSnapshot, HlcDelta,
    ReconciliationKind, RejectionReason, SliceMutation, StateTransitionEffect, TombstoneDelta,
    TombstoneSet,
};

#[derive(Clone, Copy)]
pub(super) struct AnnotationCtx<'a> {
    pub(super) snapshot: &'a DomainSliceSnapshot,
    pub(super) attr_hlc: &'a AttrHlcMap,
    pub(super) tombstones: &'a TombstoneSet,
    pub(super) env: &'a CommandEnvelope,
}

#[derive(Clone, Copy)]
pub(super) struct AddBookmarkInput<'a> {
    pub(super) bookmark_id: BookmarkId,
    pub(super) book_id: BookId,
    pub(super) locator: &'a BookmarkLocator,
    pub(super) progression: Option<&'a BookProgression>,
    pub(super) label: Option<&'a BookmarkLabel>,
}

#[derive(Clone, Copy)]
pub(super) struct AddBookSpanInput<'a> {
    pub(super) span_id: SpanId,
    pub(super) book_id: BookId,
    pub(super) locator: &'a HighlightLocator,
    pub(super) progression: Option<&'a BookProgression>,
    pub(super) quote: &'a SpanQuote,
    pub(super) appearance: &'a HighlightAppearance,
}

fn reject(reason: RejectionReason) -> AdjudicationOutcome {
    AdjudicationOutcome::HardRejection(reason)
}

fn absorb(kind: ReconciliationKind) -> AdjudicationOutcome {
    AdjudicationOutcome::SemanticReconciliation { kind, effect: None }
}

fn orthogonal_upsert(slice: SliceMutation, upserted: Vec<(AttrKey, Hlc)>) -> AdjudicationOutcome {
    AdjudicationOutcome::OrthogonalMerge(StateTransitionEffect {
        slice_delta: Some(slice),
        hlc_delta: HlcDelta { upserted, cleared_scopes: Vec::new() },
        tombstone_delta: TombstoneDelta::default(),
    })
}

fn derive_section_keys(locator: &HighlightLocator) -> Vec<SectionKey> {
    match locator {
        HighlightLocator::Epub { resource_path, .. } => vec![SectionKey::Epub(resource_path.clone())],
        HighlightLocator::Pdf { selection } => selection
            .pages
            .iter()
            .map(|page| page.page_index)
            .collect::<BTreeSet<u32>>()
            .into_iter()
            .map(SectionKey::Pdf)
            .collect(),
    }
}

fn check_add_preconditions(ctx: AnnotationCtx<'_>, book_id: BookId, ann_id: AnnotationId) -> Option<AdjudicationOutcome> {
    if ctx.tombstones.books.contains_key(&book_id) {
        return Some(reject(RejectionReason::BookPurged { book_id }));
    }
    if !ctx.snapshot.books.contains_key(&book_id) {
        return Some(reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) }));
    }
    if ctx.tombstones.annotations.contains_key(&(book_id, ann_id)) {
        return Some(absorb(ReconciliationKind::DeleteWinsAbsorbed));
    }
    if ctx.tombstones.annotations.keys().any(|&(b, a)| a == ann_id && b != book_id) {
        let entity = match ann_id {
            AnnotationId::Bookmark(id) => EntityRef::Bookmark(id),
            AnnotationId::Span(id) => EntityRef::Span(id),
        };
        return Some(reject(RejectionReason::AlreadyExists { entity }));
    }
    None
}

fn check_edit_preconditions(ctx: AnnotationCtx<'_>, book_id: BookId, ann_id: AnnotationId) -> Option<AdjudicationOutcome> {
    if ctx.tombstones.books.contains_key(&book_id) || ctx.tombstones.annotations.contains_key(&(book_id, ann_id)) {
        return Some(absorb(ReconciliationKind::DeleteWinsAbsorbed));
    }
    (!ctx.snapshot.books.contains_key(&book_id))
        .then(|| reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) }))
}

fn check_delete_preconditions(ctx: AnnotationCtx<'_>, book_id: BookId, annotation_id: AnnotationId) -> Option<AdjudicationOutcome> {
    if ctx.tombstones.books.contains_key(&book_id) {
        return Some(absorb(ReconciliationKind::DeleteWinsAbsorbed));
    }
    if let Some(&old_del) = ctx.tombstones.annotations.get(&(book_id, annotation_id)) {
        let effect = (ctx.env.hlc > old_del).then(|| StateTransitionEffect {
            slice_delta: None,
            hlc_delta: HlcDelta::default(),
            tombstone_delta: TombstoneDelta {
                upserted: vec![Tombstone::Annotation { book_id, annotation_id, deleted_hlc: ctx.env.hlc }],
                removed_rich_groups: Vec::new(),
            },
        });
        return Some(AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect });
    }
    (!ctx.snapshot.books.contains_key(&book_id))
        .then(|| reject(RejectionReason::EntityNotFound { entity: EntityRef::Book(book_id) }))
}

fn delete_annotation_effect(book_id: BookId, annotation_id: AnnotationId, deleted_hlc: Hlc, slice: SliceMutation) -> AdjudicationOutcome {
    AdjudicationOutcome::OrthogonalMerge(StateTransitionEffect {
        slice_delta: Some(slice),
        hlc_delta: HlcDelta { upserted: Vec::new(), cleared_scopes: vec![AttrClearScope::Annotation { book_id, annotation_id }] },
        tombstone_delta: TombstoneDelta {
            upserted: vec![Tombstone::Annotation { book_id, annotation_id, deleted_hlc }],
            removed_rich_groups: Vec::new(),
        },
    })
}

/// Row 13 / Rule D-13(1): Add bookmark with independent UUIDv7 coexistence and zero book mutation.
pub(super) fn apply_add_bookmark(ctx: AnnotationCtx<'_>, input: AddBookmarkInput<'_>) -> AdjudicationOutcome {
    let ann_id = AnnotationId::Bookmark(input.bookmark_id);
    if let Some(early) = check_add_preconditions(ctx, input.book_id, ann_id) { return early; }
    let create_key = AttrKey::BookmarkCreate { book_id: input.book_id, bookmark_id: input.bookmark_id };
    if let Some(existing) = ctx.snapshot.bookmarks.get(&input.bookmark_id) {
        return if existing.book_id == input.book_id && ctx.attr_hlc.get(create_key) == Some(ctx.env.hlc) {
            absorb(ReconciliationKind::IdempotentNoop)
        } else {
            reject(RejectionReason::AlreadyExists { entity: EntityRef::Bookmark(input.bookmark_id) })
        };
    }
    let label_key = AttrKey::BookmarkLabel { book_id: input.book_id, bookmark_id: input.bookmark_id };
    let bookmark = BookmarkSnapshot {
        id: input.bookmark_id, book_id: input.book_id, locator: input.locator.clone(),
        progression: input.progression.cloned(), label: input.label.cloned(),
        created_at: ctx.env.occurred_at, updated_at: ctx.env.occurred_at,
    };
    orthogonal_upsert(
        SliceMutation { upsert_bookmarks: vec![bookmark], ..SliceMutation::default() },
        vec![(create_key, ctx.env.hlc), (label_key, ctx.env.hlc)],
    )
}

/// Row 13 / Rule D-13(1): Add highlight span with independent UUIDv7 coexistence and derived `section_keys`.
pub(super) fn apply_add_book_span(ctx: AnnotationCtx<'_>, input: AddBookSpanInput<'_>) -> AdjudicationOutcome {
    let ann_id = AnnotationId::Span(input.span_id);
    if let Some(early) = check_add_preconditions(ctx, input.book_id, ann_id) { return early; }
    let create_key = AttrKey::SpanCreate { book_id: input.book_id, span_id: input.span_id };
    if let Some(existing) = ctx.snapshot.spans.get(&input.span_id) {
        return if existing.book_id == input.book_id && ctx.attr_hlc.get(create_key) == Some(ctx.env.hlc) {
            absorb(ReconciliationKind::IdempotentNoop)
        } else {
            reject(RejectionReason::AlreadyExists { entity: EntityRef::Span(input.span_id) })
        };
    }
    let appearance_key = AttrKey::SpanAppearance { book_id: input.book_id, span_id: input.span_id };
    let span = BookSpanSnapshot {
        id: input.span_id, book_id: input.book_id, locator: input.locator.clone(),
        progression: input.progression.cloned(), quote: input.quote.clone(),
        appearance: input.appearance.clone(), section_keys: derive_section_keys(input.locator),
        created_at: ctx.env.occurred_at, updated_at: ctx.env.occurred_at,
    };
    orthogonal_upsert(
        SliceMutation { upsert_spans: vec![span], ..SliceMutation::default() },
        vec![(create_key, ctx.env.hlc), (appearance_key, ctx.env.hlc)],
    )
}

/// Row 14 / Rule D-13(2): Update bookmark label with permanent Delete-Wins suppression and LWW guard.
pub(super) fn apply_update_bookmark_label(
    ctx: AnnotationCtx<'_>, book_id: BookId, bookmark_id: BookmarkId, label: Option<&BookmarkLabel>,
) -> AdjudicationOutcome {
    if let Some(early) = check_edit_preconditions(ctx, book_id, AnnotationId::Bookmark(bookmark_id)) { return early; }
    let Some(existing) = ctx.snapshot.bookmarks.get(&bookmark_id).filter(|bm| bm.book_id == book_id) else {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Bookmark(bookmark_id) });
    };
    let key = AttrKey::BookmarkLabel { book_id, bookmark_id };
    if ctx.attr_hlc.get(key).is_some_and(|cur| ctx.env.hlc <= cur) {
        return absorb(ReconciliationKind::StaleHlcAbsorbed);
    }
    let mut updated = existing.clone();
    updated.label = label.cloned();
    updated.updated_at = bump_updated_at(ctx.env.occurred_at, existing.created_at, existing.updated_at);
    orthogonal_upsert(SliceMutation { upsert_bookmarks: vec![updated], ..SliceMutation::default() }, vec![(key, ctx.env.hlc)])
}

/// Row 14 / Rule D-13(2): Restyle highlight span with permanent Delete-Wins suppression and LWW guard.
pub(super) fn apply_restyle_book_span(
    ctx: AnnotationCtx<'_>, book_id: BookId, span_id: SpanId, appearance: &HighlightAppearance,
) -> AdjudicationOutcome {
    if let Some(early) = check_edit_preconditions(ctx, book_id, AnnotationId::Span(span_id)) { return early; }
    let Some(existing) = ctx.snapshot.spans.get(&span_id).filter(|sp| sp.book_id == book_id) else {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Span(span_id) });
    };
    let key = AttrKey::SpanAppearance { book_id, span_id };
    if ctx.attr_hlc.get(key).is_some_and(|cur| ctx.env.hlc <= cur) {
        return absorb(ReconciliationKind::StaleHlcAbsorbed);
    }
    let mut updated = existing.clone();
    updated.appearance = appearance.clone();
    updated.updated_at = bump_updated_at(ctx.env.occurred_at, existing.created_at, existing.updated_at);
    orthogonal_upsert(SliceMutation { upsert_spans: vec![updated], ..SliceMutation::default() }, vec![(key, ctx.env.hlc)])
}

/// Row 14 / Rule D-13(2): Delete bookmark, clear only its annotation HLC scope, and emit tombstone.
pub(super) fn apply_delete_bookmark(ctx: AnnotationCtx<'_>, book_id: BookId, bookmark_id: BookmarkId) -> AdjudicationOutcome {
    let ann_id = AnnotationId::Bookmark(bookmark_id);
    if let Some(early) = check_delete_preconditions(ctx, book_id, ann_id) { return early; }
    if !ctx.snapshot.bookmarks.get(&bookmark_id).is_some_and(|bm| bm.book_id == book_id) {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Bookmark(bookmark_id) });
    }
    delete_annotation_effect(book_id, ann_id, ctx.env.hlc, SliceMutation { delete_bookmarks: vec![bookmark_id], ..SliceMutation::default() })
}

/// Row 14 / Rule D-13(2): Delete highlight span, clear only its annotation HLC scope, and emit tombstone.
pub(super) fn apply_delete_book_span(ctx: AnnotationCtx<'_>, book_id: BookId, span_id: SpanId) -> AdjudicationOutcome {
    let ann_id = AnnotationId::Span(span_id);
    if let Some(early) = check_delete_preconditions(ctx, book_id, ann_id) { return early; }
    if !ctx.snapshot.spans.get(&span_id).is_some_and(|sp| sp.book_id == book_id) {
        return reject(RejectionReason::EntityNotFound { entity: EntityRef::Span(span_id) });
    }
    delete_annotation_effect(book_id, ann_id, ctx.env.hlc, SliceMutation { delete_spans: vec![span_id], ..SliceMutation::default() })
}
