use std::collections::BTreeMap;
use std::num::NonZeroU64;

use shiro_domain::{CanonicalStem, RESERVED_TEMP_NAME_PREFIX, Timestamp};
use shiro_protocol::Hlc;

pub(super) struct NameSplitResult<Id> {
    pub(super) target_name: String,
    pub(super) bumped: Vec<(Id, String)>,
    pub(super) collided: bool,
}

pub(super) fn has_reserved_prefix(name: &str) -> bool {
    name.trim().starts_with(RESERVED_TEMP_NAME_PREFIX)
}

pub(super) fn bump_updated_at(occurred_at: Timestamp, created_at: Timestamp, updated_at: Timestamp) -> Timestamp {
    occurred_at.max(created_at).max(updated_at)
}

fn format_slot(base: &str, k: Option<NonZeroU64>) -> String {
    match k {
        None => base.to_owned(),
        Some(n) => format!("{base} ({})", n.get()),
    }
}

/// Rule G-7(2): Generic canonical-stem cascading `(HLC, Id)` preemption engine.
pub(super) fn resolve_name_collision<Id: Copy + Ord>(
    target_id: Id,
    target_hlc: Hlc,
    requested_name: &str,
    siblings: &[(Id, Hlc, String)],
) -> NameSplitResult<Id> {
    let mut occupied: BTreeMap<String, (Id, Hlc)> =
        siblings.iter().map(|(id, hlc, name)| (name.clone(), (*id, *hlc))).collect();
    let stem = CanonicalStem::parse_from_name(requested_name);
    let mut cur_base = stem.base().to_owned();
    let mut cur_k: Option<NonZeroU64> = stem.suffix();
    let mut cur_id = target_id;
    let mut cur_hlc = target_hlc;
    let mut collided = false;
    let mut target_name = String::new();
    let mut bumped = Vec::new();

    loop {
        let candidate = format_slot(&cur_base, cur_k);
        let Some((occ_id, occ_hlc)) = occupied.get(&candidate).copied() else {
            if cur_id == target_id { target_name = candidate; } else { bumped.push((cur_id, candidate)); }
            break;
        };
        collided = true;
        if (cur_hlc, cur_id) < (occ_hlc, occ_id) {
            occupied.insert(candidate.clone(), (cur_id, cur_hlc));
            if cur_id == target_id { target_name = candidate.clone(); } else { bumped.push((cur_id, candidate.clone())); }
            cur_id = occ_id;
            cur_hlc = occ_hlc;
        }
        match cur_k.and_then(|k| k.checked_add(1)) {
            Some(next_k) => cur_k = Some(next_k),
            None => {
                if cur_k.is_some() { cur_base = candidate; }
                cur_k = Some(NonZeroU64::MIN);
            }
        }
    }

    NameSplitResult { target_name, bumped, collided }
}
