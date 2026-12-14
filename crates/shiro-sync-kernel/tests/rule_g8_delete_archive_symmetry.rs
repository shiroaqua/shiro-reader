mod common;

use common::{
    InMemoryCas, KernelWorld, all_permutations, book_id, env, fsize, gname, group_id, hash, hlc,
    title, ts,
};
use proptest::prelude::*;
use shiro_domain::{ArchiveState, BookType, GroupId, PageCount};
use shiro_protocol::{AttrKey, CommandEnvelope, Hlc, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind};

type GroupCoreHlcs = (Option<Hlc>, Option<Hlc>, Option<Hlc>);

fn group_core_hlcs(w: &KernelWorld, g: GroupId) -> GroupCoreHlcs {
    (
        w.attr_hlc.get(AttrKey::GroupCreate(g)),
        w.attr_hlc.get(AttrKey::GroupName(g)),
        w.attr_hlc.get(AttrKey::GroupParent(g)),
    )
}

fn del_group(seq: u128, occurred_ms: i64, h: Hlc, group_id: GroupId) -> CommandEnvelope {
    env(seq, occurred_ms, h, LibraryCommand::DeleteGroup { group_id })
}

fn seed_archived_group(cas: &InMemoryCas, with_book: bool) -> KernelWorld {
    let mut w = KernelWorld::default();
    let g = group_id(1);
    let _ = w.apply_and_fold(cas, &env(1, 100, hlc(100, 0, 1), LibraryCommand::CreateGroup {
        group_id: g, name: gname("Arc"), parent_id: None,
    }));
    let _ = w.apply_and_fold(cas, &env(2, 200, hlc(300, 0, 1), LibraryCommand::ArchiveGroup {
        group_id: g, archived: true,
    }));
    if with_book {
        let _ = w.apply_and_fold(cas, &env(3, 150, hlc(150, 0, 1), LibraryCommand::AddBook {
            book_id: book_id(1), file_hash: hash(1), book_type: BookType::Epub, file_size: fsize(128),
            page_count: PageCount::new(1), title: title("Inside"), group_id: Some(g),
        }));
    }
    w
}

#[test]
fn symmetric_unarchive_across_empty_duplicate_and_non_empty_delete_group() {
    let cas = InMemoryCas::default().with_entry(hash(1), BookType::Epub, fsize(128));
    let g = group_id(1);

    // 1A) Scene A (empty live group) + high-HLC DeleteGroup (350 > 300):
    // directly unarchives tombstone & advances ONLY GroupArchive; timestamps & other Group* HLCs untouched.
    let mut w_empty_high = seed_archived_group(&cas, false);
    let base_core = group_core_hlcs(&w_empty_high, g);
    assert_eq!(base_core.1, Some(hlc(100, 0, 1)));
    assert!(matches!(
        w_empty_high.apply_and_fold(&cas, &del_group(9, 950, hlc(350, 0, 3), g)),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(!w_empty_high.snapshot.groups.contains_key(&g));
    let tomb_direct = &w_empty_high.tombstones.rich_groups[&g];
    assert_eq!(tomb_direct.deleted_hlc, hlc(350, 0, 3));
    assert_eq!(tomb_direct.last_archive_state, ArchiveState::Active);
    assert_eq!(tomb_direct.last_created_at, ts(100));
    assert_eq!(tomb_direct.last_updated_at, ts(200));
    assert_eq!(w_empty_high.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(350, 0, 3)));
    assert_eq!(group_core_hlcs(&w_empty_high, g), base_core);

    // 1B) Scene A low-HLC (250 < 300) preserves Archived; Scene B duplicate DeleteGroup
    // keeps Archived for <= GroupArchive (with deleted_hlc = max) and unarchives for > GroupArchive.
    let mut w_empty = seed_archived_group(&cas, false);
    assert!(matches!(
        w_empty.apply_and_fold(&cas, &del_group(10, 900, hlc(250, 0, 2), g)),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    let tomb = &w_empty.tombstones.rich_groups[&g];
    assert_eq!(tomb.deleted_hlc, hlc(250, 0, 2));
    assert_eq!(tomb.last_archive_state, ArchiveState::Archived { archived_at: ts(200) });
    assert_eq!(tomb.last_created_at, ts(100));
    assert_eq!(tomb.last_updated_at, ts(200));
    assert_eq!(w_empty.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(300, 0, 1)));
    assert_eq!(group_core_hlcs(&w_empty, g), base_core);

    // Duplicate DeleteGroup with HLC == GroupArchive (300 == 300) advances deleted_hlc, keeps Archived
    assert!(matches!(
        w_empty.apply_and_fold(&cas, &del_group(11, 910, hlc(300, 0, 1), g)),
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::DuplicateGroupDeleteAbsorbed, ..
        }
    ));
    let tomb_eq = &w_empty.tombstones.rich_groups[&g];
    assert_eq!(tomb_eq.deleted_hlc, hlc(300, 0, 1));
    assert_eq!(tomb_eq.last_archive_state, ArchiveState::Archived { archived_at: ts(200) });
    assert_eq!(tomb_eq.last_created_at, ts(100));
    assert_eq!(tomb_eq.last_updated_at, ts(200));
    assert_eq!(w_empty.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(300, 0, 1)));
    assert_eq!(group_core_hlcs(&w_empty, g), base_core);

    // Duplicate DeleteGroup with lower HLC (220 < deleted_hlc) keeps world strictly unchanged
    let before_stale_dup = w_empty.clone();
    assert!(matches!(
        w_empty.apply_and_fold(&cas, &del_group(12, 920, hlc(220, 0, 5), g)),
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::DuplicateGroupDeleteAbsorbed, ..
        }
    ));
    assert_eq!(w_empty, before_stale_dup);

    // Duplicate DeleteGroup with higher HLC (350 > 300) clears archived_at & advances ONLY GroupArchive + deleted_hlc
    assert!(matches!(
        w_empty.apply_and_fold(&cas, &del_group(13, 950, hlc(350, 0, 3), g)),
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::DuplicateGroupDeleteAbsorbed, effect: Some(_),
        }
    ));
    let tomb2 = &w_empty.tombstones.rich_groups[&g];
    assert_eq!(tomb2.deleted_hlc, hlc(350, 0, 3));
    assert_eq!(tomb2.last_archive_state, ArchiveState::Active);
    assert_eq!(tomb2.last_created_at, ts(100));
    assert_eq!(tomb2.last_updated_at, ts(200));
    assert_eq!(w_empty.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(350, 0, 3)));
    assert_eq!(group_core_hlcs(&w_empty, g), base_core);

    // Late RenameGroup / ArchiveGroup / MoveGroup hitting RichGroupTombstone -> State ② DeleteWinsAbsorbed (zero side effect)
    let frozen_tomb_world = w_empty.clone();
    for late in [
        env(14, 999, hlc(900, 0, 4), LibraryCommand::RenameGroup { group_id: g, name: gname("Ghost") }),
        env(15, 999, hlc(901, 0, 4), LibraryCommand::ArchiveGroup { group_id: g, archived: true }),
        env(16, 999, hlc(902, 0, 4), LibraryCommand::MoveGroup { group_id: g, parent_id: None }),
    ] {
        assert_eq!(
            w_empty.apply_and_fold(&cas, &late),
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None,
            }
        );
        assert_eq!(w_empty, frozen_tomb_world);
    }

    // 2) Scene C (non-empty group): <= GroupArchive preserves Archived; > GroupArchive symmetrically unarchives without changing updated_at
    let mut w_nonempty = seed_archived_group(&cas, true);
    let nonempty_core = group_core_hlcs(&w_nonempty, g);
    for (seq, h) in [(20, hlc(250, 0, 2)), (21, hlc(300, 0, 1))] {
        assert!(matches!(
            w_nonempty.apply_and_fold(&cas, &del_group(seq, 900, h, g)),
            AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::NonEmptyGroupDeleteAbsorbed, ..
            }
        ));
        let grp = &w_nonempty.snapshot.groups[&g];
        assert_eq!(grp.archive_state, ArchiveState::Archived { archived_at: ts(200) });
        assert_eq!(grp.created_at, ts(100));
        assert_eq!(grp.updated_at, ts(200));
        assert_eq!(w_nonempty.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(300, 0, 1)));
        assert_eq!(group_core_hlcs(&w_nonempty, g), nonempty_core);
    }

    assert!(matches!(
        w_nonempty.apply_and_fold(&cas, &del_group(22, 950, hlc(350, 0, 3), g)),
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::NonEmptyGroupDeleteAbsorbed, effect: Some(_),
        }
    ));
    let grp = &w_nonempty.snapshot.groups[&g];
    assert_eq!(grp.archive_state, ArchiveState::Active);
    assert_eq!(grp.created_at, ts(100));
    assert_eq!(grp.updated_at, ts(200));
    assert!(!w_nonempty.tombstones.rich_groups.contains_key(&g));
    assert_eq!(w_nonempty.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(350, 0, 3)));
    assert_eq!(group_core_hlcs(&w_nonempty, g), nonempty_core);
}

#[test]
fn resurrected_group_keeps_unarchive_watermark_and_accepts_high_hlc_mutations() {
    let cas = InMemoryCas::default().with_entry(hash(1), BookType::Epub, fsize(128));
    let g = group_id(1);
    let mut w = seed_archived_group(&cas, false);

    assert!(matches!(
        w.apply_and_fold(&cas, &del_group(10, 900, hlc(350, 0, 2), g)),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(11, 360, hlc(360, 0, 3), LibraryCommand::AddBook {
            book_id: book_id(1), file_hash: hash(1), book_type: BookType::Epub, file_size: fsize(128),
            page_count: PageCount::new(1), title: title("Resurrector"), group_id: Some(g),
        })),
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::GroupResurrection, effect: Some(_),
        }
    ));
    assert!(!w.tombstones.rich_groups.contains_key(&g));
    assert_eq!(w.snapshot.groups[&g].archive_state, ArchiveState::Active);
    assert_eq!(w.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(350, 0, 2)));

    // Stale ArchiveGroup (320 <= 350) absorbed; high-watermark ArchiveGroup(true) & RenameGroup apply cleanly
    assert_eq!(
        w.apply_and_fold(&cas, &env(12, 370, hlc(320, 0, 4), LibraryCommand::ArchiveGroup { group_id: g, archived: true })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w.snapshot.groups[&g].archive_state, ArchiveState::Active);

    assert!(matches!(
        w.apply_and_fold(&cas, &env(13, 400, hlc(400, 0, 4), LibraryCommand::ArchiveGroup { group_id: g, archived: true })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g].archive_state, ArchiveState::Archived { archived_at: ts(400) });
    assert_eq!(w.attr_hlc.get(AttrKey::GroupArchive(g)), Some(hlc(400, 0, 4)));

    assert!(matches!(
        w.apply_and_fold(&cas, &env(14, 410, hlc(410, 0, 4), LibraryCommand::RenameGroup { group_id: g, name: gname("Revived") })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g].name, gname("Revived"));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupName(g)), Some(hlc(410, 0, 4)));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn prop_duplicate_delete_groups_and_nonempty_delete_vs_archive_converge(
        w1 in 150u64..500,
        w2 in 150u64..500,
        w3 in 150u64..500,
        arch_wall in 150u64..500,
        arch_flag in any::<bool>(),
    ) {
        let cas = InMemoryCas::default().with_entry(hash(1), BookType::Epub, fsize(128));
        let g = group_id(1);
        let h_base = hlc(300, 0, 1);

        // A) 3 concurrent DeleteGroup(G) on archived empty group across all 3! = 6 permutations
        let base_empty = seed_archived_group(&cas, false);
        let dels = vec![
            del_group(10, 500, hlc(w1, 0, 2), g),
            del_group(11, 510, hlc(w2, 0, 3), g),
            del_group(12, 520, hlc(w3, 0, 4), g),
        ];
        let perms = all_permutations(&dels);
        prop_assert_eq!(perms.len(), 6);
        let expected = base_empty.replay_sequence(&cas, &perms[0]);
        for perm in &perms[1..] {
            prop_assert_eq!(base_empty.replay_sequence(&cas, perm), expected.clone());
        }
        let max_del = hlc(w1, 0, 2).max(hlc(w2, 0, 3)).max(hlc(w3, 0, 4));
        prop_assert_eq!(expected.tombstones.rich_groups[&g].deleted_hlc, max_del);
        prop_assert_eq!(expected.tombstones.rich_groups[&g].last_created_at, ts(100));
        prop_assert_eq!(expected.tombstones.rich_groups[&g].last_updated_at, ts(200));
        if max_del > h_base {
            prop_assert_eq!(expected.tombstones.rich_groups[&g].last_archive_state, ArchiveState::Active);
            prop_assert_eq!(expected.attr_hlc.get(AttrKey::GroupArchive(g)), Some(max_del));
        } else {
            prop_assert_eq!(expected.tombstones.rich_groups[&g].last_archive_state, ArchiveState::Archived { archived_at: ts(200) });
            prop_assert_eq!(expected.attr_hlc.get(AttrKey::GroupArchive(g)), Some(h_base));
        }

        // B) Non-empty group: DeleteGroup vs ArchiveGroup converge on archive_state & GroupArchive across both orders
        let base_nonempty = seed_archived_group(&cas, true);
        let h_del = hlc(w1, 0, 2);
        let h_arch = hlc(arch_wall, 0, 3);
        let c_del = del_group(20, 200, h_del, g);
        let c_arch = env(21, 200, h_arch, LibraryCommand::ArchiveGroup { group_id: g, archived: arch_flag });
        let ab = base_nonempty.replay_sequence(&cas, &[c_del.clone(), c_arch.clone()]);
        let ba = base_nonempty.replay_sequence(&cas, &[c_arch, c_del]);
        prop_assert_eq!(ab.snapshot.groups[&g].archive_state, ba.snapshot.groups[&g].archive_state);
        prop_assert_eq!(ab.attr_hlc.get(AttrKey::GroupArchive(g)), ba.attr_hlc.get(AttrKey::GroupArchive(g)));

        let expected_hlc = h_base.max(h_del).max(h_arch);
        prop_assert_eq!(ab.attr_hlc.get(AttrKey::GroupArchive(g)), Some(expected_hlc));
        let want_state = if expected_hlc == h_del || (expected_hlc == h_arch && !arch_flag) {
            ArchiveState::Active
        } else {
            ArchiveState::Archived { archived_at: ts(200) }
        };
        prop_assert_eq!(ab.snapshot.groups[&g].archive_state, want_state);
    }
}
