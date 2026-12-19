//! Isomorphic zero-I/O deterministic sync adjudication kernel (`L3: sync-kernel`).

pub mod adjudicate;
pub mod canonical_stem;
pub mod entity_ref;
pub mod footprint;
pub mod outcome;
pub mod state;
pub mod traits;

pub use adjudicate::apply_command;
pub use canonical_stem::CanonicalStem;
pub use entity_ref::EntityRef;
pub use footprint::{compute_footprint, Footprint, StateSliceId};
pub use outcome::{
    AdjudicationOutcome, ReconciliationKind, RejectionReason, StateTransitionEffect,
};
pub use protocol::sync_state::{
    AttrClearScope, AttrKey, RichGroupTombstone, TagTombstone, Tombstone,
};
pub use state::{
    AttrHlcMap, DomainSliceSnapshot, HlcDelta, SliceMutation, TombstoneDelta, TombstoneSet,
};
pub use traits::{CasLookup, FootprintTopologyLookup};
