mod common;

use std::collections::BTreeSet;

use common::{
    InMemoryCas, KernelWorld, book_id, env, fsize, gname, group_id, hash, hlc, tag_id, tcolor,
    title, tname, ts,
};
use shiro_domain::{
    ArchiveState, BookType, FlatGroupTree, GroupId, GroupTopoNode, PageCount, TagId, TagValueRule,
};
use shiro_protocol::{AttrKey, LibraryCommand, RichGroupTombstone, TagTombstone};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind};

fn insert_rich_tomb_with_name_hlc(
    w: &mut KernelWorld,
    id_n: u128,
    parent: Option<GroupId>,
    name: &str,
    name_hlc_wall: u64,
    p_hlc: u64,
) {
    let gid = group_id(id_n);
    w.tombstones.rich_groups.insert(gid, RichGroupTombstone {
        group_id: gid, deleted_hlc: hlc(50, 0, 1), last_name: gname(name),
        last_parent_id: parent, last_created_at: ts(10), last_updated_at: ts(12),
        last_archive_state: ArchiveState::Active,
    });
    w.attr_hlc.insert(AttrKey::GroupCreate(gid), hlc(10, 0, 1));
    w.attr_hlc.insert(AttrKey::GroupName(gid), hlc(name_hlc_wall, 0, 1));
    w.attr_hlc.insert(AttrKey::GroupParent(gid), hlc(p_hlc, 0, 1));
    w.attr_hlc.insert(AttrKey::GroupArchive(gid), hlc(10, 0, 1));
}

fn insert_rich_tomb(w: &mut KernelWorld, id_n: u128, parent: Option<GroupId>, name: &str, p_hlc: u64) {
    insert_rich_tomb_with_name_hlc(w, id_n, parent, name, 10, p_hlc);
}

fn insert_tag_tomb(w: &mut KernelWorld, id_n: u128, deleted_wall: u64, parent: Option<TagId>) {
    let tid = tag_id(id_n);
    w.tombstones.tags.insert(tid, TagTombstone {
        tag_id: tid, deleted_hlc: hlc(deleted_wall, 0, 1), last_parent_id: parent,
    });
}

fn assert_group_tree_acyclic(w: &KernelWorld) {
    let groups = &w.snapshot.groups;
    for &start in groups.keys() {
        let mut visited = BTreeSet::new();
        let mut cursor = Some(start);
        while let Some(id) = cursor {
            assert!(visited.insert(id), "cycle detected in resurrected group tree at {id:?}");
            assert!(groups.contains_key(&id), "live group parent {id:?} must exist in snapshot");
            cursor = groups[&id].parent_id;
        }
    }
    let tree = FlatGroupTree::from_nodes(groups.values().map(|g| GroupTopoNode {
        id: g.id, parent_id: g.parent_id, archived: g.archive_state.is_archived(),
    }));
    for g in groups.values() {
        if let Some(parent) = g.parent_id {
            assert!(!tree.would_create_cycle(g.id, Some(parent)));
            assert!(tree.would_create_cycle(parent, Some(g.id)));
        }
    }
}

fn assert_tag_tree_acyclic(w: &KernelWorld) {
    let tags = &w.snapshot.tags;
    for &start in tags.keys() {
        let mut visited = BTreeSet::new();
        let mut cursor = Some(start);
        while let Some(id) = cursor {
            assert!(visited.insert(id), "cycle detected in tag tree at {id:?}");
            assert!(tags.contains_key(&id), "live tag parent {id:?} must exist in snapshot");
            cursor = tags[&id].parent_id;
        }
    }
}

#[test]
fn rich_group_tombstone_add_book_and_create_group_cycles_and_dangling_terminate_via_visited_guard() {
    let (h1, h2) = (hash(1), hash(2));
    let cas = InMemoryCas::default()
        .with_entry(h1, BookType::Epub, fsize(128))
        .with_entry(h2, BookType::Pdf, fsize(256));

    // Case A: 2-cycle G1 <-> G2 resurrected via AddBook
    let mut w2 = KernelWorld::default();
    insert_rich_tomb(&mut w2, 1, Some(group_id(2)), "G1", 20);
    insert_rich_tomb(&mut w2, 2, Some(group_id(1)), "G2", 21);
    let out = w2.apply_and_fold(&cas, &env(1, 100, hlc(100, 0, 2), LibraryCommand::AddBook {
        book_id: book_id(1), file_hash: h1, book_type: BookType::Epub, file_size: fsize(128),
        page_count: PageCount::new(1), title: title("Safe"), group_id: Some(group_id(1)),
    }));
    assert!(matches!(
        out,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::GroupResurrection,
            effect: Some(_),
        }
    ));
    assert_eq!(w2.snapshot.books[&book_id(1)].group_id, Some(group_id(1)));
    assert_eq!(w2.snapshot.groups[&group_id(1)].parent_id, Some(group_id(2)));
    assert_eq!(w2.snapshot.groups[&group_id(2)].parent_id, None, "cycle break attaches top visited ancestor to None");
    for (id_n, p_hlc) in [(1, 20), (2, 21)] {
        assert!(!w2.tombstones.rich_groups.contains_key(&group_id(id_n)));
        assert_eq!(w2.attr_hlc.get(AttrKey::GroupParent(group_id(id_n))), Some(hlc(p_hlc, 0, 1)));
    }
    assert_group_tree_acyclic(&w2);

    // Case B: 3-cycle G1 -> G2 -> G3 -> G1 resurrected via CreateGroup
    let mut w3 = KernelWorld::default();
    insert_rich_tomb(&mut w3, 1, Some(group_id(2)), "A", 11);
    insert_rich_tomb(&mut w3, 2, Some(group_id(3)), "B", 12);
    insert_rich_tomb(&mut w3, 3, Some(group_id(1)), "C", 13);
    let out3 = w3.apply_and_fold(&cas, &env(2, 100, hlc(100, 0, 2), LibraryCommand::CreateGroup {
        group_id: group_id(10), name: gname("Child"), parent_id: Some(group_id(1)),
    }));
    assert!(matches!(
        out3,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::GroupResurrection,
            effect: Some(_),
        }
    ));
    assert_eq!(w3.snapshot.groups[&group_id(10)].parent_id, Some(group_id(1)));
    assert_eq!(w3.snapshot.groups[&group_id(1)].parent_id, Some(group_id(2)));
    assert_eq!(w3.snapshot.groups[&group_id(2)].parent_id, Some(group_id(3)));
    assert_eq!(w3.snapshot.groups[&group_id(3)].parent_id, None);
    for (id_n, p_hlc) in [(1, 11), (2, 12), (3, 13)] {
        assert!(!w3.tombstones.rich_groups.contains_key(&group_id(id_n)));
        assert_eq!(w3.attr_hlc.get(AttrKey::GroupParent(group_id(id_n))), Some(hlc(p_hlc, 0, 1)));
    }
    assert_group_tree_acyclic(&w3);

    // Case C: self-loop G5 -> G5 & dangling G6 -> G999, G7 -> G998 via CreateGroup + AddBook
    let mut w_self = KernelWorld::default();
    insert_rich_tomb(&mut w_self, 5, Some(group_id(5)), "SelfLoop", 15);
    insert_rich_tomb(&mut w_self, 6, Some(group_id(999)), "Dangling", 16);
    insert_rich_tomb(&mut w_self, 7, Some(group_id(998)), "BookDangling", 17);
    let c5 = w_self.apply_and_fold(&cas, &env(3, 100, hlc(100, 0, 2), LibraryCommand::CreateGroup {
        group_id: group_id(50), name: gname("C5"), parent_id: Some(group_id(5)),
    }));
    let c6 = w_self.apply_and_fold(&cas, &env(4, 101, hlc(101, 0, 2), LibraryCommand::CreateGroup {
        group_id: group_id(60), name: gname("C6"), parent_id: Some(group_id(6)),
    }));
    let b7 = w_self.apply_and_fold(&cas, &env(5, 102, hlc(102, 0, 2), LibraryCommand::AddBook {
        book_id: book_id(2), file_hash: h2, book_type: BookType::Pdf, file_size: fsize(256),
        page_count: PageCount::new(4), title: title("DanglingBook"), group_id: Some(group_id(7)),
    }));
    for outcome in [&c5, &c6, &b7] {
        assert!(matches!(
            outcome,
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::GroupResurrection,
                effect: Some(_),
            }
        ));
    }
    for (id_n, p_hlc) in [(5, 15), (6, 16), (7, 17)] {
        assert_eq!(w_self.snapshot.groups[&group_id(id_n)].parent_id, None);
        assert_eq!(w_self.attr_hlc.get(AttrKey::GroupParent(group_id(id_n))), Some(hlc(p_hlc, 0, 1)));
        assert!(!w_self.tombstones.rich_groups.contains_key(&group_id(id_n)));
    }
    assert_eq!(w_self.snapshot.groups[&group_id(50)].parent_id, Some(group_id(5)));
    assert_eq!(w_self.snapshot.groups[&group_id(60)].parent_id, Some(group_id(6)));
    assert_eq!(w_self.snapshot.books[&book_id(2)].group_id, Some(group_id(7)));
    assert!(!w_self.snapshot.groups.contains_key(&group_id(999)));
    assert!(!w_self.snapshot.groups.contains_key(&group_id(998)));
    assert_group_tree_acyclic(&w_self);
}

#[test]
fn rich_group_tombstone_move_group_cycles_self_loop_and_dangling_terminate_via_visited_guard() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let g_live = group_id(70);
    let init = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
        group_id: g_live, name: gname("LiveMover"), parent_id: None,
    }));
    assert!(matches!(init, AdjudicationOutcome::OrthogonalMerge(_)));

    // 2-cycle G71 <-> G72, 3-cycle G73 -> G74 -> G75 -> G73, self-loop G76 -> G76, dangling G77 -> G78 -> G999
    insert_rich_tomb(&mut w, 71, Some(group_id(72)), "M2A", 21);
    insert_rich_tomb(&mut w, 72, Some(group_id(71)), "M2B", 22);
    insert_rich_tomb(&mut w, 73, Some(group_id(74)), "M3A", 23);
    insert_rich_tomb(&mut w, 74, Some(group_id(75)), "M3B", 24);
    insert_rich_tomb(&mut w, 75, Some(group_id(73)), "M3C", 25);
    insert_rich_tomb(&mut w, 76, Some(group_id(76)), "MSelf", 26);
    insert_rich_tomb(&mut w, 77, Some(group_id(78)), "MDang1", 27);
    insert_rich_tomb(&mut w, 78, Some(group_id(999)), "MDang2", 28);

    for (seq, wall, target, root_ancestor) in [
        (2, 100, group_id(71), group_id(72)),
        (3, 110, group_id(73), group_id(75)),
        (4, 120, group_id(76), group_id(76)),
        (5, 130, group_id(77), group_id(78)),
    ] {
        let out = w.apply_and_fold(&cas, &env(seq, wall, hlc(wall as u64, 0, 2), LibraryCommand::MoveGroup {
            group_id: g_live, parent_id: Some(target),
        }));
        assert!(matches!(
            out,
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::GroupResurrection,
                effect: Some(_),
            }
        ));
        assert_eq!(w.snapshot.groups[&g_live].parent_id, Some(target));
        assert_eq!(w.snapshot.groups[&root_ancestor].parent_id, None);
        assert_group_tree_acyclic(&w);
    }

    assert_eq!(w.snapshot.groups[&group_id(71)].parent_id, Some(group_id(72)));
    assert_eq!(w.snapshot.groups[&group_id(73)].parent_id, Some(group_id(74)));
    assert_eq!(w.snapshot.groups[&group_id(74)].parent_id, Some(group_id(75)));
    assert_eq!(w.snapshot.groups[&group_id(77)].parent_id, Some(group_id(78)));
    for (id_n, p_hlc) in [(71, 21), (72, 22), (73, 23), (74, 24), (75, 25), (76, 26), (77, 27), (78, 28)] {
        assert!(!w.tombstones.rich_groups.contains_key(&group_id(id_n)));
        assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(group_id(id_n))), Some(hlc(p_hlc, 0, 1)));
    }
    assert!(!w.snapshot.groups.contains_key(&group_id(999)));
}

#[test]
fn tag_tombstone_create_and_move_cyclic_dangling_multihop_and_self_resolving_backtrack_terminate() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let (t_root, t_live, t_mover) = (tag_id(1), tag_id(2), tag_id(3));

    for (seq, tid, name, parent) in [
        (1, t_root, "RootAnc", None),
        (2, t_live, "LiveAnc", None),
        (3, t_mover, "Mover", Some(t_live)),
    ] {
        let out = w.apply_and_fold(&cas, &env(seq, 10 + seq as i64, hlc(10 + seq as u64, 0, 1), LibraryCommand::CreateTag {
            tag_id: tid, name: tname(name), parent_id: parent,
            color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        }));
        assert!(matches!(out, AdjudicationOutcome::OrthogonalMerge(_)));
    }

    // 2-cycle T10 <-> T11, self-loop T12 -> T12, 3-cycle T13 -> T14 -> T15 -> T13, dangling T16 -> T17 -> T999
    insert_tag_tomb(&mut w, 10, 20, Some(tag_id(11)));
    insert_tag_tomb(&mut w, 11, 20, Some(tag_id(10)));
    insert_tag_tomb(&mut w, 12, 20, Some(tag_id(12)));
    insert_tag_tomb(&mut w, 13, 20, Some(tag_id(14)));
    insert_tag_tomb(&mut w, 14, 20, Some(tag_id(15)));
    insert_tag_tomb(&mut w, 15, 20, Some(tag_id(13)));
    insert_tag_tomb(&mut w, 16, 20, Some(tag_id(17)));
    insert_tag_tomb(&mut w, 17, 20, Some(tag_id(999)));
    // Multi-hop valid chain: T21 -> T20 -> t_live
    insert_tag_tomb(&mut w, 20, 20, Some(t_live));
    insert_tag_tomb(&mut w, 21, 21, Some(tag_id(20)));

    // Every CreateTag targeting Tombstone(Tag) MUST return State ② SemanticReconciliation { effect: Some(_), .. }
    for (seq, new_id, name, target_parent, expected_parent) in [
        (10, tag_id(30), "From2Cycle", Some(tag_id(10)), None),
        (11, tag_id(31), "FromSelfLoop", Some(tag_id(12)), None),
        (12, tag_id(32), "From3Cycle", Some(tag_id(13)), None),
        (13, tag_id(33), "FromDangling", Some(tag_id(16)), None),
        (14, tag_id(34), "FromMultiHop", Some(tag_id(21)), Some(t_live)),
    ] {
        let out = w.apply_and_fold(&cas, &env(seq, 20 + seq as i64, hlc(20 + seq as u64, 0, 1), LibraryCommand::CreateTag {
            tag_id: new_id, name: tname(name), parent_id: target_parent,
            color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly,
        }));
        assert!(
            matches!(out, AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }),
            "CreateTag parent-tombstone backtracking MUST return State ②, got {out:?}"
        );
        assert_eq!(w.snapshot.tags[&new_id].parent_id, expected_parent);
    }

    // MoveTag targeting Tombstone(Tag) MUST return State ②; direct live parent Some(t_live) returns State ①
    for (seq, target_parent, expected_parent, is_tombstone_target) in [
        (20, Some(tag_id(10)), None, true),
        (21, Some(tag_id(21)), Some(t_live), true),
        (22, Some(tag_id(13)), None, true),
        (23, Some(tag_id(20)), Some(t_live), true),
        (24, Some(tag_id(12)), None, true),
        (25, Some(t_live), Some(t_live), false),
        (26, Some(tag_id(16)), None, true),
    ] {
        let out = w.apply_and_fold(&cas, &env(seq, 30 + seq as i64, hlc(30 + seq as u64, 0, 1), LibraryCommand::MoveTag {
            tag_id: t_mover, parent_id: target_parent,
        }));
        if is_tombstone_target {
            assert!(
                matches!(out, AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }),
                "MoveTag parent-tombstone backtracking MUST return State ②, got {out:?}"
            );
        } else {
            assert!(
                matches!(out, AdjudicationOutcome::OrthogonalMerge(_)),
                "MoveTag directly onto live parent MUST return State ①, got {out:?}"
            );
        }
        assert_eq!(w.snapshot.tags[&t_mover].parent_id, expected_parent);
    }

    // Rule D-12(1): MoveTag(t_live -> Some(T20)) and multi-hop Some(T21) resolve to self -> fall back to None
    let mv_self_1 = w.apply_and_fold(&cas, &env(30, 80, hlc(80, 0, 1), LibraryCommand::MoveTag {
        tag_id: t_live, parent_id: Some(tag_id(20)),
    }));
    assert!(matches!(mv_self_1, AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }));
    assert_eq!(w.snapshot.tags[&t_live].parent_id, None);

    let reattach = w.apply_and_fold(&cas, &env(31, 81, hlc(81, 0, 1), LibraryCommand::MoveTag {
        tag_id: t_live, parent_id: Some(t_root),
    }));
    assert!(matches!(reattach, AdjudicationOutcome::OrthogonalMerge(_)));
    let mv_self_2 = w.apply_and_fold(&cas, &env(32, 82, hlc(82, 0, 1), LibraryCommand::MoveTag {
        tag_id: t_live, parent_id: Some(tag_id(21)),
    }));
    assert!(matches!(mv_self_2, AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }));
    assert_eq!(w.snapshot.tags[&t_live].parent_id, None);

    for dead_id in [10, 11, 12, 13, 14, 15, 16, 17, 20, 21] {
        assert!(!w.snapshot.tags.contains_key(&tag_id(dead_id)));
    }
    assert_tag_tree_acyclic(&w);
}

#[test]
fn move_tag_backtracking_to_own_live_descendant_triggers_isomorphic_cycle_breaking() {
    let cas = InMemoryCas::default();

    // Branch 1: incoming MoveTag HLC (30) < TagParent(t_desc) (50) -> promotes t_anc to root None
    {
        let mut w = KernelWorld::default();
        let (t_root, t_anc, t_desc, t_dead) = (tag_id(101), tag_id(102), tag_id(103), tag_id(104));
        let _ = w.apply_and_fold(&cas, &env(1, 5, hlc(5, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_root, name: tname("Root"), parent_id: None, color: tcolor("#111111"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_anc, name: tname("Anc"), parent_id: Some(t_root), color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(3, 50, hlc(50, 0, 2), LibraryCommand::CreateTag {
            tag_id: t_desc, name: tname("Desc"), parent_id: Some(t_anc), color: tcolor("#333333"), value_rule: TagValueRule::FlagOnly,
        }));
        insert_tag_tomb(&mut w, 104, 60, Some(t_desc));

        let out = w.apply_and_fold(&cas, &env(4, 200, hlc(30, 0, 3), LibraryCommand::MoveTag {
            tag_id: t_anc, parent_id: Some(t_dead),
        }));
        assert!(matches!(
            out,
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::CycleBrokenByOldestEdge,
                effect: Some(_),
            }
        ));
        assert_eq!(w.snapshot.tags[&t_anc].parent_id, None);
        assert_eq!(w.snapshot.tags[&t_anc].updated_at, ts(200));
        assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_anc)), Some(hlc(30, 0, 3)));
        assert_eq!(w.snapshot.tags[&t_desc].parent_id, Some(t_anc));
        assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_desc)), Some(hlc(50, 0, 2)));
        assert!(!w.snapshot.tags.contains_key(&t_dead));
        assert_tag_tree_acyclic(&w);
    }

    // Branch 2: incoming MoveTag HLC (80) > TagParent(t_desc) (20) -> promotes u_min = t_desc to None, t_anc -> Some(t_desc)
    {
        let mut w = KernelWorld::default();
        let (t_anc, t_desc, t_dead) = (tag_id(201), tag_id(202), tag_id(203));
        let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_anc, name: tname("Anc"), parent_id: None, color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly,
        }));
        let _ = w.apply_and_fold(&cas, &env(2, 20, hlc(20, 0, 2), LibraryCommand::CreateTag {
            tag_id: t_desc, name: tname("Desc"), parent_id: Some(t_anc), color: tcolor("#333333"), value_rule: TagValueRule::FlagOnly,
        }));
        insert_tag_tomb(&mut w, 203, 25, Some(t_desc));

        let out = w.apply_and_fold(&cas, &env(3, 300, hlc(80, 0, 3), LibraryCommand::MoveTag {
            tag_id: t_anc, parent_id: Some(t_dead),
        }));
        assert!(matches!(
            out,
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::CycleBrokenByOldestEdge,
                effect: Some(_),
            }
        ));
        assert_eq!(w.snapshot.tags[&t_desc].parent_id, None);
        assert_eq!(w.snapshot.tags[&t_desc].updated_at, ts(20));
        assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_desc)), Some(hlc(20, 0, 2)));
        assert_eq!(w.snapshot.tags[&t_anc].parent_id, Some(t_desc));
        assert_eq!(w.snapshot.tags[&t_anc].updated_at, ts(300));
        assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_anc)), Some(hlc(80, 0, 3)));
        assert!(!w.snapshot.tags.contains_key(&t_dead));
        assert_tag_tree_acyclic(&w);
    }
}

#[test]
fn move_book_rich_tombstone_cycles_and_fallback_landing_sibling_name_splits() {
    let h1 = hash(7);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(256));
    let mut w = KernelWorld::default();
    let b_live = book_id(80);
    assert!(matches!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
            book_id: b_live, file_hash: h1, book_type: BookType::Epub, file_size: fsize(256),
            page_count: PageCount::new(5), title: title("Nomad"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));

    // Seed live root groups that will collide when cyclic/dangling RichGroupTombstone top ancestors fall back to None
    let g_root_cycle_rival = group_id(190);
    let g_root_dang_rival = group_id(191);
    assert!(matches!(
        w.apply_and_fold(&cas, &env(2, 50, hlc(50, 0, 5), LibraryCommand::CreateGroup {
            group_id: g_root_cycle_rival, name: gname("TopCycle"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(3, 15, hlc(15, 0, 1), LibraryCommand::CreateGroup {
            group_id: g_root_dang_rival, name: gname("TopDang"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));

    // 2-cycle G81 -> G82 ("TopCycle", GroupName=20 < rival 50) -> G81;
    // self-loop G83 -> G83; dangling G84 -> G85 ("TopDang", GroupName=40 > rival 15) -> G999
    insert_rich_tomb(&mut w, 81, Some(group_id(82)), "B2CycleChild", 21);
    insert_rich_tomb_with_name_hlc(&mut w, 82, Some(group_id(81)), "TopCycle", 20, 22);
    insert_rich_tomb(&mut w, 83, Some(group_id(83)), "BSelfLoop", 23);
    insert_rich_tomb(&mut w, 84, Some(group_id(85)), "BDangChild", 24);
    insert_rich_tomb_with_name_hlc(&mut w, 85, Some(group_id(999)), "TopDang", 40, 25);

    for (seq, wall, target, root_anc) in [
        (10, 100, group_id(81), group_id(82)),
        (11, 110, group_id(83), group_id(83)),
        (12, 120, group_id(84), group_id(85)),
    ] {
        let out = w.apply_and_fold(&cas, &env(seq, wall, hlc(wall as u64, 0, 2), LibraryCommand::MoveBook {
            book_id: b_live, group_id: Some(target),
        }));
        assert!(matches!(
            out,
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::GroupResurrection,
                effect: Some(_),
            }
        ));
        assert_eq!(w.snapshot.books[&b_live].group_id, Some(target));
        assert_eq!(w.snapshot.groups[&root_anc].parent_id, None);
        assert_group_tree_acyclic(&w);
    }
    assert_eq!(w.snapshot.groups[&group_id(81)].parent_id, Some(group_id(82)));
    assert_eq!(w.snapshot.groups[&group_id(84)].parent_id, Some(group_id(85)));
    assert!(!w.snapshot.groups.contains_key(&group_id(999)));
    // Top ancestors falling back to None MUST split against root siblings by preserved GroupName HLC!
    assert_eq!(w.snapshot.groups[&group_id(82)].name, gname("TopCycle"));
    assert_eq!(w.snapshot.groups[&g_root_cycle_rival].name, gname("TopCycle (1)"));
    assert_eq!(w.snapshot.groups[&g_root_dang_rival].name, gname("TopDang"));
    assert_eq!(w.snapshot.groups[&group_id(85)].name, gname("TopDang (1)"));

    // CreateTag & MoveTag backtracking through Tombstone(Tag) into None or Some(t_live) split by preserved TagName HLC
    let (t_live, t_root_clash, t_live_clash) = (tag_id(300), tag_id(301), tag_id(302));
    let (t_mv_root, t_mv_live, t_ex_mv_root, t_ex_mv_live) = (tag_id(303), tag_id(304), tag_id(305), tag_id(306));
    let (t_new_root, t_new_live) = (tag_id(307), tag_id(308));
    for (seq, tid, name, parent, wall) in [
        (20, t_live, "LiveHost", None, 10u64),
        (21, t_root_clash, "RootClash", None, 50),
        (22, t_live_clash, "LiveClash", Some(t_live), 25),
        (23, t_mv_root, "MoveRootClash", Some(t_live), 10),
        (24, t_ex_mv_root, "MoveRootClash", None, 40),
        (25, t_mv_live, "MoveLiveClash", None, 12),
        (26, t_ex_mv_live, "MoveLiveClash", Some(t_live), 45),
    ] {
        assert!(matches!(
            w.apply_and_fold(&cas, &env(seq, wall as i64, hlc(wall, 0, 1), LibraryCommand::CreateTag {
                tag_id: tid, name: tname(name), parent_id: parent,
                color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
            })),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
    }
    insert_tag_tomb(&mut w, 310, 20, Some(tag_id(310)));      // self-loop -> falls back to None
    insert_tag_tomb(&mut w, 311, 20, Some(t_live));           // valid chain -> resolves to Some(t_live)

    // CreateTag hitting dead self-loop with HLC 30 < 50 falls back to None and preempts t_root_clash
    assert!(matches!(
        w.apply_and_fold(&cas, &env(30, 30, hlc(30, 0, 2), LibraryCommand::CreateTag {
            tag_id: t_new_root, name: tname("RootClash"), parent_id: Some(tag_id(310)),
            color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }
    ));
    assert_eq!(w.snapshot.tags[&t_new_root].parent_id, None);
    assert_eq!(w.snapshot.tags[&t_new_root].name, tname("RootClash"));
    assert_eq!(w.snapshot.tags[&t_root_clash].name, tname("RootClash (1)"));

    // CreateTag hitting dead parent -> t_live with HLC 60 > 25 yields to t_live_clash
    assert!(matches!(
        w.apply_and_fold(&cas, &env(31, 60, hlc(60, 0, 2), LibraryCommand::CreateTag {
            tag_id: t_new_live, name: tname("LiveClash"), parent_id: Some(tag_id(311)),
            color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }
    ));
    assert_eq!(w.snapshot.tags[&t_new_live].parent_id, Some(t_live));
    assert_eq!(w.snapshot.tags[&t_live_clash].name, tname("LiveClash"));
    assert_eq!(w.snapshot.tags[&t_new_live].name, tname("LiveClash (1)"));

    // MoveTag hitting dead self-loop with env.hlc=100 falls back to None and preempts by preserved TagName(10) < 40!
    assert!(matches!(
        w.apply_and_fold(&cas, &env(32, 100, hlc(100, 0, 3), LibraryCommand::MoveTag {
            tag_id: t_mv_root, parent_id: Some(tag_id(310)),
        })),
        AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }
    ));
    assert_eq!(w.snapshot.tags[&t_mv_root].parent_id, None);
    assert_eq!(w.snapshot.tags[&t_mv_root].name, tname("MoveRootClash"));
    assert_eq!(w.snapshot.tags[&t_ex_mv_root].name, tname("MoveRootClash (1)"));

    // MoveTag hitting dead parent -> t_live with env.hlc=110 preempts by preserved TagName(12) < 45!
    assert!(matches!(
        w.apply_and_fold(&cas, &env(33, 110, hlc(110, 0, 3), LibraryCommand::MoveTag {
            tag_id: t_mv_live, parent_id: Some(tag_id(311)),
        })),
        AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }
    ));
    assert_eq!(w.snapshot.tags[&t_mv_live].parent_id, Some(t_live));
    assert_eq!(w.snapshot.tags[&t_mv_live].name, tname("MoveLiveClash"));
    assert_eq!(w.snapshot.tags[&t_ex_mv_live].name, tname("MoveLiveClash (1)"));
    assert_tag_tree_acyclic(&w);
}
