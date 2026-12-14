mod common;

use common::{InMemoryCas, KernelWorld, all_permutations, env, hlc, tag_id, tcolor, tname, ts};
use proptest::prelude::*;
use shiro_domain::{FlatTagTree, TagTopoNode, TagValueRule};
use shiro_protocol::{AttrKey, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, AttrClearScope, ReconciliationKind};

fn assert_tag_tree_acyclic(world: &KernelWorld) {
    let tree = FlatTagTree::from_nodes(world.snapshot.tags.values().map(|t| TagTopoNode {
        id: t.id,
        parent_id: t.parent_id,
    }));
    for t in world.snapshot.tags.values() {
        if let Some(p) = t.parent_id {
            assert!(world.snapshot.tags.contains_key(&p));
            assert!(tree.ancestors_with_guard(Some(p)).iter().all(|&a| a != t.id));
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn prop_tag_minimal_cycle_k_2_3_4_converges_across_all_k_factorial_permutations(
        k in 2usize..=4,
        walls in prop::collection::vec(100u64..10_000, 4),
    ) {
        let cas = InMemoryCas::default();
        let mut base = KernelWorld::default();
        for i in 0..k {
            let tid = tag_id((i + 1) as u128);
            let _ = base.apply_and_fold(&cas, &env(
                (i + 1) as u128,
                10,
                hlc(10, 0, (i + 1) as u128),
                LibraryCommand::CreateTag {
                    tag_id: tid,
                    name: tname(&format!("Tag{i}")),
                    parent_id: None,
                    color: tcolor("#112233"),
                    value_rule: TagValueRule::FlagOnly,
                },
            ));
        }
        let moves: Vec<_> = (0..k)
            .map(|i| {
                let src = tag_id((i + 1) as u128);
                let dst = tag_id((((i + 1) % k) + 1) as u128);
                env(
                    (100 + i) as u128,
                    500 + i as i64,
                    hlc(walls[i], 0, (i + 1) as u128),
                    LibraryCommand::MoveTag { tag_id: src, parent_id: Some(dst) },
                )
            })
            .collect();

        let min_idx = (0..k)
            .min_by_key(|&i| (hlc(walls[i], 0, (i + 1) as u128), tag_id((i + 1) as u128)))
            .unwrap();
        let perms = all_permutations(&moves);
        let expected_perm_count: usize = (1..=k).product();
        prop_assert_eq!(perms.len(), expected_perm_count);

        let expected = base.replay_sequence(&cas, &perms[0]);
        assert_tag_tree_acyclic(&expected);
        for (i, &wall) in walls.iter().enumerate().take(k) {
            let tid = tag_id((i + 1) as u128);
            let expected_parent = if i == min_idx {
                None
            } else {
                Some(tag_id((((i + 1) % k) + 1) as u128))
            };
            prop_assert_eq!(expected.snapshot.tags[&tid].parent_id, expected_parent);
            prop_assert_eq!(
                expected.attr_hlc.get(AttrKey::TagParent(tid)),
                Some(hlc(wall, 0, (i + 1) as u128))
            );
        }
        for perm in &perms[1..] {
            prop_assert_eq!(base.replay_sequence(&cas, perm), expected.clone());
        }
    }
}

#[test]
fn move_tag_branch2_simultaneous_detach_prevents_phantom_collision() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let ta = tag_id(1);
    let tb = tag_id(2);

    let _ = w.apply_and_fold(&cas, &env(1, 100, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: ta,
        name: tname("Rust"),
        parent_id: None,
        color: tcolor("#112233"),
        value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 120, hlc(20, 0, 2), LibraryCommand::CreateTag {
        tag_id: tb,
        name: tname("Rust"),
        parent_id: Some(ta),
        color: tcolor("#445566"),
        value_rule: TagValueRule::FlagOnly,
    }));
    let tb_before = w.snapshot.tags[&tb].clone();
    let tb_parent_hlc = w.attr_hlc.get(AttrKey::TagParent(tb));
    let tb_name_hlc = w.attr_hlc.get(AttrKey::TagName(tb));

    let out = w.apply_and_fold(&cas, &env(3, 300, hlc(30, 0, 3), LibraryCommand::MoveTag {
        tag_id: ta,
        parent_id: Some(tb),
    }));
    assert!(matches!(
        out,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(_),
        }
    ));
    assert_tag_tree_acyclic(&w);

    assert_eq!(w.snapshot.tags[&tb].parent_id, None);
    assert_eq!(w.snapshot.tags[&tb].name, tname("Rust"));
    assert_eq!(w.snapshot.tags[&tb].created_at, tb_before.created_at);
    assert_eq!(w.snapshot.tags[&tb].updated_at, tb_before.updated_at);
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(tb)), tb_parent_hlc);
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(tb)), tb_name_hlc);

    assert_eq!(w.snapshot.tags[&ta].parent_id, Some(tb));
    assert_eq!(w.snapshot.tags[&ta].name, tname("Rust"));
    assert_eq!(w.snapshot.tags[&ta].updated_at, ts(300));
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(ta)), Some(hlc(30, 0, 3)));
}

#[test]
fn move_tag_branch1_oldest_incoming_edge_promotes_self_to_root() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let t_root = tag_id(1);
    let ta = tag_id(2);
    let tb = tag_id(3);

    let _ = w.apply_and_fold(&cas, &env(1, 50, hlc(5, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_root, name: tname("Root"), parent_id: None,
        color: tcolor("#000000"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 100, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: ta, name: tname("Rust"), parent_id: Some(t_root),
        color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(3, 120, hlc(40, 0, 2), LibraryCommand::CreateTag {
        tag_id: tb, name: tname("Rust"), parent_id: Some(ta),
        color: tcolor("#445566"), value_rule: TagValueRule::FlagOnly,
    }));
    let tb_before = w.snapshot.tags[&tb].clone();
    let tb_parent_hlc = w.attr_hlc.get(AttrKey::TagParent(tb));

    let out = w.apply_and_fold(&cas, &env(4, 250, hlc(30, 0, 3), LibraryCommand::MoveTag {
        tag_id: ta, parent_id: Some(tb),
    }));
    assert!(matches!(
        out,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(_),
        }
    ));
    assert_tag_tree_acyclic(&w);

    assert_eq!(w.snapshot.tags[&ta].parent_id, None);
    assert_eq!(w.snapshot.tags[&ta].name, tname("Rust"));
    assert_eq!(w.snapshot.tags[&ta].updated_at, ts(250));
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(ta)), Some(hlc(30, 0, 3)));
    assert_eq!(w.snapshot.tags[&tb], tb_before);
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(tb)), tb_parent_hlc);
}

#[test]
fn delete_tag_promotes_multiple_children_in_ascending_tag_id_order_with_name_split() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let t_root = tag_id(1);
    let t_parent = tag_id(2);
    let t_existing = tag_id(10);
    let t_c1 = tag_id(20);
    let t_c2 = tag_id(30);
    let t_c3 = tag_id(40);

    let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_root,
        name: tname("Root"),
        parent_id: None,
        color: tcolor("#112233"),
        value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 12, hlc(12, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_parent,
        name: tname("Parent"),
        parent_id: Some(t_root),
        color: tcolor("#223344"),
        value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(3, 100, hlc(100, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_existing,
        name: tname("Topic"),
        parent_id: Some(t_root),
        color: tcolor("#334455"),
        value_rule: TagValueRule::FlagOnly,
    }));
    // Create 3 direct children under t_parent in non-ascending TagId creation order (40, 20, 30)
    let _ = w.apply_and_fold(&cas, &env(4, 20, hlc(20, 0, 3), LibraryCommand::CreateTag {
        tag_id: t_c3,
        name: tname("Topic (2)"),
        parent_id: Some(t_parent),
        color: tcolor("#445566"),
        value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(5, 50, hlc(50, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_c1,
        name: tname("Topic"),
        parent_id: Some(t_parent),
        color: tcolor("#556677"),
        value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(6, 150, hlc(150, 0, 2), LibraryCommand::CreateTag {
        tag_id: t_c2,
        name: tname("Topic (1)"),
        parent_id: Some(t_parent),
        color: tcolor("#667788"),
        value_rule: TagValueRule::FlagOnly,
    }));

    let before_snaps: Vec<_> = [t_existing, t_c1, t_c2, t_c3]
        .into_iter()
        .map(|id| {
            (
                id,
                w.snapshot.tags[&id].created_at,
                w.snapshot.tags[&id].updated_at,
                w.attr_hlc.get(AttrKey::TagParent(id)),
                w.attr_hlc.get(AttrKey::TagName(id)),
            )
        })
        .collect();

    // DeleteTag(t_parent) promotes t_c1(20), t_c2(30), t_c3(40) in ascending TagId order into Some(t_root)
    match w.apply_and_fold(
        &cas,
        &env(7, 900, hlc(900, 0, 9), LibraryCommand::DeleteTag { tag_id: t_parent }),
    ) {
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::TagDeletePromoteChildren,
            effect: Some(eff),
        } => {
            assert!(eff.hlc_delta.cleared_scopes.contains(&AttrClearScope::TagOwnAttrs(t_parent)));
        }
        other => panic!("expected TagDeletePromoteChildren, got {other:?}"),
    }
    assert_tag_tree_acyclic(&w);
    assert!(!w.snapshot.tags.contains_key(&t_parent));
    assert_eq!(w.tombstones.tags[&t_parent].last_parent_id, Some(t_root));
    assert_eq!(w.tombstones.tags[&t_parent].deleted_hlc, hlc(900, 0, 9));
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_parent)), None);
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_parent)), None);

    // Rule G-7(2) deterministic resolution via preserved TagName watermarks:
    // t_c1 (hlc 50) preempts slot 0 -> t_existing (hlc 100) takes slot 1 -> t_c3 (hlc 20, k0=2) holds slot 2 -> t_c2 (hlc 150) takes slot 3
    assert_eq!(w.snapshot.tags[&t_c1].parent_id, Some(t_root));
    assert_eq!(w.snapshot.tags[&t_c2].parent_id, Some(t_root));
    assert_eq!(w.snapshot.tags[&t_c3].parent_id, Some(t_root));
    assert_eq!(w.snapshot.tags[&t_c1].name, tname("Topic"));
    assert_eq!(w.snapshot.tags[&t_existing].name, tname("Topic (1)"));
    assert_eq!(w.snapshot.tags[&t_c3].name, tname("Topic (2)"));
    assert_eq!(w.snapshot.tags[&t_c2].name, tname("Topic (3)"));

    // All promoted children & bumped sibling keep original created_at, updated_at, TagParent HLC, and TagName HLC untouched
    for (id, created_at, updated_at, parent_hlc, name_hlc) in before_snaps {
        assert_eq!(w.snapshot.tags[&id].created_at, created_at);
        assert_eq!(w.snapshot.tags[&id].updated_at, updated_at);
        assert_eq!(w.attr_hlc.get(AttrKey::TagParent(id)), parent_hlc);
        assert_eq!(w.attr_hlc.get(AttrKey::TagName(id)), name_hlc);
    }
}

fn verify_tag_cycle_custom(ids: &[u128], walls: &[u64], logicals: &[u16], devs: &[u128]) {
    let k = ids.len();
    let cas = InMemoryCas::default();
    let mut base = KernelWorld::default();
    for (i, &id_num) in ids.iter().enumerate() {
        let tid = tag_id(id_num);
        let _ = base.apply_and_fold(&cas, &env(
            (i + 1) as u128,
            10,
            hlc(10, 0, (i + 1) as u128),
            LibraryCommand::CreateTag {
                tag_id: tid,
                name: tname(&format!("CycleTag{i}")),
                parent_id: None,
                color: tcolor("#112233"),
                value_rule: TagValueRule::FlagOnly,
            },
        ));
    }
    let mut specs = Vec::with_capacity(k);
    let mut moves = Vec::with_capacity(k);
    for (i, (((&src_id, &wall), &logical), &dev_id)) in ids
        .iter()
        .zip(walls.iter())
        .zip(logicals.iter())
        .zip(devs.iter())
        .enumerate()
    {
        let dst_opt = ids.get((i + 1) % k).copied();
        assert!(dst_opt.is_some(), "empty cycle ids");
        if let Some(dst_id) = dst_opt {
            let src = tag_id(src_id);
            let dst = tag_id(dst_id);
            let move_hlc = hlc(wall, logical, dev_id);
            specs.push((i, src, dst, move_hlc));
            moves.push(env(
                (100 + i) as u128,
                500 + i as i64,
                move_hlc,
                LibraryCommand::MoveTag { tag_id: src, parent_id: Some(dst) },
            ));
        }
    }
    let min_opt = specs.iter().min_by_key(|&&(_, src, _, h)| (h, src)).map(|&(i, _, _, _)| i);
    assert!(min_opt.is_some(), "empty cycle specs");
    let perms = all_permutations(&moves);
    let split = perms.split_first();
    assert!(split.is_some(), "empty permutations");
    if let (Some(min_idx), Some((first_perm, rest_perms))) = (min_opt, split) {
        let expected = base.replay_sequence(&cas, first_perm);
        assert_tag_tree_acyclic(&expected);
        for &(i, tid, dst, expected_hlc) in &specs {
            let expected_parent = if i == min_idx { None } else { Some(dst) };
            let tag_snap = expected.snapshot.tags.get(&tid);
            assert!(tag_snap.is_some(), "missing tag in expected snapshot: {tid:?}");
            if let Some(tag_snap) = tag_snap {
                assert_eq!(tag_snap.parent_id, expected_parent);
            }
            assert_eq!(expected.attr_hlc.get(AttrKey::TagParent(tid)), Some(expected_hlc));
        }
        for perm in rest_perms {
            assert_eq!(base.replay_sequence(&cas, perm), expected);
        }
    }
}

#[test]
fn tag_minimal_cycle_true_equal_hlc_tie_breaks_by_tag_id_ascending() {
    // True equal HLC (identical wall, logical, AND DeviceId) forces ascending TagId selection
    for k in 2..=4 {
        let ids: Vec<u128> = (1..=k as u128).collect();
        let walls = vec![500u64; k];
        let logicals = vec![1u16; k];
        let same_devs = vec![7u128; k];
        verify_tag_cycle_custom(&ids, &walls, &logicals, &same_devs);
    }
    // Non-monotonic TagId cycle under true equal HLC: tag_id(10) (index 1) MUST be chosen as u_min
    verify_tag_cycle_custom(&[30, 10, 20], &[500, 500, 500], &[0, 0, 0], &[1, 1, 1]);
    // Reversed DeviceId vs TagId: HLC DeviceId order precedes TagId tie-break
    verify_tag_cycle_custom(&[1, 2], &[500, 500], &[0, 0], &[99, 1]);
    verify_tag_cycle_custom(&[1, 2, 3], &[500, 500, 500], &[0, 0, 0], &[30, 20, 10]);
}

#[test]
fn move_tag_cycle_break_branch1_and_branch2_resolve_third_party_collisions_by_preserved_name_hlc() {
    let cas = InMemoryCas::default();

    // 1a) Branch 1 yield: TagName(ta)=200 > TagName(root_rival)=100 > env.hlc=30 -> root_rival keeps "Clash", ta -> "Clash (1)"
    {
        let mut w = KernelWorld::default();
        let (root_p, ta, tb, root_rival) = (tag_id(1), tag_id(2), tag_id(3), tag_id(4));
        let _ = w.apply_and_fold(&cas, &env(1, 5, hlc(5, 0, 1), LibraryCommand::CreateTag {
            tag_id: root_p, name: tname("Container"), parent_id: None, color: tcolor("#111111"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: ta, name: tname("TempA"), parent_id: Some(root_p), color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(3, 200, hlc(200, 0, 1), LibraryCommand::RenameTag {
            tag_id: ta, name: tname("Clash"),
        }));
        let _ = w.apply_and_fold(&cas, &env(4, 40, hlc(40, 0, 2), LibraryCommand::CreateTag {
            tag_id: tb, name: tname("B"), parent_id: Some(ta), color: tcolor("#333333"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(5, 100, hlc(100, 0, 3), LibraryCommand::CreateTag {
            tag_id: root_rival, name: tname("Clash"), parent_id: None, color: tcolor("#444444"), value_rule: TagValueRule::FlagOnly,
        }));
        assert!(matches!(
            w.apply_and_fold(&cas, &env(6, 250, hlc(30, 0, 4), LibraryCommand::MoveTag {
                tag_id: ta, parent_id: Some(tb),
            })),
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::CycleBrokenByOldestEdge, effect: Some(_) }
        ));
        assert_eq!(w.snapshot.tags[&ta].parent_id, None);
        assert_eq!(w.snapshot.tags[&root_rival].name, tname("Clash"));
        assert_eq!(w.snapshot.tags[&ta].name, tname("Clash (1)"));
        assert_tag_tree_acyclic(&w);
    }

    // 1b) Branch 1 preemption: TagName(ta)=10 < TagName(root_rival)=15 < env.hlc=30 -> ta preempts "Clash", root_rival -> "Clash (1)"
    {
        let mut w = KernelWorld::default();
        let (root_p, ta, tb, root_rival) = (tag_id(11), tag_id(12), tag_id(13), tag_id(14));
        let _ = w.apply_and_fold(&cas, &env(1, 5, hlc(5, 0, 1), LibraryCommand::CreateTag {
            tag_id: root_p, name: tname("Container"), parent_id: None, color: tcolor("#111111"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: ta, name: tname("Clash"), parent_id: Some(root_p), color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(3, 40, hlc(40, 0, 2), LibraryCommand::CreateTag {
            tag_id: tb, name: tname("B"), parent_id: Some(ta), color: tcolor("#333333"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(4, 15, hlc(15, 0, 3), LibraryCommand::CreateTag {
            tag_id: root_rival, name: tname("Clash"), parent_id: None, color: tcolor("#444444"), value_rule: TagValueRule::FlagOnly,
        }));
        assert!(matches!(
            w.apply_and_fold(&cas, &env(5, 250, hlc(30, 0, 4), LibraryCommand::MoveTag {
                tag_id: ta, parent_id: Some(tb),
            })),
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::CycleBrokenByOldestEdge, effect: Some(_) }
        ));
        assert_eq!(w.snapshot.tags[&ta].parent_id, None);
        assert_eq!(w.snapshot.tags[&ta].name, tname("Clash"));
        assert_eq!(w.snapshot.tags[&root_rival].name, tname("Clash (1)"));
        assert_eq!(w.snapshot.tags[&root_rival].updated_at, ts(15));
        assert_tag_tree_acyclic(&w);
    }

    // 2) Branch 2: u_min (tb -> None) and tid (ta -> Some(tb)) both collide with third-party siblings,
    // strictly ordered by preserved TagName watermarks (reversed relative to TagParent / env.hlc).
    {
        let mut w = KernelWorld::default();
        let (ta, tb, t_root_rival, t_pid_rival) = (tag_id(21), tag_id(22), tag_id(23), tag_id(24));
        let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: ta, name: tname("Down"), parent_id: None, color: tcolor("#111111"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(2, 20, hlc(20, 0, 2), LibraryCommand::CreateTag {
            tag_id: tb, name: tname("TempUp"), parent_id: Some(ta), color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(3, 150, hlc(150, 0, 2), LibraryCommand::RenameTag {
            tag_id: tb, name: tname("Up"),
        }));
        let _ = w.apply_and_fold(&cas, &env(4, 80, hlc(80, 0, 3), LibraryCommand::CreateTag {
            tag_id: t_root_rival, name: tname("Up"), parent_id: None, color: tcolor("#333333"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(5, 50, hlc(50, 0, 4), LibraryCommand::CreateTag {
            tag_id: t_pid_rival, name: tname("Down"), parent_id: Some(tb), color: tcolor("#444444"), value_rule: TagValueRule::FlagOnly,
        }));
        assert!(matches!(
            w.apply_and_fold(&cas, &env(6, 300, hlc(200, 0, 5), LibraryCommand::MoveTag {
                tag_id: ta, parent_id: Some(tb),
            })),
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::CycleBrokenByOldestEdge, effect: Some(_) }
        ));
        assert_eq!(w.snapshot.tags[&tb].parent_id, None);
        assert_eq!(w.snapshot.tags[&t_root_rival].name, tname("Up"));
        assert_eq!(w.snapshot.tags[&tb].name, tname("Up (1)"));

        assert_eq!(w.snapshot.tags[&ta].parent_id, Some(tb));
        assert_eq!(w.snapshot.tags[&ta].name, tname("Down"));
        assert_eq!(w.snapshot.tags[&t_pid_rival].name, tname("Down (1)"));
        assert_eq!(w.snapshot.tags[&t_pid_rival].updated_at, ts(50));
        assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_pid_rival)), Some(hlc(50, 0, 4)));
        assert_tag_tree_acyclic(&w);
    }
}
