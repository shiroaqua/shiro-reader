mod common;

use common::{InMemoryCas, KernelWorld, all_permutations, env, gname, group_id, hlc, ts};
use proptest::prelude::*;
use shiro_domain::{ArchiveState, FlatGroupTree, GroupId, GroupTopoNode};
use shiro_protocol::{AttrKey, LibraryCommand, RichGroupTombstone};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind};

fn assert_group_tree_acyclic(world: &KernelWorld) {
    let tree = FlatGroupTree::from_nodes(world.snapshot.groups.values().map(|g| GroupTopoNode {
        id: g.id,
        parent_id: g.parent_id,
        archived: g.archive_state.is_archived(),
    }));
    for g in world.snapshot.groups.values() {
        if let Some(p) = g.parent_id {
            assert!(!tree.would_create_cycle(g.id, Some(p)));
            assert!(tree.ancestors_with_guard(Some(p)).iter().all(|&a| a != g.id));
        }
    }
}

fn seed_tombstone_chain_c_to_b_to_a(
    w: &mut KernelWorld,
    a: GroupId,
    b: GroupId,
    c: GroupId,
) -> (RichGroupTombstone, RichGroupTombstone) {
    let tomb_b = RichGroupTombstone {
        group_id: b,
        deleted_hlc: hlc(55, 0, 2),
        last_name: gname("B"),
        last_parent_id: Some(a),
        last_created_at: ts(5),
        last_updated_at: ts(6),
        last_archive_state: ArchiveState::Active,
    };
    let tomb_c = RichGroupTombstone {
        group_id: c,
        deleted_hlc: hlc(65, 0, 3),
        last_name: gname("C"),
        last_parent_id: Some(b),
        last_created_at: ts(7),
        last_updated_at: ts(8),
        last_archive_state: ArchiveState::Active,
    };
    w.tombstones.rich_groups.insert(b, tomb_b.clone());
    w.attr_hlc.insert(AttrKey::GroupParent(b), hlc(50, 0, 2));
    w.attr_hlc.insert(AttrKey::GroupName(b), hlc(5, 0, 2));
    w.tombstones.rich_groups.insert(c, tomb_c.clone());
    w.attr_hlc.insert(AttrKey::GroupParent(c), hlc(60, 0, 3));
    w.attr_hlc.insert(AttrKey::GroupName(c), hlc(7, 0, 3));
    (tomb_b, tomb_c)
}

fn verify_minimal_cycle_k_factorial_custom(
    ids: &[u128],
    walls: &[u64],
    logicals: &[u16],
    devs: &[u128],
) -> Result<(), TestCaseError> {
    let k = ids.len();
    let cas = InMemoryCas::default();
    let mut base = KernelWorld::default();
    for (i, &id_num) in ids.iter().enumerate() {
        let gid = group_id(id_num);
        let cmd = LibraryCommand::CreateGroup {
            group_id: gid,
            name: gname(&format!("Node{i}")),
            parent_id: None,
        };
        let _ = base.apply_and_fold(&cas, &env((i + 1) as u128, 10, hlc(10, 0, (i + 1) as u128), cmd));
    }

    // k concurrent moves forming a single directed cycle u_0 -> u_1 -> ... -> u_{k-1} -> u_0
    let mut specs = Vec::with_capacity(k);
    let mut moves = Vec::with_capacity(k);
    for (i, (((&src_id, &wall), &logical), &dev_id)) in ids
        .iter()
        .zip(walls.iter())
        .zip(logicals.iter())
        .zip(devs.iter())
        .enumerate()
    {
        let dst_id = ids
            .get((i + 1) % k)
            .copied()
            .ok_or_else(|| TestCaseError::fail("non-empty cycle ids"))?;
        let src = group_id(src_id);
        let dst = group_id(dst_id);
        let occurred_ms = 500 + i64::try_from(i).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let move_hlc = hlc(wall, logical, dev_id);
        specs.push((i, src, dst, move_hlc, ts(occurred_ms)));
        moves.push(env(
            (100 + i) as u128,
            occurred_ms,
            move_hlc,
            LibraryCommand::MoveGroup { group_id: src, parent_id: Some(dst) },
        ));
    }
    prop_assert_eq!(moves.len(), k);

    let min_idx = specs
        .iter()
        .min_by_key(|&&(_, src, _, move_hlc, _)| (move_hlc, src))
        .map(|&(i, _, _, _, _)| i)
        .ok_or_else(|| TestCaseError::fail("k >= 2 is non-empty"))?;
    let perms = all_permutations(&moves);
    let expected_perm_count: usize = (1..=k).product();
    prop_assert_eq!(perms.len(), expected_perm_count);

    let first_perm = perms.first().ok_or_else(|| TestCaseError::fail("non-empty permutations"))?;
    let expected = base.replay_sequence(&cas, first_perm);
    assert_group_tree_acyclic(&expected);
    for &(i, gid, dst, expected_hlc, expected_ts) in &specs {
        let expected_parent = if i == min_idx { None } else { Some(dst) };
        let group = expected
            .snapshot
            .groups
            .get(&gid)
            .ok_or_else(|| TestCaseError::fail("missing group in expected snapshot"))?;
        prop_assert_eq!(group.parent_id, expected_parent);
        prop_assert_eq!(group.updated_at, expected_ts);
        prop_assert_eq!(expected.attr_hlc.get(AttrKey::GroupParent(gid)), Some(expected_hlc));
    }

    for perm in &perms {
        let mut w = base.clone();
        for (step, cmd_env) in perm.iter().enumerate() {
            let out = w.apply_and_fold(&cas, cmd_env);
            if step + 1 < k {
                let is_orthogonal = matches!(out, AdjudicationOutcome::OrthogonalMerge(_));
                prop_assert!(
                    is_orthogonal,
                    "expected OrthogonalMerge before cycle closes, got {out:?}"
                );
            } else {
                let is_cycle_broken = matches!(
                    out,
                    AdjudicationOutcome::SemanticReconciliation {
                        kind: ReconciliationKind::CycleBrokenByOldestEdge,
                        effect: Some(_),
                    }
                );
                prop_assert!(is_cycle_broken, "expected CycleBrokenByOldestEdge, got {out:?}");
            }
        }
        prop_assert_eq!(w, expected.clone());
    }
    Ok(())
}

fn verify_minimal_cycle_k_factorial(
    k: usize,
    walls: &[u64],
    logicals: &[u16],
) -> Result<(), TestCaseError> {
    let ids: Vec<u128> = (1..=k as u128).collect();
    let devs: Vec<u128> = (1..=k as u128).collect();
    let walls_k: Vec<u64> = walls.iter().copied().take(k).collect();
    let logicals_k: Vec<u16> = logicals.iter().copied().take(k).collect();
    verify_minimal_cycle_k_factorial_custom(&ids, &walls_k, &logicals_k, &devs)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn prop_group_minimal_cycle_k_2_3_4_converges_across_all_k_factorial_permutations(
        k in 2usize..=4,
        walls in prop::collection::vec(100u64..10_000, 4),
        logicals in prop::collection::vec(0u16..16, 4),
    ) {
        verify_minimal_cycle_k_factorial(k, &walls, &logicals)?;
    }
}

#[test]
fn minimal_cycle_k_2_3_4_explicit_k_factorial_and_equal_hlc_group_id_tiebreak() {
    for k in 2..=4 {
        verify_minimal_cycle_k_factorial(k, &[300, 150, 450, 220], &[0, 0, 0, 0]).unwrap();
        // True identical HLC (same wall, logical, AND DeviceId) forces GroupId ascending tie-break!
        let ids: Vec<u128> = (1..=k as u128).collect();
        let same_devs = vec![7u128; k];
        verify_minimal_cycle_k_factorial_custom(&ids, &[500, 500, 500, 500][..k], &[1, 1, 1, 1][..k], &same_devs).unwrap();
    }
    // Non-monotonic GroupId order in cycle under true equal HLC: min GroupId (10, at index 1) MUST be promoted to None
    verify_minimal_cycle_k_factorial_custom(&[30, 10, 20], &[500, 500, 500], &[0, 0, 0], &[1, 1, 1]).unwrap();
    // Reversed DeviceId vs GroupId: group_id(2) has smaller DeviceId (1 < 99), so HLC beats GroupId tie-break
    verify_minimal_cycle_k_factorial_custom(&[1, 2], &[500, 500], &[0, 0], &[99, 1]).unwrap();
    verify_minimal_cycle_k_factorial_custom(&[1, 2, 3], &[500, 500, 500], &[0, 0, 0], &[30, 20, 10]).unwrap();
}

#[test]
fn branch1_virtual_graph_precheck_skips_zombie_parent_chain_resurrection() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let (a, b, c) = (group_id(1), group_id(2), group_id(3));

    let _ = w.apply_and_fold(&cas, &env(
        1, 10, hlc(10, 0, 1),
        LibraryCommand::CreateGroup { group_id: a, name: gname("A"), parent_id: None },
    ));
    // Pre-archive primary moved group A to verify Branch 1 NEVER mutates gid.archived_at
    let _ = w.apply_and_fold(&cas, &env(
        11, 15, hlc(15, 0, 1),
        LibraryCommand::ArchiveGroup { group_id: a, archived: true },
    ));
    // Seed RichGroupTombstones C -> B -> A with higher persistent ParentRef HLCs (50, 60).
    let (tomb_b, tomb_c) = seed_tombstone_chain_c_to_b_to_a(&mut w, a, b, c);

    // Incoming MoveGroup(A, Some(C)) with older HLC 20 < 50 triggers Branch 1.
    let out = w.apply_and_fold(&cas, &env(
        2, 200, hlc(20, 0, 4),
        LibraryCommand::MoveGroup { group_id: a, parent_id: Some(c) },
    ));
    match out {
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(eff),
        } => {
            assert!(
                eff.tombstone_delta.removed_rich_groups.is_empty(),
                "Branch 1 MUST skip parent-chain resurrection"
            );
        }
        other => panic!("expected CycleBrokenByOldestEdge Branch 1, got {other:?}"),
    }
    assert_eq!(w.snapshot.groups[&a].parent_id, None);
    assert_eq!(w.snapshot.groups[&a].updated_at, ts(200));
    assert_eq!(w.snapshot.groups[&a].archive_state, ArchiveState::Archived { archived_at: ts(15) });
    assert_eq!(w.attr_hlc.get(AttrKey::GroupArchive(a)), Some(hlc(15, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(a)), Some(hlc(20, 0, 4)));
    assert!(!w.snapshot.groups.contains_key(&b), "zombie B MUST NOT be resurrected");
    assert!(!w.snapshot.groups.contains_key(&c), "zombie C MUST NOT be resurrected");
    assert_eq!(w.tombstones.rich_groups.get(&b), Some(&tomb_b));
    assert_eq!(w.tombstones.rich_groups.get(&c), Some(&tomb_c));
    assert_group_tree_acyclic(&w);
}

#[test]
fn branch1_non_root_group_promotes_to_root_without_resurrecting_tombstone_chain() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let (root, a, b, c) = (group_id(10), group_id(1), group_id(2), group_id(3));

    let _ = w.apply_and_fold(&cas, &env(
        1, 5, hlc(5, 0, 10),
        LibraryCommand::CreateGroup { group_id: root, name: gname("Root"), parent_id: None },
    ));
    let _ = w.apply_and_fold(&cas, &env(
        2, 10, hlc(10, 0, 1),
        LibraryCommand::CreateGroup { group_id: a, name: gname("A"), parent_id: Some(root) },
    ));
    let (tomb_b, tomb_c) = seed_tombstone_chain_c_to_b_to_a(&mut w, a, b, c);

    let out = w.apply_and_fold(&cas, &env(
        3, 250, hlc(20, 0, 4),
        LibraryCommand::MoveGroup { group_id: a, parent_id: Some(c) },
    ));
    match out {
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(eff),
        } => {
            assert!(eff.tombstone_delta.removed_rich_groups.is_empty());
        }
        other => panic!("expected CycleBrokenByOldestEdge Branch 1, got {other:?}"),
    }
    assert_eq!(w.snapshot.groups[&a].parent_id, None);
    assert_eq!(w.snapshot.groups[&a].updated_at, ts(250));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(a)), Some(hlc(20, 0, 4)));
    assert_eq!(w.snapshot.groups[&root].parent_id, None);
    assert!(!w.snapshot.groups.contains_key(&b));
    assert!(!w.snapshot.groups.contains_key(&c));
    assert_eq!(w.tombstones.rich_groups.get(&b), Some(&tomb_b));
    assert_eq!(w.tombstones.rich_groups.get(&c), Some(&tomb_c));
    assert_group_tree_acyclic(&w);
}

#[test]
fn branch2_simultaneous_detach_prevents_phantom_name_collision_and_preserves_umin_timestamps() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let (ga, gb) = (group_id(1), group_id(2));

    // G_a ("Alpha") at root None; G_b ("Alpha") under Some(G_a) -> both legal & distinct parents.
    let _ = w.apply_and_fold(&cas, &env(
        1, 100, hlc(10, 0, 1),
        LibraryCommand::CreateGroup { group_id: ga, name: gname("Alpha"), parent_id: None },
    ));
    // Pre-archive primary moved group ga as well as u_min gb to verify NEITHER loses archived_at
    let _ = w.apply_and_fold(&cas, &env(
        11, 110, hlc(15, 0, 1),
        LibraryCommand::ArchiveGroup { group_id: ga, archived: true },
    ));
    let _ = w.apply_and_fold(&cas, &env(
        2, 120, hlc(20, 0, 2),
        LibraryCommand::CreateGroup { group_id: gb, name: gname("Alpha"), parent_id: Some(ga) },
    ));
    let _ = w.apply_and_fold(&cas, &env(
        3, 130, hlc(25, 0, 2),
        LibraryCommand::ArchiveGroup { group_id: gb, archived: true },
    ));
    let gb_before = w.snapshot.groups[&gb].clone();
    let gb_parent_hlc_before = w.attr_hlc.get(AttrKey::GroupParent(gb));
    let gb_name_hlc_before = w.attr_hlc.get(AttrKey::GroupName(gb));
    let gb_archive_hlc_before = w.attr_hlc.get(AttrKey::GroupArchive(gb));

    // MoveGroup(G_a -> Some(G_b)) with HLC 30 > G_b's ParentRef HLC 20 triggers Branch 2.
    let out = w.apply_and_fold(&cas, &env(
        4, 300, hlc(30, 0, 3),
        LibraryCommand::MoveGroup { group_id: ga, parent_id: Some(gb) },
    ));
    assert!(matches!(
        out,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(_),
        }
    ));
    // Simultaneous detach MUST leave BOTH groups named exact "Alpha" (ZERO phantom "Alpha (1)").
    assert_eq!(w.snapshot.groups[&gb].parent_id, None);
    assert_eq!(w.snapshot.groups[&gb].name, gname("Alpha"));
    assert_eq!(w.snapshot.groups[&gb].created_at, gb_before.created_at);
    assert_eq!(w.snapshot.groups[&gb].updated_at, gb_before.updated_at);
    assert_eq!(w.snapshot.groups[&gb].archive_state, gb_before.archive_state);
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(gb)), gb_parent_hlc_before);
    assert_eq!(w.attr_hlc.get(AttrKey::GroupName(gb)), gb_name_hlc_before);
    assert_eq!(w.attr_hlc.get(AttrKey::GroupArchive(gb)), gb_archive_hlc_before);

    assert_eq!(w.snapshot.groups[&ga].parent_id, Some(gb));
    assert_eq!(w.snapshot.groups[&ga].name, gname("Alpha"));
    assert_eq!(w.snapshot.groups[&ga].updated_at, ts(300));
    assert_eq!(w.snapshot.groups[&ga].archive_state, ArchiveState::Archived { archived_at: ts(110) });
    assert_eq!(w.attr_hlc.get(AttrKey::GroupArchive(ga)), Some(hlc(15, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(ga)), Some(hlc(30, 0, 3)));
    assert_group_tree_acyclic(&w);
}

#[test]
fn branch2_virtual_cycle_with_rich_tombstones_resurrects_first_then_breaks_at_umin() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let (a, b, c) = (group_id(1), group_id(2), group_id(3));

    let _ = w.apply_and_fold(&cas, &env(
        1, 10, hlc(10, 0, 1),
        LibraryCommand::CreateGroup { group_id: a, name: gname("A"), parent_id: None },
    ));
    let _ = w.apply_and_fold(&cas, &env(
        2, 15, hlc(15, 0, 1),
        LibraryCommand::ArchiveGroup { group_id: a, archived: true },
    ));
    let (tomb_b, _tomb_c) = seed_tombstone_chain_c_to_b_to_a(&mut w, a, b, c);
    // B has ParentRef=50, C has ParentRef=60. MoveGroup(A, Some(C)) with HLC=70 > 50 hits Branch 2!
    let out = w.apply_and_fold(&cas, &env(
        3, 300, hlc(70, 0, 4),
        LibraryCommand::MoveGroup { group_id: a, parent_id: Some(c) },
    ));
    match out {
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(eff),
        } => {
            assert!(eff.tombstone_delta.removed_rich_groups.contains(&b));
            assert!(eff.tombstone_delta.removed_rich_groups.contains(&c));
        }
        other => panic!("expected Branch 2 CycleBrokenByOldestEdge resurrecting C->B, got {other:?}"),
    }
    assert!(w.snapshot.groups.contains_key(&b));
    assert!(w.snapshot.groups.contains_key(&c));
    assert!(!w.tombstones.rich_groups.contains_key(&b));
    assert!(!w.tombstones.rich_groups.contains_key(&c));

    // u_min = B promoted to None with original timestamps, archive_state, and ParentRef=50 preserved
    assert_eq!(w.snapshot.groups[&b].parent_id, None);
    assert_eq!(w.snapshot.groups[&b].created_at, tomb_b.last_created_at);
    assert_eq!(w.snapshot.groups[&b].updated_at, tomb_b.last_updated_at);
    assert_eq!(w.snapshot.groups[&b].archive_state, tomb_b.last_archive_state);
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(b)), Some(hlc(50, 0, 2)));

    // C stays under B; A moves under C with GroupParent(A) = 70 and archived_at preserved
    assert_eq!(w.snapshot.groups[&c].parent_id, Some(b));
    assert_eq!(w.snapshot.groups[&a].parent_id, Some(c));
    assert_eq!(w.snapshot.groups[&a].updated_at, ts(300));
    assert_eq!(w.snapshot.groups[&a].archive_state, ArchiveState::Archived { archived_at: ts(15) });
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(a)), Some(hlc(70, 0, 4)));
    assert_group_tree_acyclic(&w);
}

#[test]
fn cycle_break_branch1_and_branch2_resolve_third_party_sibling_collisions_by_preserved_name_hlc() {
    let cas = InMemoryCas::default();

    // 1a) Branch 1 yield: GroupName(a)=200 > GroupName(root_rival)=100 > env.hlc=30 -> root_rival keeps "Clash", a -> "Clash (1)"
    {
        let mut w = KernelWorld::default();
        let (root_p, a, b, root_rival) = (group_id(1), group_id(2), group_id(3), group_id(4));
        let _ = w.apply_and_fold(&cas, &env(1, 5, hlc(5, 0, 1), LibraryCommand::CreateGroup {
            group_id: root_p, name: gname("Container"), parent_id: None,
        }));
        let _ = w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: a, name: gname("TempA"), parent_id: Some(root_p),
        }));
        let _ = w.apply_and_fold(&cas, &env(3, 200, hlc(200, 0, 1), LibraryCommand::RenameGroup {
            group_id: a, name: gname("Clash"),
        }));
        let _ = w.apply_and_fold(&cas, &env(4, 40, hlc(40, 0, 2), LibraryCommand::CreateGroup {
            group_id: b, name: gname("B"), parent_id: Some(a),
        }));
        let _ = w.apply_and_fold(&cas, &env(5, 100, hlc(100, 0, 3), LibraryCommand::CreateGroup {
            group_id: root_rival, name: gname("Clash"), parent_id: None,
        }));
        // MoveGroup(a -> b) with env.hlc=30 < ParentRef(b)=40 hits Branch 1; must use GroupName(a)=200, NOT env.hlc=30
        assert!(matches!(
            w.apply_and_fold(&cas, &env(6, 250, hlc(30, 0, 4), LibraryCommand::MoveGroup {
                group_id: a, parent_id: Some(b),
            })),
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::CycleBrokenByOldestEdge, effect: Some(_) }
        ));
        assert_eq!(w.snapshot.groups[&a].parent_id, None);
        assert_eq!(w.snapshot.groups[&root_rival].name, gname("Clash"));
        assert_eq!(w.snapshot.groups[&a].name, gname("Clash (1)"));
        assert_group_tree_acyclic(&w);
    }

    // 1b) Branch 1 preemption: GroupName(a)=10 < GroupName(root_rival)=15 < env.hlc=30 -> a preempts "Clash", root_rival -> "Clash (1)"
    {
        let mut w = KernelWorld::default();
        let (root_p, a, b, root_rival) = (group_id(11), group_id(12), group_id(13), group_id(14));
        let _ = w.apply_and_fold(&cas, &env(1, 5, hlc(5, 0, 1), LibraryCommand::CreateGroup {
            group_id: root_p, name: gname("Container"), parent_id: None,
        }));
        let _ = w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: a, name: gname("Clash"), parent_id: Some(root_p),
        }));
        let _ = w.apply_and_fold(&cas, &env(3, 40, hlc(40, 0, 2), LibraryCommand::CreateGroup {
            group_id: b, name: gname("B"), parent_id: Some(a),
        }));
        let _ = w.apply_and_fold(&cas, &env(4, 15, hlc(15, 0, 3), LibraryCommand::CreateGroup {
            group_id: root_rival, name: gname("Clash"), parent_id: None,
        }));
        assert!(matches!(
            w.apply_and_fold(&cas, &env(5, 250, hlc(30, 0, 4), LibraryCommand::MoveGroup {
                group_id: a, parent_id: Some(b),
            })),
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::CycleBrokenByOldestEdge, effect: Some(_) }
        ));
        assert_eq!(w.snapshot.groups[&a].parent_id, None);
        assert_eq!(w.snapshot.groups[&a].name, gname("Clash"));
        assert_eq!(w.snapshot.groups[&root_rival].name, gname("Clash (1)"));
        assert_eq!(w.snapshot.groups[&root_rival].updated_at, ts(15));
        assert_group_tree_acyclic(&w);
    }

    // 2) Branch 2: BOTH u_min (gb -> None) and gid (ga -> Some(gb)) collide with third-party siblings,
    // with NameField order reversed relative to ParentRef / env.hlc!
    {
        let mut w = KernelWorld::default();
        let (ga, gb, g_root_rival, g_pid_rival) = (group_id(21), group_id(22), group_id(23), group_id(24));
        // ga has GroupName=10 ("Down"), gb has GroupParent=20 and GroupName=150 ("Up")
        let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: ga, name: gname("Down"), parent_id: None,
        }));
        let _ = w.apply_and_fold(&cas, &env(2, 20, hlc(20, 0, 2), LibraryCommand::CreateGroup {
            group_id: gb, name: gname("TempUp"), parent_id: Some(ga),
        }));
        let _ = w.apply_and_fold(&cas, &env(3, 150, hlc(150, 0, 2), LibraryCommand::RenameGroup {
            group_id: gb, name: gname("Up"),
        }));
        // Root third-party "Up" with GroupName=80 (GroupParent(gb)=20 < 80 < GroupName(gb)=150)
        let _ = w.apply_and_fold(&cas, &env(4, 80, hlc(80, 0, 3), LibraryCommand::CreateGroup {
            group_id: g_root_rival, name: gname("Up"), parent_id: None,
        }));
        // Under gb third-party "Down" with GroupName=50 (GroupName(ga)=10 < 50 < env.hlc=200)
        let _ = w.apply_and_fold(&cas, &env(5, 50, hlc(50, 0, 4), LibraryCommand::CreateGroup {
            group_id: g_pid_rival, name: gname("Down"), parent_id: Some(gb),
        }));

        assert!(matches!(
            w.apply_and_fold(&cas, &env(6, 300, hlc(200, 0, 5), LibraryCommand::MoveGroup {
                group_id: ga, parent_id: Some(gb),
            })),
            AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::CycleBrokenByOldestEdge, effect: Some(_) }
        ));
        assert_eq!(w.snapshot.groups[&gb].parent_id, None);
        assert_eq!(w.snapshot.groups[&g_root_rival].name, gname("Up"), "root_rival (80) beats gb GroupName (150), NOT ParentRef (20)");
        assert_eq!(w.snapshot.groups[&gb].name, gname("Up (1)"));

        assert_eq!(w.snapshot.groups[&ga].parent_id, Some(gb));
        assert_eq!(w.snapshot.groups[&ga].name, gname("Down"), "ga preserved GroupName (10) beats pid_rival (50), NOT env.hlc (200)");
        assert_eq!(w.snapshot.groups[&g_pid_rival].name, gname("Down (1)"));
        assert_eq!(w.snapshot.groups[&g_pid_rival].updated_at, ts(50));
        assert_eq!(w.attr_hlc.get(AttrKey::GroupName(g_pid_rival)), Some(hlc(50, 0, 4)));
        assert_group_tree_acyclic(&w);
    }
}
