use std::collections::BTreeSet;

use shiro_domain::BookId;
use shiro_protocol::LibraryCommand;

use crate::FootprintTopologyLookup;

/// Rule D-4(1): Pairwise-orthogonal atomic state slice identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateSliceId {
    GroupTree,
    TagTree,
    BookSlice(BookId),
}

/// Dynamically computed set of touched state slices
/// (Rule D-4(2): never statically cached at enqueue time).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Footprint {
    pub slices: BTreeSet<StateSliceId>,
}

/// Rule D-4(2): Dynamically computes the touched state-slice `Footprint`
/// (including cascading expansion) against the current active topology.
pub fn compute_footprint(
    command: &LibraryCommand,
    topology: &impl FootprintTopologyLookup,
) -> Footprint {
    let _ = (command, topology);
    todo!()
}
