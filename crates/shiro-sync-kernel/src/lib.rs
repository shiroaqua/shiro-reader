//! Isomorphic zero-I/O deterministic sync adjudication kernel (`L3: shiro-sync-kernel`).

pub mod adjudicate;
pub mod footprint;
pub mod outcome;
pub mod state;
pub mod traits;

pub use adjudicate::apply_command;
pub use footprint::{compute_footprint, Footprint, StateSliceId};
pub use outcome::{
    AdjudicationOutcome, ReconciliationKind, RejectionReason, StateTransitionEffect,
};
pub use shiro_protocol::sync_state::{
    AttrClearScope, AttrKey, RichGroupTombstone, TagTombstone, Tombstone,
};
pub use state::{
    AttrHlcMap, DomainSliceSnapshot, HlcDelta, SliceMutation, TombstoneDelta, TombstoneSet,
};
pub use traits::{CasLookup, FootprintTopologyLookup};
