use shiro_domain::{BookId, ContentHash, EntityRef, TagId};
use shiro_error_catalog::ErrorCode;

use crate::{HlcDelta, SliceMutation, TombstoneDelta};

/// Deterministic state side-effect payload shared by State ① and State ② outcomes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StateTransitionEffect {
    /// Relational slice row mutations; may be `None` for pure watermark/tombstone absorption.
    pub slice_delta: Option<SliceMutation>,
    pub hlc_delta: HlcDelta,
    pub tombstone_delta: TombstoneDelta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconciliationKind {
    NameSplit,
    GroupResurrection,
    NonEmptyGroupDeleteAbsorbed,
    DuplicateGroupDeleteAbsorbed,
    CycleBrokenByOldestEdge,
    TagDeletePromoteChildren,
    StaleHlcAbsorbed,
    DeleteWinsAbsorbed,
    IdempotentNoop,
}

/// Rule G-6(2) / Rule D-9(1) / Rule D-10(1):
/// Deterministic State ③ hard rejection reason (pure value semantics).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RejectionReason {
    ReservedNamePrefix,
    AssetNotInCas { hash: ContentHash },
    AlreadyExists { entity: EntityRef },
    EntityNotFound { entity: EntityRef },
    CycleDetected,
    BookPurged { book_id: BookId },
    TagDeleted { tag_id: TagId },
    TagRuleViolation { tag_id: TagId },
    InvalidCommandPayload { code: ErrorCode },
}

impl RejectionReason {
    #[must_use]
    pub const fn catalog_code(&self) -> ErrorCode {
        match self {
            Self::ReservedNamePrefix => ErrorCode::ReservedNamePrefix,
            Self::AssetNotInCas { .. } => ErrorCode::AssetNotInCas,
            Self::AlreadyExists { .. } => ErrorCode::EntityAlreadyExists,
            Self::EntityNotFound { .. } => ErrorCode::EntityNotFound,
            Self::CycleDetected => ErrorCode::CycleDetected,
            Self::BookPurged { .. } => ErrorCode::BookPurged,
            Self::TagDeleted { .. } => ErrorCode::TagDeleted,
            Self::TagRuleViolation { .. } => ErrorCode::TagRuleViolation,
            Self::InvalidCommandPayload { code } => *code,
        }
    }
}

/// Rule G-6(2): Three-state deterministic adjudication outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum AdjudicationOutcome {
    /// State ①: Orthogonal lossless transition.
    OrthogonalMerge(StateTransitionEffect),
    /// State ②: Semantic reconciliation / Stale-HLC Absorption / Delete-Wins.
    SemanticReconciliation {
        kind: ReconciliationKind,
        effect: Option<StateTransitionEffect>,
    },
    /// State ③: Deterministic hard rejection with zero state side-effects.
    HardRejection(RejectionReason),
}
