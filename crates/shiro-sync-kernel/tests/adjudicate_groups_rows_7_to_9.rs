mod common;

use common::{InMemoryCas, KernelWorld, book_id, env, fsize, gname, group_id, hash, hlc, title, ts};
use shiro_domain::{ArchiveState, BookType, EntityRef, PageCount};
use shiro_protocol::{AttrKey, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind, RejectionReason};

#[test]
fn row7_create_rename_archive_group_tri_state_full_cells() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let g1 = group_id(1);
    let g2 = group_id(2);
    let g3 = group_id(3);
    let g_tomb_parent = group_id(88);
    let g_unknown = group_id(99);

    // Pre-seed an un-resurrected RichGroupTombstone(g_tomb_parent) for zero-premature-resurrection checks
    assert!(matches!(
        w.apply_and_fold(&cas, &env(90, 5, hlc(5, 0, 1), LibraryCommand::CreateGroup {
            group_id: g_tomb_parent, name: gname("TombParent"), parent_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(91, 6, hlc(6, 0, 1), LibraryCommand::DeleteGroup { group_id: g_tomb_parent })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb_parent));
    assert!(!w.snapshot.groups.contains_key(&g_tomb_parent));

    // CreateGroup State ③ unknown parent; State ① create; State ② IdempotentNoop; State ③ live diff Create HLC -> AlreadyExists
    assert_eq!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("Root"), parent_id: Some(g_unknown),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) })
    );
    let create_g1 = env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
        group_id: g1, name: gname("SciFi"), parent_id: None,
    });
    assert!(matches!(w.apply_and_fold(&cas, &create_g1), AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(
        w.apply_and_fold(&cas, &create_g1),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::IdempotentNoop, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(3, 12, hlc(12, 0, 2), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("SciFi"), parent_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Group(g1) })
    );
    // Zero premature resurrection guard: live g1 IdempotentNoop (same Create HLC) and AlreadyExists (diff Create HLC)
    // carrying parent_id: Some(g_tomb_parent) MUST have zero side effects and MUST NOT resurrect g_tomb_parent.
    let before_tomb_parent_guard = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(92, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("SciFi"), parent_id: Some(g_tomb_parent),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::IdempotentNoop, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(93, 13, hlc(13, 0, 2), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("SciFi"), parent_id: Some(g_tomb_parent),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Group(g1) })
    );
    assert_eq!(w, before_tomb_parent_guard);
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb_parent));
    assert!(!w.snapshot.groups.contains_key(&g_tomb_parent));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(4, 20, hlc(20, 0, 1), LibraryCommand::CreateGroup {
            group_id: g2, name: gname("SciFi"), parent_id: None,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.groups[&g2].name, gname("SciFi (1)"));

    // RenameGroup: State ③ unknown; State ① ok; State ② Stale; State ② NameSplit
    assert_eq!(
        w.apply_and_fold(&cas, &env(5, 25, hlc(25, 0, 1), LibraryCommand::RenameGroup {
            group_id: g_unknown, name: gname("X"),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) })
    );
    assert!(matches!(
        w.apply_and_fold(&cas, &env(6, 30, hlc(30, 0, 1), LibraryCommand::RenameGroup {
            group_id: g1, name: gname("Fantasy"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    let before_eq_rename = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(7, 35, hlc(15, 0, 1), LibraryCommand::RenameGroup {
            group_id: g1, name: gname("Old"),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(71, 99, hlc(30, 0, 1), LibraryCommand::RenameGroup {
            group_id: g1, name: gname("EqHlc"),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_eq_rename);
    // Rule G-7(2) self-exclusion: higher-HLC RenameGroup to same current name MUST NOT self-split
    assert!(matches!(
        w.apply_and_fold(&cas, &env(72, 32, hlc(32, 0, 1), LibraryCommand::RenameGroup {
            group_id: g1, name: gname("Fantasy"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].name, gname("Fantasy"));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupName(g1)), Some(hlc(32, 0, 1)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(8, 38, hlc(38, 0, 1), LibraryCommand::RenameGroup {
            group_id: g2, name: gname("Fantasy"),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.groups[&g1].name, gname("Fantasy"));
    assert_eq!(w.snapshot.groups[&g2].name, gname("Fantasy (1)"));

    // ArchiveGroup: State ③ unknown; State ① archive; State ② Stale (< and ==); State ① unarchive
    assert_eq!(
        w.apply_and_fold(&cas, &env(9, 40, hlc(40, 0, 1), LibraryCommand::ArchiveGroup {
            group_id: g_unknown, archived: true,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_unknown) })
    );
    assert!(matches!(
        w.apply_and_fold(&cas, &env(10, 42, hlc(42, 0, 1), LibraryCommand::ArchiveGroup {
            group_id: g1, archived: true,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Archived { archived_at: ts(42) });
    let before_eq_archive = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(11, 45, hlc(35, 0, 1), LibraryCommand::ArchiveGroup {
            group_id: g1, archived: false,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(111, 99, hlc(42, 0, 1), LibraryCommand::ArchiveGroup {
            group_id: g1, archived: false,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_eq_archive);
    assert!(matches!(
        w.apply_and_fold(&cas, &env(12, 50, hlc(50, 0, 1), LibraryCommand::ArchiveGroup {
            group_id: g1, archived: false,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g1].archive_state, ArchiveState::Active);
    assert_eq!(w.snapshot.groups[&g1].updated_at, ts(50));

    // Delete g2 -> CreateGroup under tombstoned g2 triggers GroupResurrection
    let _ = w.apply_and_fold(&cas, &env(13, 55, hlc(55, 0, 1), LibraryCommand::DeleteGroup { group_id: g2 }));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(14, 60, hlc(60, 0, 1), LibraryCommand::CreateGroup {
            group_id: g3, name: gname("Child"), parent_id: Some(g2),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::GroupResurrection, effect: Some(_) }
    ));
    assert!(w.snapshot.groups.contains_key(&g2));
    assert_eq!(w.snapshot.groups[&g3].parent_id, Some(g2));
}

#[test]
fn row8_and_row9_move_group_and_delete_group_tri_state_and_persistent_hlc() {
    let g1 = group_id(10);
    let g2 = group_id(20);
    let g_occ = group_id(21);
    let g_mover = group_id(22);
    let g_tomb_parent = group_id(88);
    let g_missing = group_id(99);
    let b1 = book_id(1);
    let h1 = hash(1);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Epub, fsize(256));
    let mut w = KernelWorld::default();

    let _ = w.apply_and_fold(&cas, &env(90, 5, hlc(5, 0, 1), LibraryCommand::CreateGroup {
        group_id: g_tomb_parent, name: gname("TombParentMove"), parent_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(91, 6, hlc(6, 0, 1), LibraryCommand::DeleteGroup {
        group_id: g_tomb_parent,
    }));
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb_parent));
    assert!(!w.snapshot.groups.contains_key(&g_tomb_parent));

    let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
        group_id: g1, name: gname("A"), parent_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 15, hlc(15, 0, 1), LibraryCommand::CreateGroup {
        group_id: g2, name: gname("B"), parent_id: None,
    }));

    // Row 8 MoveGroup: ① self-loop; ② unknown G; ④ unknown P; State ① move in & move back to None; ② Stale
    assert_eq!(
        w.apply_and_fold(&cas, &env(3, 20, hlc(20, 0, 1), LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g1) })),
        AdjudicationOutcome::HardRejection(RejectionReason::CycleDetected)
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(4, 20, hlc(20, 0, 1), LibraryCommand::MoveGroup { group_id: g_missing, parent_id: None })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(5, 25, hlc(25, 0, 1), LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g_missing) })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_missing) })
    );
    assert!(matches!(
        w.apply_and_fold(&cas, &env(6, 30, hlc(30, 0, 1), LibraryCommand::MoveGroup { group_id: g2, parent_id: Some(g1) })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    let before_eq_move = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(7, 32, hlc(20, 0, 1), LibraryCommand::MoveGroup { group_id: g2, parent_id: None })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(71, 99, hlc(30, 0, 1), LibraryCommand::MoveGroup { group_id: g2, parent_id: None })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    // Zero premature resurrection guard: stale/equal HLC MoveGroup targeting RichGroupTombstone MUST NOT resurrect it
    assert_eq!(
        w.apply_and_fold(&cas, &env(711, 99, hlc(20, 0, 1), LibraryCommand::MoveGroup {
            group_id: g2, parent_id: Some(g_tomb_parent),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(712, 99, hlc(30, 0, 1), LibraryCommand::MoveGroup {
            group_id: g2, parent_id: Some(g_tomb_parent),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_eq_move);
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb_parent));
    assert!(!w.snapshot.groups.contains_key(&g_tomb_parent));
    // Rule G-7(2) self-exclusion: higher-HLC MoveGroup to same current parent MUST NOT self-split name
    assert!(matches!(
        w.apply_and_fold(&cas, &env(72, 33, hlc(33, 0, 1), LibraryCommand::MoveGroup { group_id: g2, parent_id: Some(g1) })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g2].parent_id, Some(g1));
    assert_eq!(w.snapshot.groups[&g2].name, gname("B"), "in-place MoveGroup must exclude self from Rule G-7(2)");
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(g2)), Some(hlc(33, 0, 1)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(8, 35, hlc(35, 0, 1), LibraryCommand::MoveGroup { group_id: g2, parent_id: None })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.groups[&g2].parent_id, None);
    // Move g2 back under g1 for non-empty DeleteGroup check below
    let _ = w.apply_and_fold(&cas, &env(9, 36, hlc(36, 0, 1), LibraryCommand::MoveGroup { group_id: g2, parent_id: Some(g1) }));

    // MoveGroup into target parent colliding with sibling -> NameSplit using preserved GroupName(G) HLC (12 < 25)!
    let _ = w.apply_and_fold(&cas, &env(10, 12, hlc(12, 0, 1), LibraryCommand::CreateGroup {
        group_id: g_mover, name: gname("Same"), parent_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(11, 25, hlc(25, 0, 2), LibraryCommand::CreateGroup {
        group_id: g_occ, name: gname("Same"), parent_id: Some(g1),
    }));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(12, 90, hlc(90, 0, 1), LibraryCommand::MoveGroup { group_id: g_mover, parent_id: Some(g1) })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.groups[&g_mover].name, gname("Same"), "preserved GroupName HLC 12 < 25 preempts slot 0");
    assert_eq!(w.snapshot.groups[&g_occ].name, gname("Same (1)"));

    // Row 9 DeleteGroup: State ③ unknown; State ② non-empty; State ① empty -> RichGroupTombstone + ZERO HLC clear
    assert_eq!(
        w.apply_and_fold(&cas, &env(13, 40, hlc(40, 0, 1), LibraryCommand::DeleteGroup { group_id: g_missing })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Group(g_missing) })
    );
    assert!(matches!(
        w.apply_and_fold(&cas, &env(14, 45, hlc(45, 0, 1), LibraryCommand::DeleteGroup { group_id: g1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NonEmptyGroupDeleteAbsorbed, .. }
    ));
    match w.apply_and_fold(&cas, &env(15, 50, hlc(50, 0, 1), LibraryCommand::DeleteGroup { group_id: g2 })) {
        AdjudicationOutcome::OrthogonalMerge(eff) => {
            assert!(eff.hlc_delta.cleared_scopes.is_empty(), "Rule G-8(2): DeleteGroup MUST NEVER clear Group HLCs");
        }
        other => panic!("expected OrthogonalMerge deleting empty group, got {other:?}"),
    }
    assert!(w.tombstones.rich_groups.contains_key(&g2));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupName(g2)), Some(hlc(15, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::GroupParent(g2)), Some(hlc(36, 0, 1)));

    // Duplicate DeleteGroup + late Rename/Archive/Move hitting own RichGroupTombstone -> State ②
    assert!(matches!(
        w.apply_and_fold(&cas, &env(16, 55, hlc(55, 0, 1), LibraryCommand::DeleteGroup { group_id: g2 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DuplicateGroupDeleteAbsorbed, .. }
    ));
    assert_eq!(w.tombstones.rich_groups[&g2].deleted_hlc, hlc(55, 0, 1));
    assert_eq!(
        w.apply_and_fold(&cas, &env(17, 56, hlc(56, 0, 1), LibraryCommand::RenameGroup { group_id: g2, name: gname("Ghost") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(18, 57, hlc(57, 0, 1), LibraryCommand::ArchiveGroup { group_id: g2, archived: true })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(19, 58, hlc(58, 0, 1), LibraryCommand::MoveGroup { group_id: g2, parent_id: None })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    // Zero premature resurrection guard: MoveGroup on self RichGroupTombstone targeting RichGroupTombstone(g_tomb_parent)
    // and CreateGroup colliding own RichGroupTombstone with parent_id: Some(g_tomb_parent) MUST NOT resurrect g_tomb_parent.
    let before_self_tomb_move = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(191, 59, hlc(59, 0, 1), LibraryCommand::MoveGroup {
            group_id: g2, parent_id: Some(g_tomb_parent),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(192, 60, hlc(60, 0, 1), LibraryCommand::CreateGroup {
            group_id: g2, name: gname("RebornGuard"), parent_id: Some(g_tomb_parent),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Group(g2) })
    );
    assert_eq!(w, before_self_tomb_move);
    assert!(w.tombstones.rich_groups.contains_key(&g_tomb_parent));
    assert!(!w.snapshot.groups.contains_key(&g_tomb_parent));

    // CreateGroup colliding with own RichGroupTombstone -> State ③ AlreadyExists; AddBook resurrects g2
    assert_eq!(
        w.apply_and_fold(&cas, &env(20, 60, hlc(60, 0, 1), LibraryCommand::CreateGroup {
            group_id: g2, name: gname("Reborn"), parent_id: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Group(g2) })
    );
    assert!(matches!(
        w.apply_and_fold(&cas, &env(21, 70, hlc(70, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(256),
            page_count: PageCount::new(1), title: title("BookInG2"), group_id: Some(g2),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::GroupResurrection, effect: Some(_) }
    ));
    assert!(w.snapshot.groups.contains_key(&g2));
    assert!(!w.tombstones.rich_groups.contains_key(&g2));
}
