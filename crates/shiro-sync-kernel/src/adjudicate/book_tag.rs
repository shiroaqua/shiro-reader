use shiro_domain::{BookId, BookTagSnapshot, EntityRef, TagId, TagValue};
use shiro_protocol::{AttrKey, CommandEnvelope};

use super::name_split::bump_updated_at;
use crate::{
    AdjudicationOutcome, AttrHlcMap, DomainSliceSnapshot, HlcDelta, ReconciliationKind,
    RejectionReason, SliceMutation, StateTransitionEffect, TombstoneDelta, TombstoneSet,
};

#[derive(Clone, Copy)]
pub(super) struct BookTagCtx<'a> {
    pub(super) snapshot: &'a DomainSliceSnapshot,
    pub(super) attr_hlc: &'a AttrHlcMap,
    pub(super) tombstones: &'a TombstoneSet,
    pub(super) env: &'a CommandEnvelope,
}

/// Shared State ③ dual-endpoint existence validation.
/// Strictly runs before any tombstone absorption or HLC watermark check.
fn validate_endpoints_exist(
    ctx: BookTagCtx<'_>,
    book_id: BookId,
    tag_id: TagId,
) -> Result<(), RejectionReason> {
    let book_known = ctx.snapshot.books.contains_key(&book_id)
        || ctx.tombstones.books.contains_key(&book_id);
    if !book_known {
        return Err(RejectionReason::EntityNotFound {
            entity: EntityRef::Book(book_id),
        });
    }
    let tag_known = ctx.snapshot.tags.contains_key(&tag_id)
        || ctx.tombstones.tags.contains_key(&tag_id);
    if !tag_known {
        return Err(RejectionReason::EntityNotFound {
            entity: EntityRef::Tag(tag_id),
        });
    }
    Ok(())
}

/// Row 12 / Rule D-12(2): Attach or overwrite a book-tag binding under persistent `BookTagVal` HLC.
pub(super) fn apply_attach_book_tag(
    ctx: BookTagCtx<'_>,
    book_id: BookId,
    tag_id: TagId,
    value: Option<&TagValue>,
) -> AdjudicationOutcome {
    if let Err(reason) = validate_endpoints_exist(ctx, book_id, tag_id) {
        return AdjudicationOutcome::HardRejection(reason);
    }
    if ctx.tombstones.books.contains_key(&book_id) {
        return AdjudicationOutcome::HardRejection(RejectionReason::BookPurged { book_id });
    }
    if ctx.tombstones.tags.contains_key(&tag_id) {
        return AdjudicationOutcome::HardRejection(RejectionReason::TagDeleted { tag_id });
    }
    let Some(tag) = ctx.snapshot.tags.get(&tag_id) else {
        return AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound {
            entity: EntityRef::Tag(tag_id),
        });
    };
    if tag.value_rule.validate_value(value).is_err() {
        return AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id });
    }

    let key = AttrKey::BookTagVal { book_id, tag_id };
    if ctx.attr_hlc.get(key).is_some_and(|cur| ctx.env.hlc <= cur) {
        return AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::StaleHlcAbsorbed,
            effect: None,
        };
    }

    let (created_at, updated_at) = match ctx.snapshot.book_tags.get(&(book_id, tag_id)) {
        Some(existing) => (
            existing.created_at,
            bump_updated_at(ctx.env.occurred_at, existing.created_at, existing.updated_at),
        ),
        None => (ctx.env.occurred_at, ctx.env.occurred_at),
    };
    let mutation = SliceMutation {
        upsert_book_tags: vec![BookTagSnapshot {
            book_id,
            tag_id,
            value: value.cloned(),
            created_at,
            updated_at,
        }],
        ..SliceMutation::default()
    };
    let hlc_delta = HlcDelta {
        upserted: vec![(key, ctx.env.hlc)],
        cleared_scopes: Vec::new(),
    };
    AdjudicationOutcome::OrthogonalMerge(StateTransitionEffect {
        slice_delta: Some(mutation),
        hlc_delta,
        tombstone_delta: TombstoneDelta::default(),
    })
}

/// Row 12 / Rule D-12(2): Physically delete a book-tag binding with zero tombstone while
/// persistently advancing the shared `BookTagVal` HLC watermark.
pub(super) fn apply_detach_book_tag(
    ctx: BookTagCtx<'_>,
    book_id: BookId,
    tag_id: TagId,
) -> AdjudicationOutcome {
    if let Err(reason) = validate_endpoints_exist(ctx, book_id, tag_id) {
        return AdjudicationOutcome::HardRejection(reason);
    }
    if ctx.tombstones.books.contains_key(&book_id) || ctx.tombstones.tags.contains_key(&tag_id) {
        return AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::DeleteWinsAbsorbed,
            effect: None,
        };
    }

    let key = AttrKey::BookTagVal { book_id, tag_id };
    if ctx.attr_hlc.get(key).is_some_and(|cur| ctx.env.hlc <= cur) {
        return AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::StaleHlcAbsorbed,
            effect: None,
        };
    }

    let mutation = SliceMutation {
        delete_book_tags: vec![(book_id, tag_id)],
        ..SliceMutation::default()
    };
    let hlc_delta = HlcDelta {
        upserted: vec![(key, ctx.env.hlc)],
        cleared_scopes: Vec::new(),
    };
    AdjudicationOutcome::OrthogonalMerge(StateTransitionEffect {
        slice_delta: Some(mutation),
        hlc_delta,
        tombstone_delta: TombstoneDelta::default(),
    })
}
