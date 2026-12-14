mod common;

use common::{
    InMemoryCas, KernelWorld, all_permutations, book_id, env, fsize, gname, group_id, hash, hlc,
    title, ts,
};
use proptest::prelude::*;
use shiro_domain::{ArchiveState, BookType, ContentHash, FileSize, PageCount};
use shiro_protocol::{AttrKey, CommandEnvelope, Hlc, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind};

const GP: u128 = 1;
const P: u128 = 2;
const G: u128 = 3;
const MOVABLE_BOOK: u128 = 50;
const MOVABLE_GROUP: u128 = 50;

fn seed_three_level_chain(cas: &InMemoryCas, archive_leaf: bool) -> KernelWorld {
    let mut w = KernelWorld::default();
    let (gp, p, g) = (group_id(GP), group_id(P), group_id(G));
    let _ = w.apply_and_fold(cas, &env(1, 100, hlc(100, 0, 1), LibraryCommand::CreateGroup {
        group_id: gp, name: gname("GP"), parent_id: None,
    }));
    let _ = w.apply_and_fold(cas, &env(2, 110, hlc(110, 0, 1), LibraryCommand::CreateGroup {
        group_id: p, name: gname("P"), parent_id: Some(gp),
    }));
    let _ = w.apply_and_fold(cas, &env(3, 120, hlc(120, 0, 1), LibraryCommand::CreateGroup {
        group_id: g, name: gname("G"), parent_id: Some(p),
    }));
    if archive_leaf {
        let _ = w.apply_and_fold(cas, &env(4, 150, hlc(200, 0, 1), LibraryCommand::ArchiveGroup {
            group_id: g, archived: true,
        }));
    }
    w
}

fn seed_base_with_movables(
    cas: &InMemoryCas,
    file_hash: ContentHash,
    book_type: BookType,
    file_size: FileSize,
    archive_leaf: bool,
) -> KernelWorld {
    let mut base = seed_three_level_chain(cas, archive_leaf);
    let _ = base.apply_and_fold(cas, &env(5, 130, hlc(130, 0, 1), LibraryCommand::AddBook {
        book_id: book_id(MOVABLE_BOOK), file_hash, book_type, file_size,
        page_count: PageCount::new(5), title: title("Movable"), group_id: None,
    }));
    let _ = base.apply_and_fold(cas, &env(6, 135, hlc(135, 0, 1), LibraryCommand::CreateGroup {
        group_id: group_id(MOVABLE_GROUP), name: gname("MovableGrp"), parent_id: None,
    }));
    base
}

fn make_entry_envelope(
    entry_kind: u8,
    occurred_ms: i64,
    entry_hlc: Hlc,
    file_hash: ContentHash,
    book_type: BookType,
    file_size: FileSize,
) -> CommandEnvelope {
    let g = group_id(G);
    match entry_kind % 4 {
        0 => env(20, occurred_ms, entry_hlc, LibraryCommand::AddBook {
            book_id: book_id(99), file_hash, book_type, file_size,
            page_count: PageCount::new(1), title: title("LateBook"), group_id: Some(g),
        }),
        1 => env(21, occurred_ms, entry_hlc, LibraryCommand::MoveBook {
            book_id: book_id(MOVABLE_BOOK), group_id: Some(g),
        }),
        2 => env(22, occurred_ms, entry_hlc, LibraryCommand::CreateGroup {
            group_id: group_id(99), name: gname("LateChild"), parent_id: Some(g),
        }),
        _ => env(23, occurred_ms, entry_hlc, LibraryCommand::MoveGroup {
            group_id: group_id(MOVABLE_GROUP), parent_id: Some(g),
        }),
    }
}

#[test]
fn all_four_entry_commands_resurrect_chain_with_exact_tombstone_removal_and_preserved_fields() {
    let (h1, sz) = (hash(1), fsize(512));
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, sz);
    let (gp, p, g) = (group_id(GP), group_id(P), group_id(G));
    let base = seed_base_with_movables(&cas, h1, BookType::Epub, sz, true);
    let del_g = env(10, 500, hlc(180, 0, 3), LibraryCommand::DeleteGroup { group_id: g });
    let del_p = env(11, 510, hlc(181, 0, 3), LibraryCommand::DeleteGroup { group_id: p });
    let del_gp = env(12, 520, hlc(182, 0, 3), LibraryCommand::DeleteGroup { group_id: gp });

    for entry_kind in 0u8..4 {
        let entry_cmd = make_entry_envelope(entry_kind, 9_999, hlc(400, 0, 2), h1, BookType::Epub, sz);

        // Forward: delete leaf->root, verify rich tombstones & zero erasure of Group* watermarks.
        let mut fwd = base.clone();
        for del_cmd in [&del_g, &del_p, &del_gp] {
            assert!(matches!(fwd.apply_and_fold(&cas, del_cmd), AdjudicationOutcome::OrthogonalMerge(_)));
        }
        assert_eq!(fwd.tombstones.rich_groups.len(), 3);
        let tomb_g = &fwd.tombstones.rich_groups[&g];
        assert_eq!(tomb_g.deleted_hlc, hlc(180, 0, 3));
        assert_eq!(tomb_g.last_name, gname("G"));
        assert_eq!(tomb_g.last_parent_id, Some(p));
        assert_eq!(tomb_g.last_created_at, ts(120));
        assert_eq!(tomb_g.last_updated_at, ts(150));
        assert_eq!(tomb_g.last_archive_state, ArchiveState::Archived { archived_at: ts(150) });
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupCreate(g)), Some(hlc(120, 0, 1)));
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupName(g)), Some(hlc(120, 0, 1)));
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupParent(g)), Some(hlc(120, 0, 1)));
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(200, 0, 1)));

        match fwd.apply_and_fold(&cas, &entry_cmd) {
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::GroupResurrection,
                effect: Some(eff),
            } => {
                assert_eq!(eff.tombstone_delta.removed_rich_groups.len(), 3);
                assert!(eff.tombstone_delta.removed_rich_groups.contains(&g));
                assert!(eff.tombstone_delta.removed_rich_groups.contains(&p));
                assert!(eff.tombstone_delta.removed_rich_groups.contains(&gp));
            }
            other => panic!("expected GroupResurrection for entry_kind={entry_kind}, got {other:?}"),
        }
        assert!(fwd.tombstones.rich_groups.is_empty());

        // Original timestamps, archive state (hlc_del 180 < 200), and Group* watermarks preserved.
        assert_eq!((fwd.snapshot.groups[&gp].created_at, fwd.snapshot.groups[&gp].updated_at), (ts(100), ts(100)));
        assert_eq!((fwd.snapshot.groups[&p].created_at, fwd.snapshot.groups[&p].updated_at), (ts(110), ts(110)));
        assert_eq!((fwd.snapshot.groups[&g].created_at, fwd.snapshot.groups[&g].updated_at), (ts(120), ts(150)));
        assert_eq!(fwd.snapshot.groups[&g].archive_state, ArchiveState::Archived { archived_at: ts(150) });
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupCreate(g)), Some(hlc(120, 0, 1)));
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupName(g)), Some(hlc(120, 0, 1)));
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupParent(g)), Some(hlc(120, 0, 1)));
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(200, 0, 1)));
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupArchive(p)), Some(hlc(181, 0, 3)));
        assert_eq!(fwd.attr_hlc.get(AttrKey::GroupArchive(gp)), Some(hlc(182, 0, 3)));

        // Reverse: entry first, then deletes absorbed by non-empty chain -> bitwise identical.
        let mut rev = base.clone();
        assert!(matches!(rev.apply_and_fold(&cas, &entry_cmd), AdjudicationOutcome::OrthogonalMerge(_)));
        for del_cmd in [&del_g, &del_p, &del_gp] {
            assert!(matches!(
                rev.apply_and_fold(&cas, del_cmd),
                AdjudicationOutcome::SemanticReconciliation {
                    kind: ReconciliationKind::NonEmptyGroupDeleteAbsorbed, ..
                }
            ));
        }
        assert_eq!(fwd, rev, "Rule G-8 forward vs reverse MUST be bitwise identical");
    }
}

#[test]
fn delete_hlc_above_group_archive_symmetrically_unarchives_and_advances_only_group_archive() {
    let (h1, sz) = (hash(2), fsize(512));
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, sz);
    let g = group_id(G);
    let base = seed_three_level_chain(&cas, true);
    let del_g = env(10, 500, hlc(250, 0, 3), LibraryCommand::DeleteGroup { group_id: g });
    let entry = make_entry_envelope(0, 9_999, hlc(400, 0, 2), h1, BookType::Epub, sz);

    let mut fwd = base.clone();
    assert!(matches!(fwd.apply_and_fold(&cas, &del_g), AdjudicationOutcome::OrthogonalMerge(_)));
    match fwd.apply_and_fold(&cas, &entry) {
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::GroupResurrection,
            effect: Some(eff),
        } => assert_eq!(eff.tombstone_delta.removed_rich_groups, vec![g]),
        other => panic!("expected GroupResurrection, got {other:?}"),
    }
    assert_eq!(fwd.snapshot.groups[&g].archive_state, ArchiveState::Active);
    assert_eq!((fwd.snapshot.groups[&g].created_at, fwd.snapshot.groups[&g].updated_at), (ts(120), ts(150)));
    assert_eq!(fwd.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(250, 0, 3)));
    assert_eq!(fwd.attr_hlc.get(AttrKey::GroupCreate(g)), Some(hlc(120, 0, 1)));
    assert_eq!(fwd.attr_hlc.get(AttrKey::GroupName(g)), Some(hlc(120, 0, 1)));
    assert_eq!(fwd.attr_hlc.get(AttrKey::GroupParent(g)), Some(hlc(120, 0, 1)));

    let mut rev = base.clone();
    assert!(matches!(rev.apply_and_fold(&cas, &entry), AdjudicationOutcome::OrthogonalMerge(_)));
    assert!(matches!(
        rev.apply_and_fold(&cas, &del_g),
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::NonEmptyGroupDeleteAbsorbed, ..
        }
    ));
    assert_eq!(fwd, rev, "hlc_del > GroupArchive forward vs reverse MUST be bitwise identical");
}

#[test]
fn resurrection_preserves_group_name_hlc_across_sibling_clash_permutations() {
    let (h1, sz) = (hash(3), fsize(256));
    let cas = InMemoryCas::default().with_entry(h1, BookType::Pdf, sz);
    let (p, g, rival_id) = (group_id(P), group_id(G), group_id(88));
    let base = seed_three_level_chain(&cas, false);
    let del_g = env(10, 500, hlc(220, 0, 3), LibraryCommand::DeleteGroup { group_id: g });
    let entry = make_entry_envelope(0, 9_999, hlc(400, 0, 2), h1, BookType::Pdf, sz);

    // g has preserved GroupName HLC hlc(120, 0, 1) and GroupId = 3; rival_id = 88 (> g).
    // del_g has hlc(220, 0, 3), entry has hlc(400, 0, 2).
    // rival_hlc = 150 sits strictly between preserved 120 and deleted_hlc 220 to catch any bug
    // that mistakenly uses deleted_hlc or entry.hlc instead of preserved GroupName(g)!
    let cases = [
        (hlc(80, 0, 4), "G (1)", "G"),   // rival (80) < g (120) -> rival wins slot 0
        (hlc(120, 0, 1), "G", "G (1)"),  // equal HLC (120,0,1): g (3) < rival (88) -> g wins slot 0
        (hlc(150, 0, 4), "G", "G (1)"),  // g (120) < rival (150) < del (220) -> g wins slot 0
        (hlc(500, 0, 4), "G", "G (1)"),  // g (120) < rival (500) -> g wins slot 0
    ];
    for (rival_hlc, expected_g_name, expected_rival_name) in cases {
        let rival = env(15, 600, rival_hlc, LibraryCommand::CreateGroup {
            group_id: rival_id, name: gname("G"), parent_id: Some(p),
        });
        let ops = [del_g.clone(), rival, entry.clone()];
        let perms = all_permutations(&ops);
        let expected = base.replay_sequence(&cas, &perms[0]);
        for perm in &perms[1..] {
            assert_eq!(base.replay_sequence(&cas, perm), expected);
        }
        assert!(expected.tombstones.rich_groups.is_empty());
        assert_eq!(expected.attr_hlc.get(AttrKey::GroupName(g)), Some(hlc(120, 0, 1)));
        assert_eq!(expected.attr_hlc.get(AttrKey::GroupName(rival_id)), Some(rival_hlc));
        assert_eq!(expected.snapshot.groups[&g].name, gname(expected_g_name));
        assert_eq!(expected.snapshot.groups[&rival_id].name, gname(expected_rival_name));
    }

    // Equal-HLC tie-break with rival_id < g: smaller GroupId (rival_lo = 5 < g_hi = 30) wins "G"
    let (p_tie, g_hi, rival_lo) = (group_id(10), group_id(30), group_id(5));
    let mut base_tie = KernelWorld::default();
    let _ = base_tie.apply_and_fold(&cas, &env(50, 100, hlc(100, 0, 1), LibraryCommand::CreateGroup {
        group_id: p_tie, name: gname("PTie"), parent_id: None,
    }));
    let _ = base_tie.apply_and_fold(&cas, &env(51, 120, hlc(120, 0, 1), LibraryCommand::CreateGroup {
        group_id: g_hi, name: gname("G"), parent_id: Some(p_tie),
    }));
    let tie_ops = [
        env(52, 220, hlc(220, 0, 3), LibraryCommand::DeleteGroup { group_id: g_hi }),
        env(53, 300, hlc(120, 0, 1), LibraryCommand::CreateGroup {
            group_id: rival_lo, name: gname("G"), parent_id: Some(p_tie),
        }),
        env(54, 400, hlc(400, 0, 2), LibraryCommand::AddBook {
            book_id: book_id(105), file_hash: h1, book_type: BookType::Pdf, file_size: sz,
            page_count: PageCount::new(1), title: title("ReviveTie"), group_id: Some(g_hi),
        }),
    ];
    let tie_perms = all_permutations(&tie_ops);
    let settled_tie = base_tie.replay_sequence(&cas, &tie_perms[0]);
    for perm in &tie_perms[1..] {
        assert_eq!(base_tie.replay_sequence(&cas, perm), settled_tie);
    }
    assert_eq!(settled_tie.snapshot.groups[&rival_lo].name, gname("G"));
    assert_eq!(settled_tie.snapshot.groups[&g_hi].name, gname("G (1)"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn prop_rule_g8_multi_level_delete_resurrect_and_sibling_clash_converge_under_all_orders(
        archive_leaf in any::<bool>(),
        entry_kind in 0u8..4,
        del_g_wall in 130u64..400,
        del_p_wall in 130u64..400,
        rival_wall in 50u64..400,
        entry_wall in 150u64..600,
    ) {
        let (h1, sz) = (hash(9), fsize(256));
        let cas = InMemoryCas::default().with_entry(h1, BookType::Pdf, sz);
        let base = seed_base_with_movables(&cas, h1, BookType::Pdf, sz, archive_leaf);
        let (p, g) = (group_id(P), group_id(G));
        let ops = vec![
            env(10, 300, hlc(del_g_wall, 0, 2), LibraryCommand::DeleteGroup { group_id: g }),
            env(11, 310, hlc(del_p_wall, 1, 2), LibraryCommand::DeleteGroup { group_id: p }),
            make_entry_envelope(entry_kind, 320, hlc(entry_wall, 0, 3), h1, BookType::Pdf, sz),
            env(13, 330, hlc(rival_wall, 0, 4), LibraryCommand::CreateGroup {
                group_id: group_id(88), name: gname("G"), parent_id: Some(p),
            }),
        ];
        let perms = all_permutations(&ops);
        let expected = base.replay_sequence(&cas, &perms[0]);
        let mut reversed = ops.clone();
        reversed.reverse();
        prop_assert_eq!(base.replay_sequence(&cas, &reversed), expected.clone());
        for perm in &perms[1..] {
            prop_assert_eq!(base.replay_sequence(&cas, perm), expected.clone());
        }
        prop_assert!(expected.tombstones.rich_groups.is_empty());
        prop_assert_eq!(expected.snapshot.groups[&g].created_at, ts(120));
        prop_assert_eq!(expected.attr_hlc.get(AttrKey::GroupName(g)), Some(hlc(120, 0, 1)));
        let rival_id = group_id(88);
        if (hlc(120, 0, 1), g) < (hlc(rival_wall, 0, 4), rival_id) {
            prop_assert_eq!(&expected.snapshot.groups[&g].name, &gname("G"));
            prop_assert_eq!(&expected.snapshot.groups[&rival_id].name, &gname("G (1)"));
        } else {
            prop_assert_eq!(&expected.snapshot.groups[&rival_id].name, &gname("G"));
            prop_assert_eq!(&expected.snapshot.groups[&g].name, &gname("G (1)"));
        }
    }

    #[test]
    fn prop_rule_g8_three_level_chain_all_entries_converge_under_all_orders(
        archive_leaf in any::<bool>(),
        entry_kind in 0u8..4,
        del_g_wall in 130u64..400,
        del_p_wall in 130u64..400,
        del_gp_wall in 130u64..400,
        entry_wall in 150u64..600,
    ) {
        let (h1, sz) = (hash(10), fsize(512));
        let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, sz);
        let base = seed_base_with_movables(&cas, h1, BookType::Epub, sz, archive_leaf);
        let (gp, p, g) = (group_id(GP), group_id(P), group_id(G));
        let ops = vec![
            env(10, 300, hlc(del_g_wall, 0, 2), LibraryCommand::DeleteGroup { group_id: g }),
            env(11, 310, hlc(del_p_wall, 1, 2), LibraryCommand::DeleteGroup { group_id: p }),
            env(12, 315, hlc(del_gp_wall, 2, 2), LibraryCommand::DeleteGroup { group_id: gp }),
            make_entry_envelope(entry_kind, 320, hlc(entry_wall, 0, 3), h1, BookType::Epub, sz),
        ];
        let perms = all_permutations(&ops);
        let expected = base.replay_sequence(&cas, &perms[0]);
        let mut reversed = ops.clone();
        reversed.reverse();
        prop_assert_eq!(base.replay_sequence(&cas, &reversed), expected.clone());
        for perm in &perms[1..] {
            prop_assert_eq!(base.replay_sequence(&cas, perm), expected.clone());
        }
        prop_assert!(expected.tombstones.rich_groups.is_empty());
        prop_assert_eq!(expected.snapshot.groups[&gp].created_at, ts(100));
        prop_assert_eq!(expected.snapshot.groups[&p].created_at, ts(110));
        prop_assert_eq!(expected.snapshot.groups[&g].created_at, ts(120));
    }
}
