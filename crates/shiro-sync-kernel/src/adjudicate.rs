use shiro_protocol::CommandEnvelope;

use crate::{AdjudicationOutcome, AttrHlcMap, CasLookup, DomainSliceSnapshot, TombstoneSet};

/// Rule G-6(2): Unified 5-tuple isomorphic pure adjudication entrypoint.
pub fn apply_command(
    snapshot: &DomainSliceSnapshot,
    attr_hlc: &AttrHlcMap,
    tombstones: &TombstoneSet,
    cas: &impl CasLookup,
    envelope: &CommandEnvelope,
) -> AdjudicationOutcome {
    let _ = (snapshot, attr_hlc, tombstones, cas, envelope);
    todo!()
}
