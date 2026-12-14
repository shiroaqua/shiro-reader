mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{InMemoryCas, KernelWorld, all_permutations, env, hlc, tag_id, tcolor, tname, ts};
use proptest::prelude::*;
use shiro_domain::{TagId, TagName, TagValueRule};
use shiro_protocol::{AttrKey, CommandEnvelope, Hlc, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind};

fn create_tag_cmd(
    seq: u128,
    occurred_ms: i64,
    h: Hlc,
    id: TagId,
    name: &str,
    parent_id: Option<TagId>,
    color: &str,
) -> CommandEnvelope {
    env(
        seq,
        occurred_ms,
        h,
        LibraryCommand::CreateTag {
            tag_id: id,
            name: tname(name),
            parent_id,
            color: tcolor(color),
            value_rule: TagValueRule::FlagOnly,
        },
    )
}

fn assert_tag_perms_converge(base: &KernelWorld, cmds: &[CommandEnvelope]) -> KernelWorld {
    let cas = InMemoryCas::default();
    let perms = all_permutations(cmds);
    let Some((first, rest)) = perms.split_first() else {
        return base.clone();
    };
    let expected = base.replay_sequence(&cas, first);
    let mut seen = BTreeSet::new();
    for t in expected.snapshot.tags.values() {
        assert!(seen.insert((t.parent_id, t.name.clone())), "duplicate sibling tag name!");
    }
    for perm in rest {
        assert_eq!(base.replay_sequence(&cas, perm), expected, "tag n! divergence");
    }
    expected
}

fn slot_tag_name(base: &str, k: u64) -> TagName {
    if k == 0 { tname(base) } else { tname(&format!("{base} ({k})")) }
}

fn expected_tag_chain_slots(specs: &[(u128, u64, u128, u64)]) -> BTreeMap<TagId, (Hlc, u64)> {
    let mut ranked: Vec<(Hlc, TagId, u64)> = specs
        .iter()
        .map(|&(tid_n, wall, dev_n, k0)| (hlc(wall, 0, dev_n), tag_id(tid_n), k0))
        .collect();
    ranked.sort_by_key(|&(h, tid, _)| (h, tid));

    let mut occupied = BTreeSet::new();
    let mut assigned = BTreeMap::new();
    for (h, tid, k0) in ranked {
        let mut slot = k0;
        while !occupied.insert(slot) {
            slot += 1;
        }
        assigned.insert(tid, (h, slot));
    }
    assigned
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn prop_tags_same_parent_converge_across_all_n_factorial_permutations(
        n in 2usize..=5,
        under_parent in any::<bool>(),
        walls in prop::collection::vec(100u64..10_000, 5),
        name_choices in prop::collection::vec(0usize..3, 5),
    ) {
        let choices = ["Rust", "Rust (1)", "Rust (2)"];
        let cas = InMemoryCas::default();
        let mut base = KernelWorld::default();
        let parent_id = if under_parent {
            let p = tag_id(100);
            let _ = base.apply_and_fold(
                &cas,
                &create_tag_cmd(1, 10, hlc(10, 0, 1), p, "Lang", None, "#112233"),
            );
            Some(p)
        } else {
            None
        };
        let slot_specs: Vec<(u128, u64, u128, u64)> = (0..n)
            .map(|i| ((i + 1) as u128, walls[i], (i + 1) as u128, name_choices[i] as u64))
            .collect();
        let cmds: Vec<_> = (0..n)
            .map(|i| {
                create_tag_cmd(
                    (i + 10) as u128,
                    1_000 + i as i64,
                    hlc(walls[i], 0, (i + 1) as u128),
                    tag_id((i + 1) as u128),
                    choices[name_choices[i]],
                    parent_id,
                    "#334455",
                )
            })
            .collect();
        let settled = assert_tag_perms_converge(&base, &cmds);
        assert_eq!(settled.snapshot.tags.len(), base.snapshot.tags.len() + n);
        for (i, &wall) in walls.iter().enumerate().take(n) {
            let id = tag_id((i + 1) as u128);
            let tag = &settled.snapshot.tags[&id];
            assert_eq!(tag.parent_id, parent_id);
            assert_eq!(tag.created_at, ts(1_000 + i as i64));
            assert_eq!(tag.updated_at, ts(1_000 + i as i64));
            assert_eq!(
                settled.attr_hlc.get(AttrKey::TagName(id)),
                Some(hlc(wall, 0, (i + 1) as u128)),
            );
        }
        for (tid, (expected_h, expected_k)) in expected_tag_chain_slots(&slot_specs) {
            assert_eq!(
                settled.snapshot.tags.get(&tid).map(|t| (t.parent_id, &t.name)),
                Some((parent_id, &slot_tag_name("Rust", expected_k))),
                "smaller (TagName HLC, TagId) must win smaller slot k"
            );
            assert_eq!(settled.attr_hlc.get(AttrKey::TagName(tid)), Some(expected_h));
        }
    }
}

#[test]
fn tags_cross_parent_isolation_bystander_timestamps_and_u64_max_overflow() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let p1 = tag_id(1);
    let p2 = tag_id(2);
    let _ = w.apply_and_fold(&cas, &create_tag_cmd(1, 10, hlc(10, 0, 1), p1, "P1", None, "#111111"));
    let _ = w.apply_and_fold(&cas, &create_tag_cmd(2, 10, hlc(11, 0, 1), p2, "P2", None, "#222222"));

    // Same name under None, p1, and p2 MUST NOT collide
    let c0 = tag_id(6);
    let c1 = tag_id(3);
    let c2 = tag_id(4);
    let out0 = w.apply_and_fold(
        &cas,
        &create_tag_cmd(6, 20, hlc(199, 0, 2), c0, "Topic", None, "#223344"),
    );
    let out1 = w.apply_and_fold(
        &cas,
        &create_tag_cmd(3, 20, hlc(200, 0, 2), c1, "Topic", Some(p1), "#333333"),
    );
    let out2 = w.apply_and_fold(
        &cas,
        &create_tag_cmd(4, 20, hlc(201, 0, 2), c2, "Topic", Some(p2), "#444444"),
    );
    assert!(matches!(out0, AdjudicationOutcome::OrthogonalMerge(_)));
    assert!(matches!(out1, AdjudicationOutcome::OrthogonalMerge(_)));
    assert!(matches!(out2, AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w.snapshot.tags[&c0].name, tname("Topic"));
    assert_eq!(w.snapshot.tags[&c1].name, tname("Topic"));
    assert_eq!(w.snapshot.tags[&c2].name, tname("Topic"));

    // Bystander tag preempted under p1 keeps created_at/updated_at/TagName HLC untouched
    let c1_before = w.snapshot.tags[&c1].clone();
    let c1_hlc_before = w.attr_hlc.get(AttrKey::TagName(c1));
    let preempt_out = w.apply_and_fold(
        &cas,
        &create_tag_cmd(5, 9_999, hlc(50, 0, 1), tag_id(5), "Topic", Some(p1), "#555555"),
    );
    assert!(matches!(
        preempt_out,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::NameSplit,
            effect: Some(_),
        }
    ));
    assert_eq!(w.snapshot.tags[&tag_id(5)].name, tname("Topic"));
    assert_eq!(w.snapshot.tags[&c1].name, tname("Topic (1)"));
    assert_eq!(w.snapshot.tags[&c1].created_at, c1_before.created_at);
    assert_eq!(w.snapshot.tags[&c1].updated_at, c1_before.updated_at);
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(c1)), c1_hlc_before);
    assert_eq!(w.snapshot.tags[&c0].name, tname("Topic"));
    assert_eq!(w.snapshot.tags[&c2].name, tname("Topic"));

    // u64::MAX extreme suffix collision converges across both arrival orders
    let max_name = format!("Tag ({})", u64::MAX);
    let fallback = format!("Tag ({}) (1)", u64::MAX);
    let max_cmds = [
        create_tag_cmd(10, 50, hlc(100, 0, 1), tag_id(50), &max_name, None, "#666666"),
        create_tag_cmd(11, 60, hlc(200, 0, 2), tag_id(51), &max_name, None, "#777777"),
    ];
    let settled = assert_tag_perms_converge(&KernelWorld::default(), &max_cmds);
    assert_eq!(settled.snapshot.tags[&tag_id(50)].name, tname(&max_name));
    assert_eq!(settled.snapshot.tags[&tag_id(51)].name, tname(&fallback));
    assert_eq!(settled.snapshot.tags[&tag_id(51)].created_at, ts(60));
    assert_eq!(settled.snapshot.tags[&tag_id(51)].updated_at, ts(60));
    assert_eq!(settled.attr_hlc.get(AttrKey::TagName(tag_id(51))), Some(hlc(200, 0, 2)));
}

#[test]
fn tags_cascading_preemption_chain_five_factorial_and_equal_hlc_tie_break() {
    let cas = InMemoryCas::default();
    let mut base = KernelWorld::default();
    let parent = tag_id(200);
    let _ = base.apply_and_fold(
        &cas,
        &create_tag_cmd(1, 10, hlc(10, 0, 1), parent, "Root", None, "#101010"),
    );

    // 4! = 24 cascading preemption chain under Some(parent)
    let chain_cmds = [
        create_tag_cmd(20, 1_001, hlc(100, 0, 1), tag_id(11), "Rust", Some(parent), "#111111"),
        create_tag_cmd(21, 1_002, hlc(150, 0, 2), tag_id(12), "Rust (1)", Some(parent), "#222222"),
        create_tag_cmd(22, 1_003, hlc(200, 0, 3), tag_id(13), "Rust", Some(parent), "#333333"),
        create_tag_cmd(23, 1_004, hlc(250, 0, 4), tag_id(14), "Rust (2)", Some(parent), "#444444"),
    ];
    let settled = assert_tag_perms_converge(&base, &chain_cmds);
    assert_eq!(settled.snapshot.tags[&tag_id(11)].name, tname("Rust"));
    assert_eq!(settled.snapshot.tags[&tag_id(12)].name, tname("Rust (1)"));
    assert_eq!(settled.snapshot.tags[&tag_id(13)].name, tname("Rust (2)"));
    assert_eq!(settled.snapshot.tags[&tag_id(14)].name, tname("Rust (3)"));
    for (idx, id) in [tag_id(11), tag_id(12), tag_id(13), tag_id(14)].into_iter().enumerate() {
        let expected_ts = ts(1_001 + idx as i64);
        assert_eq!(settled.snapshot.tags[&id].created_at, expected_ts);
        assert_eq!(settled.snapshot.tags[&id].updated_at, expected_ts);
    }

    // Deterministic 5! = 120 permutation convergence at root (parent_id = None)
    let five_cmds = [
        create_tag_cmd(30, 2_001, hlc(100, 0, 1), tag_id(21), "Rust", None, "#111111"),
        create_tag_cmd(31, 2_002, hlc(120, 0, 2), tag_id(22), "Rust (1)", None, "#222222"),
        create_tag_cmd(32, 2_003, hlc(140, 0, 3), tag_id(23), "Rust", None, "#333333"),
        create_tag_cmd(33, 2_004, hlc(160, 0, 4), tag_id(24), "Rust (2)", None, "#444444"),
        create_tag_cmd(34, 2_005, hlc(180, 0, 5), tag_id(25), "Rust (1)", None, "#555555"),
    ];
    let settled_five = assert_tag_perms_converge(&KernelWorld::default(), &five_cmds);
    assert_eq!(settled_five.snapshot.tags.len(), 5);
    assert_eq!(settled_five.snapshot.tags[&tag_id(21)].name, tname("Rust"));
    assert_eq!(settled_five.snapshot.tags[&tag_id(22)].name, tname("Rust (1)"));
    assert_eq!(settled_five.snapshot.tags[&tag_id(23)].name, tname("Rust (2)"));
    assert_eq!(settled_five.snapshot.tags[&tag_id(24)].name, tname("Rust (3)"));
    assert_eq!(settled_five.snapshot.tags[&tag_id(25)].name, tname("Rust (4)"));

    // Equal-HLC tie-break deterministically awards slot 0 to smaller TagId (31 < 32)
    let tie_cmds = [
        create_tag_cmd(40, 3_001, hlc(500, 0, 1), tag_id(31), "Rust", None, "#888888"),
        create_tag_cmd(41, 3_002, hlc(500, 0, 1), tag_id(32), "Rust", None, "#999999"),
    ];
    let settled_tie = assert_tag_perms_converge(&KernelWorld::default(), &tie_cmds);
    assert_eq!(settled_tie.snapshot.tags[&tag_id(31)].name, tname("Rust"));
    assert_eq!(settled_tie.snapshot.tags[&tag_id(32)].name, tname("Rust (1)"));

    // Non-canonical suffixes coexist with "Stem" via State ① and split literally as (s, 0) -> "{s} (1)"
    let non_canonical = ["Stem (0)", "Stem (01)", "Stem (18446744073709551616)"];
    let mut w_lit = KernelWorld::default();
    assert!(matches!(
        w_lit.apply_and_fold(&cas, &create_tag_cmd(50, 10, hlc(100, 0, 1), tag_id(300), "Stem", None, "#111111")),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    for (idx, literal) in non_canonical.iter().enumerate() {
        let tid = tag_id(301 + idx as u128);
        assert!(matches!(
            w_lit.apply_and_fold(&cas, &create_tag_cmd(51 + idx as u128, 11 + idx as i64, hlc(110 + idx as u64, 0, 1), tid, literal, None, "#222222")),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        assert_eq!(w_lit.snapshot.tags[&tid].name, tname(literal));
    }
    assert_eq!(w_lit.snapshot.tags[&tag_id(300)].name, tname("Stem"));
    for (idx, literal) in non_canonical.iter().enumerate() {
        let pair = [
            create_tag_cmd(60 + idx as u128 * 2, 50, hlc(100, 0, 1), tag_id(400 + idx as u128 * 2), literal, None, "#333333"),
            create_tag_cmd(61 + idx as u128 * 2, 51, hlc(200, 0, 2), tag_id(401 + idx as u128 * 2), literal, None, "#444444"),
        ];
        let settled_lit = assert_tag_perms_converge(&KernelWorld::default(), &pair);
        assert_eq!(settled_lit.snapshot.tags[&tag_id(400 + idx as u128 * 2)].name, tname(literal));
        assert_eq!(
            settled_lit.snapshot.tags[&tag_id(401 + idx as u128 * 2)].name,
            tname(&format!("{literal} (1)"))
        );
    }
}
