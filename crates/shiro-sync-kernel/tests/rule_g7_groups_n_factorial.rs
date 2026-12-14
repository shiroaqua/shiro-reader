mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{InMemoryCas, KernelWorld, all_permutations, env, gname, group_id, hlc};
use proptest::prelude::*;
use shiro_domain::{GroupId, GroupName, GroupSnapshot};
use shiro_protocol::{CommandEnvelope, Hlc, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, AttrKey, ReconciliationKind};

fn create_group_env(
    seq: u128,
    occurred_ms: i64,
    h: Hlc,
    gid: GroupId,
    name: &str,
    parent_id: Option<GroupId>,
) -> CommandEnvelope {
    env(seq, occurred_ms, h, LibraryCommand::CreateGroup {
        group_id: gid,
        name: gname(name),
        parent_id,
    })
}

fn assert_group_perms_converge(base: &KernelWorld, cmds: &[CommandEnvelope]) -> KernelWorld {
    let cas = InMemoryCas::default();
    let perms = all_permutations(cmds);
    let Some((first, rest)) = perms.split_first() else {
        return base.clone();
    };
    let expected = base.replay_sequence(&cas, first);
    let mut seen = BTreeSet::new();
    for g in expected.snapshot.groups.values() {
        assert!(
            seen.insert((g.parent_id, g.name.clone())),
            "duplicate sibling group name under parent {:?}: {:?}",
            g.parent_id,
            g.name
        );
    }
    for perm in rest {
        assert_eq!(base.replay_sequence(&cas, perm), expected, "group n! divergence");
    }
    expected
}

fn assert_bystander_invariants(
    world: &KernelWorld,
    gid: GroupId,
    before: &GroupSnapshot,
    before_name_hlc: Option<Hlc>,
    expected_name: &str,
) {
    let after = world.snapshot.groups.get(&gid);
    assert!(after.is_some(), "bystander group missing: {gid:?}");
    if let Some(after) = after {
        assert_eq!(after.name, gname(expected_name));
        assert_eq!(after.parent_id, before.parent_id);
        assert_eq!(after.created_at, before.created_at);
        assert_eq!(after.updated_at, before.updated_at);
        assert_eq!(after.archive_state, before.archive_state);
    }
    assert_eq!(world.attr_hlc.get(AttrKey::GroupName(gid)), before_name_hlc);
}

fn slot_group_name(base: &str, k: u64) -> GroupName {
    if k == 0 { gname(base) } else { gname(&format!("{base} ({k})")) }
}

fn expected_group_chain_slots(specs: &[(u128, u64, u128, u64)]) -> BTreeMap<GroupId, (Hlc, u64)> {
    let mut ranked: Vec<(Hlc, GroupId, u64)> = specs
        .iter()
        .map(|&(gid_n, wall, dev_n, k0)| (hlc(wall, 0, dev_n), group_id(gid_n), k0))
        .collect();
    ranked.sort_by_key(|&(h, gid, _)| (h, gid));

    let mut occupied = BTreeSet::new();
    let mut assigned = BTreeMap::new();
    for (h, gid, k0) in ranked {
        let mut slot = k0;
        while !occupied.insert(slot) {
            slot += 1;
        }
        assigned.insert(gid, (h, slot));
    }
    assigned
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn prop_groups_same_parent_converge_across_all_n_factorial_permutations(
        n in 2usize..=5,
        under_parent in any::<bool>(),
        walls in prop::collection::vec(100u64..10_000, 5),
        name_choices in prop::collection::vec(0usize..3, 5),
    ) {
        let choices = ["Folder", "Folder (1)", "Folder (2)"];
        let cas = InMemoryCas::default();
        let mut base = KernelWorld::default();
        let parent_id = if under_parent {
            let p = group_id(100);
            let _ = base.apply_and_fold(&cas, &create_group_env(1, 10, hlc(10, 0, 1), p, "Parent", None));
            Some(p)
        } else {
            None
        };
        let slot_specs: Vec<(u128, u64, u128, u64)> = (0..n)
            .map(|i| ((i + 1) as u128, walls[i], (i + 1) as u128, name_choices[i] as u64))
            .collect();
        let cmds: Vec<_> = (0..n)
            .map(|i| {
                let idx = (i + 1) as u128;
                create_group_env(
                    (i + 10) as u128,
                    1_000 + i64::try_from(i).unwrap(),
                    hlc(walls[i], 0, idx),
                    group_id(idx),
                    choices[name_choices[i]],
                    parent_id,
                )
            })
            .collect();
        let settled = assert_group_perms_converge(&base, &cmds);
        assert_eq!(settled.snapshot.groups.len(), base.snapshot.groups.len() + n);
        for (gid, (expected_h, expected_k)) in expected_group_chain_slots(&slot_specs) {
            assert_eq!(
                settled.snapshot.groups.get(&gid).map(|g| (g.parent_id, &g.name)),
                Some((parent_id, &slot_group_name("Folder", expected_k))),
                "smaller (GroupName HLC, GroupId) must win smaller slot k"
            );
            assert_eq!(settled.attr_hlc.get(AttrKey::GroupName(gid)), Some(expected_h));
        }
    }
}

#[test]
fn groups_cross_parent_isolation_archived_slot_and_u64_max_overflow() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let p1 = group_id(1);
    let p2 = group_id(2);
    let _ = w.apply_and_fold(&cas, &create_group_env(1, 10, hlc(10, 0, 1), p1, "P1", None));
    let _ = w.apply_and_fold(&cas, &create_group_env(2, 10, hlc(11, 0, 1), p2, "P2", None));

    // Same name under root, p1, and p2 MUST NOT collide.
    let c0 = group_id(6);
    let c1 = group_id(3);
    let c2 = group_id(4);
    let _ = w.apply_and_fold(&cas, &create_group_env(7, 19, hlc(19, 0, 1), c0, "Sub", None));
    let _ = w.apply_and_fold(&cas, &create_group_env(3, 20, hlc(20, 0, 1), c1, "Sub", Some(p1)));
    let _ = w.apply_and_fold(&cas, &create_group_env(4, 20, hlc(21, 0, 1), c2, "Sub", Some(p2)));
    assert_eq!(w.snapshot.groups[&c0].name, gname("Sub"));
    assert_eq!(w.snapshot.groups[&c1].name, gname("Sub"));
    assert_eq!(w.snapshot.groups[&c2].name, gname("Sub"));

    // Archived group still occupies sibling name slot.
    let _ = w.apply_and_fold(&cas, &env(5, 30, hlc(30, 0, 1), LibraryCommand::ArchiveGroup {
        group_id: c1,
        archived: true,
    }));
    let c3 = group_id(5);
    let _ = w.apply_and_fold(&cas, &create_group_env(6, 40, hlc(40, 0, 1), c3, "Sub", Some(p1)));
    assert!(w.snapshot.groups[&c1].archive_state.is_archived());
    assert_eq!(w.snapshot.groups[&c1].name, gname("Sub"));
    assert_eq!(w.snapshot.groups[&c3].name, gname("Sub (1)"));

    // u64::MAX extreme suffix collision converges across both arrival orders.
    let max_name = format!("Grp ({})", u64::MAX);
    let fallback = format!("Grp ({}) (1)", u64::MAX);
    let max_cmds = [
        create_group_env(10, 50, hlc(100, 0, 1), group_id(50), &max_name, None),
        create_group_env(11, 50, hlc(200, 0, 2), group_id(51), &max_name, None),
    ];
    let settled = assert_group_perms_converge(&KernelWorld::default(), &max_cmds);
    assert_eq!(settled.snapshot.groups[&group_id(50)].name, gname(&max_name));
    assert_eq!(settled.snapshot.groups[&group_id(51)].name, gname(&fallback));

    // Equal-HLC tie-break deterministically selects ascending GroupId across both arrival orders.
    let tie_cmds = [
        create_group_env(20, 60, hlc(500, 0, 1), group_id(1), "TieGrp", None),
        create_group_env(21, 60, hlc(500, 0, 1), group_id(2), "TieGrp", None),
    ];
    let settled_tie = assert_group_perms_converge(&KernelWorld::default(), &tie_cmds);
    assert_eq!(settled_tie.snapshot.groups[&group_id(1)].name, gname("TieGrp"));
    assert_eq!(settled_tie.snapshot.groups[&group_id(2)].name, gname("TieGrp (1)"));

    // Non-canonical suffixes coexist with "Stem" via State ① and split literally as (s, 0) -> "{s} (1)"
    let non_canonical = ["Stem (0)", "Stem (01)", "Stem (18446744073709551616)"];
    let mut w_lit = KernelWorld::default();
    assert!(matches!(
        w_lit.apply_and_fold(&cas, &create_group_env(30, 10, hlc(100, 0, 1), group_id(200), "Stem", None)),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    for (idx, literal) in non_canonical.iter().enumerate() {
        let gid = group_id(201 + idx as u128);
        assert!(matches!(
            w_lit.apply_and_fold(&cas, &create_group_env(31 + idx as u128, 11 + idx as i64, hlc(110 + idx as u64, 0, 1), gid, literal, None)),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        assert_eq!(w_lit.snapshot.groups[&gid].name, gname(literal));
    }
    assert_eq!(w_lit.snapshot.groups[&group_id(200)].name, gname("Stem"));
    for (idx, literal) in non_canonical.iter().enumerate() {
        let pair = [
            create_group_env(40 + idx as u128 * 2, 50, hlc(100, 0, 1), group_id(300 + idx as u128 * 2), literal, None),
            create_group_env(41 + idx as u128 * 2, 51, hlc(200, 0, 2), group_id(301 + idx as u128 * 2), literal, None),
        ];
        let settled_lit = assert_group_perms_converge(&KernelWorld::default(), &pair);
        assert_eq!(settled_lit.snapshot.groups[&group_id(300 + idx as u128 * 2)].name, gname(literal));
        assert_eq!(
            settled_lit.snapshot.groups[&group_id(301 + idx as u128 * 2)].name,
            gname(&format!("{literal} (1)"))
        );
    }
}

#[test]
fn rename_group_cascade_preemption_preserves_bystander_invariants() {
    let cas = InMemoryCas::default();
    let p1 = group_id(10);
    let renamer = group_id(11);
    let b1 = group_id(12);
    let b2 = group_id(13);

    let mut base = KernelWorld::default();
    let _ = base.apply_and_fold(&cas, &create_group_env(1, 100, hlc(10, 0, 1), p1, "P1", None));
    let _ = base.apply_and_fold(&cas, &create_group_env(2, 200, hlc(20, 0, 1), renamer, "Initial", Some(p1)));

    let create_b1 = create_group_env(3, 2_000, hlc(200, 0, 2), b1, "Target", Some(p1));
    let create_b2 = create_group_env(4, 3_000, hlc(300, 0, 3), b2, "Target (1)", Some(p1));
    let rename_cmd = env(5, 5_000, hlc(100, 0, 1), LibraryCommand::RenameGroup {
        group_id: renamer,
        name: gname("Target"),
    });

    let mut w = base.clone();
    let _ = w.apply_and_fold(&cas, &create_b1);
    let _ = w.apply_and_fold(&cas, &create_b2);
    let _ = w.apply_and_fold(&cas, &env(6, 3_500, hlc(350, 0, 3), LibraryCommand::ArchiveGroup {
        group_id: b2,
        archived: true,
    }));
    let b1_before = w.snapshot.groups[&b1].clone();
    let b2_before = w.snapshot.groups[&b2].clone();
    let b1_hlc = w.attr_hlc.get(AttrKey::GroupName(b1));
    let b2_hlc = w.attr_hlc.get(AttrKey::GroupName(b2));
    assert_eq!(b1_hlc, Some(hlc(200, 0, 2)));
    assert_eq!(b2_hlc, Some(hlc(300, 0, 3)));
    assert!(b2_before.archive_state.is_archived());

    let outcome = w.apply_and_fold(&cas, &rename_cmd);
    assert!(matches!(
        outcome,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::NameSplit,
            effect: Some(_),
        }
    ));
    assert_eq!(w.snapshot.groups[&renamer].name, gname("Target"));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupName(renamer)), Some(hlc(100, 0, 1)));
    assert_bystander_invariants(&w, b1, &b1_before, b1_hlc, "Target (1)");
    assert_bystander_invariants(&w, b2, &b2_before, b2_hlc, "Target (2)");

    let settled = assert_group_perms_converge(&base, &[create_b1, create_b2, rename_cmd]);
    assert_eq!(settled.snapshot.groups[&renamer].name, gname("Target"));
    assert_eq!(settled.snapshot.groups[&b1].name, gname("Target (1)"));
    assert_eq!(settled.snapshot.groups[&b2].name, gname("Target (2)"));
}

#[test]
fn move_group_cascade_preemption_preserves_bystander_invariants() {
    let cas = InMemoryCas::default();
    let p1 = group_id(20);
    let p2 = group_id(21);
    let mover = group_id(22);
    let b1 = group_id(23);
    let b2 = group_id(24);

    let mut base = KernelWorld::default();
    let _ = base.apply_and_fold(&cas, &create_group_env(1, 100, hlc(10, 0, 1), p1, "P1", None));
    let _ = base.apply_and_fold(&cas, &create_group_env(2, 110, hlc(11, 0, 1), p2, "P2", None));
    let _ = base.apply_and_fold(&cas, &create_group_env(3, 500, hlc(50, 0, 1), mover, "Shared", Some(p2)));

    let create_b1 = create_group_env(4, 2_000, hlc(200, 0, 2), b1, "Shared", Some(p1));
    let create_b2 = create_group_env(5, 3_000, hlc(300, 0, 3), b2, "Shared (1)", Some(p1));
    let move_cmd = env(6, 5_000, hlc(100, 0, 1), LibraryCommand::MoveGroup {
        group_id: mover,
        parent_id: Some(p1),
    });

    let mut w = base.clone();
    let _ = w.apply_and_fold(&cas, &create_b1);
    let _ = w.apply_and_fold(&cas, &create_b2);
    let _ = w.apply_and_fold(&cas, &env(7, 2_500, hlc(250, 0, 2), LibraryCommand::ArchiveGroup {
        group_id: b1,
        archived: true,
    }));
    let b1_before = w.snapshot.groups[&b1].clone();
    let b2_before = w.snapshot.groups[&b2].clone();
    let b1_hlc = w.attr_hlc.get(AttrKey::GroupName(b1));
    let b2_hlc = w.attr_hlc.get(AttrKey::GroupName(b2));
    assert_eq!(b1_hlc, Some(hlc(200, 0, 2)));
    assert_eq!(b2_hlc, Some(hlc(300, 0, 3)));
    assert!(b1_before.archive_state.is_archived());

    let outcome = w.apply_and_fold(&cas, &move_cmd);
    assert!(matches!(
        outcome,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::NameSplit,
            effect: Some(_),
        }
    ));
    assert_eq!(w.snapshot.groups[&mover].parent_id, Some(p1));
    assert_eq!(w.snapshot.groups[&mover].name, gname("Shared"));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupName(mover)), Some(hlc(50, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(mover)), Some(hlc(100, 0, 1)));
    assert_bystander_invariants(&w, b1, &b1_before, b1_hlc, "Shared (1)");
    assert_bystander_invariants(&w, b2, &b2_before, b2_hlc, "Shared (2)");

    let settled = assert_group_perms_converge(&base, &[create_b1, create_b2, move_cmd]);
    assert_eq!(settled.snapshot.groups[&mover].parent_id, Some(p1));
    assert_eq!(settled.snapshot.groups[&mover].name, gname("Shared"));
    assert_eq!(settled.snapshot.groups[&b1].name, gname("Shared (1)"));
    assert_eq!(settled.snapshot.groups[&b2].name, gname("Shared (2)"));
}
