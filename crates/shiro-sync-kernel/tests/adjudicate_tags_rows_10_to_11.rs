mod common;

use common::{InMemoryCas, KernelWorld, env, hlc, tag_id, tcolor, tname, ts};
use shiro_domain::{EntityRef, TagValueRule};
use shiro_protocol::{AttrKey, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, AttrClearScope, ReconciliationKind, RejectionReason};

#[test]
fn row10_create_rename_recolor_tag_tri_state_full_cells() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let t_root = tag_id(1);
    let t_mid = tag_id(2);
    let t_sib = tag_id(3);
    let t_reparented = tag_id(4);
    let t_missing = tag_id(99);

    // CreateTag: State ③ unknown parent -> State ① create -> State ② IdempotentNoop -> State ③ diff HLC AlreadyExists
    assert_eq!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_root, name: tname("Root"), parent_id: Some(t_missing),
            color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_missing) })
    );
    let create_root = env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_root, name: tname("Root"), parent_id: None,
        color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
    });
    assert!(matches!(w.apply_and_fold(&cas, &create_root), AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagCreate(t_root)), Some(hlc(10, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_root)), Some(hlc(10, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_root)), Some(hlc(10, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagColor(t_root)), Some(hlc(10, 0, 1)));
    assert_eq!(
        w.apply_and_fold(&cas, &create_root),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::IdempotentNoop, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(3, 11, hlc(11, 0, 2), LibraryCommand::CreateTag {
            tag_id: t_root, name: tname("Root"), parent_id: None,
            color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Tag(t_root) })
    );

    // Create t_mid & sibling collision NameSplit
    assert!(matches!(
        w.apply_and_fold(&cas, &env(4, 15, hlc(15, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_mid, name: tname("Mid"), parent_id: Some(t_root),
            color: tcolor("#223344"), value_rule: TagValueRule::FreeText,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.attr_hlc.get(AttrKey::TagCreate(t_mid)), Some(hlc(15, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_mid)), Some(hlc(15, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_mid)), Some(hlc(15, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagColor(t_mid)), Some(hlc(15, 0, 1)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(5, 20, hlc(20, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_sib, name: tname("Mid"), parent_id: Some(t_root),
            color: tcolor("#334455"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.tags[&t_sib].name, tname("Mid (1)"));

    // RenameTag & RecolorTag: State ③ unknown; initial TagColor watermark guard (<= CreateTag HLC); State ① ok; State ② Stale; RenameTag State ② NameSplit
    assert_eq!(
        w.apply_and_fold(&cas, &env(6, 25, hlc(25, 0, 1), LibraryCommand::RenameTag { tag_id: t_missing, name: tname("X") })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(7, 25, hlc(25, 0, 1), LibraryCommand::RecolorTag { tag_id: t_missing, color: tcolor("#000000") })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_missing) })
    );
    // Out-of-order stale/equal RecolorTag with env.hlc <= CreateTag HLC (15) MUST be absorbed by initial TagColor watermark
    let before_init_color = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(71, 28, hlc(10, 0, 2), LibraryCommand::RecolorTag { tag_id: t_mid, color: tcolor("#990000") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(72, 29, hlc(15, 0, 1), LibraryCommand::RecolorTag { tag_id: t_mid, color: tcolor("#880000") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_init_color);
    assert_eq!(w.snapshot.tags[&t_mid].color, tcolor("#223344"));
    assert_eq!(w.snapshot.tags[&t_mid].created_at, ts(15));
    assert_eq!(w.snapshot.tags[&t_mid].updated_at, ts(15));

    assert!(matches!(
        w.apply_and_fold(&cas, &env(8, 30, hlc(30, 0, 1), LibraryCommand::RecolorTag { tag_id: t_mid, color: tcolor("#AABBCC") })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t_mid].color, tcolor("#AABBCC"));
    assert_eq!(w.snapshot.tags[&t_mid].created_at, ts(15));
    assert_eq!(w.snapshot.tags[&t_mid].updated_at, ts(30));
    assert_eq!(w.attr_hlc.get(AttrKey::TagColor(t_mid)), Some(hlc(30, 0, 1)));
    let before_stale_color = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(9, 31, hlc(20, 0, 1), LibraryCommand::RecolorTag { tag_id: t_mid, color: tcolor("#010203") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(91, 99, hlc(30, 0, 1), LibraryCommand::RecolorTag { tag_id: t_mid, color: tcolor("#FF00FF") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_stale_color);
    assert!(matches!(
        w.apply_and_fold(&cas, &env(10, 35, hlc(35, 0, 1), LibraryCommand::RenameTag { tag_id: t_mid, name: tname("Alpha") })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t_mid].name, tname("Alpha"));
    let before_stale_rename = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(11, 36, hlc(20, 0, 1), LibraryCommand::RenameTag { tag_id: t_mid, name: tname("Stale") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(111, 99, hlc(35, 0, 1), LibraryCommand::RenameTag { tag_id: t_mid, name: tname("EqHlc") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_stale_rename);
    // Rule G-7(2) self-exclusion: higher-HLC RenameTag with same current name MUST NOT self-split
    assert!(matches!(
        w.apply_and_fold(&cas, &env(112, 36, hlc(36, 0, 1), LibraryCommand::RenameTag { tag_id: t_mid, name: tname("Alpha") })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t_mid].name, tname("Alpha"));
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_mid)), Some(hlc(36, 0, 1)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(12, 38, hlc(38, 0, 1), LibraryCommand::RenameTag { tag_id: t_sib, name: tname("Alpha") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.tags[&t_sib].name, tname("Alpha (1)"));

    // Delete leaf t_mid -> CreateTag colliding own tombstone returns AlreadyExists; CreateTag under dead t_mid backtracks to t_root;
    // RenameTag & RecolorTag hitting Tombstone::Tag -> DeleteWinsAbsorbed
    let _ = w.apply_and_fold(&cas, &env(13, 40, hlc(40, 0, 1), LibraryCommand::DeleteTag { tag_id: t_mid }));
    assert_eq!(
        w.apply_and_fold(&cas, &env(14, 45, hlc(45, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_mid, name: tname("Reborn"), parent_id: None,
            color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Tag(t_mid) })
    );
    assert!(matches!(
        w.apply_and_fold(&cas, &env(15, 46, hlc(46, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_reparented, name: tname("UnderDead"), parent_id: Some(t_mid),
            color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::SemanticReconciliation { effect: Some(_), .. }
    ));
    assert_eq!(w.snapshot.tags[&t_reparented].parent_id, Some(t_root));
    assert_eq!(
        w.apply_and_fold(&cas, &env(16, 47, hlc(47, 0, 1), LibraryCommand::RenameTag { tag_id: t_mid, name: tname("Ghost") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(17, 48, hlc(48, 0, 1), LibraryCommand::RecolorTag { tag_id: t_mid, color: tcolor("#FFFFFF") })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
}

#[test]
fn row11_move_tag_and_delete_tag_tri_state_full_cells() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let t_root = tag_id(10);
    let t_parent = tag_id(11);
    let t_leaf = tag_id(12);
    let t_occ = tag_id(13);
    let t_mover = tag_id(14);
    let t_child = tag_id(15);
    let t_missing = tag_id(99);

    let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_root, name: tname("Root"), parent_id: None, color: tcolor("#111111"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 12, hlc(12, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_parent, name: tname("Parent"), parent_id: Some(t_root), color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(3, 14, hlc(14, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_leaf, name: tname("Leaf"), parent_id: None, color: tcolor("#333333"), value_rule: TagValueRule::FlagOnly,
    }));

    // MoveTag State ③: self-loop CycleDetected; unknown T; unknown Some(P)
    assert_eq!(
        w.apply_and_fold(&cas, &env(4, 20, hlc(20, 0, 1), LibraryCommand::MoveTag { tag_id: t_parent, parent_id: Some(t_parent) })),
        AdjudicationOutcome::HardRejection(RejectionReason::CycleDetected)
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(5, 20, hlc(20, 0, 1), LibraryCommand::MoveTag { tag_id: t_missing, parent_id: None })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(6, 20, hlc(20, 0, 1), LibraryCommand::MoveTag { tag_id: t_leaf, parent_id: Some(t_missing) })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_missing) })
    );

    // MoveTag State ① normal move + State ② StaleHlcAbsorbed (< and ==) + Rule G-7(2) in-place self-exclusion
    assert!(matches!(
        w.apply_and_fold(&cas, &env(7, 30, hlc(30, 0, 1), LibraryCommand::MoveTag { tag_id: t_leaf, parent_id: Some(t_parent) })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t_leaf].parent_id, Some(t_parent));
    assert_eq!(w.snapshot.tags[&t_leaf].created_at, ts(14));
    assert_eq!(w.snapshot.tags[&t_leaf].updated_at, ts(30));
    let before_stale_move = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(8, 32, hlc(20, 0, 1), LibraryCommand::MoveTag { tag_id: t_leaf, parent_id: None })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(81, 99, hlc(30, 0, 1), LibraryCommand::MoveTag { tag_id: t_leaf, parent_id: None })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_stale_move);
    assert!(matches!(
        w.apply_and_fold(&cas, &env(82, 31, hlc(31, 0, 1), LibraryCommand::MoveTag { tag_id: t_leaf, parent_id: Some(t_parent) })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.tags[&t_leaf].parent_id, Some(t_parent));
    assert_eq!(w.snapshot.tags[&t_leaf].name, tname("Leaf"), "in-place MoveTag must exclude self from Rule G-7(2)");
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_leaf)), Some(hlc(31, 0, 1)));

    // MoveTag State ② NameSplit using preserved TagName(T) HLC (11 < 25)!
    let _ = w.apply_and_fold(&cas, &env(9, 11, hlc(11, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_mover, name: tname("Same"), parent_id: None, color: tcolor("#444444"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(10, 25, hlc(25, 0, 2), LibraryCommand::CreateTag {
        tag_id: t_occ, name: tname("Same"), parent_id: Some(t_root), color: tcolor("#555555"), value_rule: TagValueRule::FlagOnly,
    }));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(11, 80, hlc(80, 0, 1), LibraryCommand::MoveTag { tag_id: t_mover, parent_id: Some(t_root) })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));
    assert_eq!(w.snapshot.tags[&t_mover].name, tname("Same"), "preserved TagName HLC 11 < 25 preempts slot 0");
    assert_eq!(w.snapshot.tags[&t_occ].name, tname("Same (1)"));

    // DeleteTag State ③ unknown; State ① leaf without children; State ② duplicate DeleteTag advances deleted_hlc & keeps last_parent_id;
    // MoveTag hitting own Tombstone::Tag -> DeleteWinsAbsorbed
    assert_eq!(
        w.apply_and_fold(&cas, &env(12, 85, hlc(85, 0, 1), LibraryCommand::DeleteTag { tag_id: t_missing })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_missing) })
    );
    match w.apply_and_fold(&cas, &env(13, 90, hlc(90, 0, 1), LibraryCommand::DeleteTag { tag_id: t_leaf })) {
        AdjudicationOutcome::OrthogonalMerge(eff) => {
            assert!(eff.hlc_delta.cleared_scopes.contains(&AttrClearScope::TagOwnAttrs(t_leaf)));
        }
        other => panic!("expected OrthogonalMerge deleting childless tag, got {other:?}"),
    }
    assert!(!w.snapshot.tags.contains_key(&t_leaf));
    assert_eq!(w.tombstones.tags[&t_leaf].deleted_hlc, hlc(90, 0, 1));
    assert_eq!(w.tombstones.tags[&t_leaf].last_parent_id, Some(t_parent));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(14, 95, hlc(95, 0, 1), LibraryCommand::DeleteTag { tag_id: t_leaf })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w.tombstones.tags[&t_leaf].deleted_hlc, hlc(95, 0, 1));
    assert_eq!(w.tombstones.tags[&t_leaf].last_parent_id, Some(t_parent));
    let before_dup_le = w.clone();
    assert!(matches!(
        w.apply_and_fold(&cas, &env(15, 95, hlc(88, 0, 2), LibraryCommand::DeleteTag { tag_id: t_leaf })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w, before_dup_le, "duplicate DeleteTag with env.hlc < deleted_hlc must not alter state");
    assert!(matches!(
        w.apply_and_fold(&cas, &env(151, 96, hlc(95, 0, 1), LibraryCommand::DeleteTag { tag_id: t_leaf })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w, before_dup_le, "duplicate DeleteTag with env.hlc == deleted_hlc must not alter state");
    assert_eq!(w.tombstones.tags[&t_leaf].deleted_hlc, hlc(95, 0, 1));
    assert_eq!(w.tombstones.tags[&t_leaf].last_parent_id, Some(t_parent));
    assert_eq!(
        w.apply_and_fold(&cas, &env(16, 96, hlc(96, 0, 1), LibraryCommand::MoveTag { tag_id: t_leaf, parent_id: None })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );

    // DeleteTag with direct child -> TagDeletePromoteChildren preserving child updated_at & TagParent HLC
    let _ = w.apply_and_fold(&cas, &env(17, 100, hlc(100, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_child, name: tname("Child"), parent_id: Some(t_parent), color: tcolor("#666666"), value_rule: TagValueRule::FlagOnly,
    }));
    let child_updated = w.snapshot.tags[&t_child].updated_at;
    let child_parent_hlc = w.attr_hlc.get(AttrKey::TagParent(t_child));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(18, 110, hlc(110, 0, 1), LibraryCommand::DeleteTag { tag_id: t_parent })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::TagDeletePromoteChildren, effect: Some(_) }
    ));
    assert!(!w.snapshot.tags.contains_key(&t_parent));
    assert_eq!(w.tombstones.tags[&t_parent].last_parent_id, Some(t_root));
    assert_eq!(w.snapshot.tags[&t_child].parent_id, Some(t_root));
    assert_eq!(w.snapshot.tags[&t_child].updated_at, child_updated);
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_child)), child_parent_hlc);
}

#[test]
fn row11_delete_root_tag_promotes_multiple_children_to_none_with_g7_split_and_preserved_watermarks() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let t_root = tag_id(200);
    let t_root_topic = tag_id(201);
    let t_root_beta = tag_id(202);
    let t_child_preempt = tag_id(203);
    let t_child_yield = tag_id(204);
    let t_child_solo = tag_id(205);

    let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_root, name: tname("RootDel"), parent_id: None,
        color: tcolor("#111111"), value_rule: TagValueRule::FlagOnly,
    }));
    // Root siblings: t_root_topic has newer TagName HLC (30) than t_child_preempt (20);
    // t_root_beta has older TagName HLC (15) than t_child_yield (40).
    let _ = w.apply_and_fold(&cas, &env(2, 30, hlc(30, 0, 2), LibraryCommand::CreateTag {
        tag_id: t_root_topic, name: tname("Topic"), parent_id: None,
        color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(3, 15, hlc(15, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_root_beta, name: tname("Beta"), parent_id: None,
        color: tcolor("#333333"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(4, 20, hlc(20, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_child_preempt, name: tname("Topic"), parent_id: Some(t_root),
        color: tcolor("#444444"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(5, 40, hlc(40, 0, 3), LibraryCommand::CreateTag {
        tag_id: t_child_yield, name: tname("Beta"), parent_id: Some(t_root),
        color: tcolor("#555555"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(6, 25, hlc(25, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_child_solo, name: tname("Solo"), parent_id: Some(t_root),
        color: tcolor("#666666"), value_rule: TagValueRule::FlagOnly,
    }));

    assert!(matches!(
        w.apply_and_fold(&cas, &env(7, 100, hlc(100, 0, 1), LibraryCommand::DeleteTag { tag_id: t_root })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::TagDeletePromoteChildren, effect: Some(_) }
    ));

    assert!(!w.snapshot.tags.contains_key(&t_root));
    assert_eq!(w.tombstones.tags[&t_root].last_parent_id, None);
    assert_eq!(w.tombstones.tags[&t_root].deleted_hlc, hlc(100, 0, 1));

    for child in [t_child_preempt, t_child_yield, t_child_solo] {
        assert_eq!(w.snapshot.tags[&child].parent_id, None, "root deletion must promote direct children to None");
    }
    // Preserved TagName watermarks decide root collisions via Rule G-7(2)
    assert_eq!(w.snapshot.tags[&t_child_preempt].name, tname("Topic"));
    assert_eq!(w.snapshot.tags[&t_root_topic].name, tname("Topic (1)"));
    assert_eq!(w.snapshot.tags[&t_root_beta].name, tname("Beta"));
    assert_eq!(w.snapshot.tags[&t_child_yield].name, tname("Beta (1)"));
    assert_eq!(w.snapshot.tags[&t_child_solo].name, tname("Solo"));

    // Passive promotion MUST NOT modify TagParent HLC or timestamps
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_child_preempt)), Some(hlc(20, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_child_yield)), Some(hlc(40, 0, 3)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t_child_solo)), Some(hlc(25, 0, 1)));
    assert_eq!(w.snapshot.tags[&t_child_preempt].created_at, ts(20));
    assert_eq!(w.snapshot.tags[&t_child_preempt].updated_at, ts(20));
    assert_eq!(w.snapshot.tags[&t_child_yield].created_at, ts(40));
    assert_eq!(w.snapshot.tags[&t_child_yield].updated_at, ts(40));
    assert_eq!(w.snapshot.tags[&t_child_solo].created_at, ts(25));
    assert_eq!(w.snapshot.tags[&t_child_solo].updated_at, ts(25));
    assert_eq!(w.snapshot.tags[&t_root_topic].updated_at, ts(30));
    assert_eq!(w.snapshot.tags[&t_root_beta].updated_at, ts(15));
}

#[test]
fn row10_rename_tag_preempts_sibling_bystanders_preserving_timestamps_and_watermarks() {
    let cas = InMemoryCas::default();
    let mut w = KernelWorld::default();
    let t_root = tag_id(30);
    let t_preemptor = tag_id(31);
    let t_bystander = tag_id(32);
    let t_bystander2 = tag_id(33);

    assert!(matches!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_root, name: tname("ParentScope"), parent_id: None,
            color: tcolor("#111111"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(2, 15, hlc(15, 0, 1), LibraryCommand::CreateTag {
            tag_id: t_preemptor, name: tname("Orig"), parent_id: Some(t_root),
            color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(3, 50, hlc(50, 0, 2), LibraryCommand::CreateTag {
            tag_id: t_bystander, name: tname("Shared"), parent_id: Some(t_root),
            color: tcolor("#333333"), value_rule: TagValueRule::FreeText,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(4, 60, hlc(55, 0, 2), LibraryCommand::RecolorTag {
            tag_id: t_bystander, color: tcolor("#444444"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(5, 70, hlc(70, 0, 3), LibraryCommand::CreateTag {
            tag_id: t_bystander2, name: tname("Shared (1)"), parent_id: Some(t_root),
            color: tcolor("#555555"), value_rule: TagValueRule::FlagOnly,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));

    let by1_before = w.snapshot.tags[&t_bystander].clone();
    let by2_before = w.snapshot.tags[&t_bystander2].clone();
    assert_eq!(by1_before.created_at, ts(50));
    assert_eq!(by1_before.updated_at, ts(60));
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_bystander)), Some(hlc(50, 0, 2)));
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_bystander2)), Some(hlc(70, 0, 3)));

    // RenameTag with TagCreate(15) < env.hlc(30) < occ.TagName(50) < occ2.TagName(70)
    // MUST preempt slot 0 and cascade bystanders to (1) and (2) while keeping their timestamps & TagName HLCs intact.
    assert!(matches!(
        w.apply_and_fold(&cas, &env(6, 80, hlc(30, 0, 1), LibraryCommand::RenameTag {
            tag_id: t_preemptor, name: tname("Shared"),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::NameSplit, effect: Some(_) }
    ));

    assert_eq!(w.snapshot.tags[&t_preemptor].name, tname("Shared"));
    assert_eq!(w.snapshot.tags[&t_preemptor].created_at, ts(15));
    assert_eq!(w.snapshot.tags[&t_preemptor].updated_at, ts(80));
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_preemptor)), Some(hlc(30, 0, 1)));

    assert_eq!(w.snapshot.tags[&t_bystander].name, tname("Shared (1)"));
    assert_eq!(w.snapshot.tags[&t_bystander].created_at, by1_before.created_at);
    assert_eq!(w.snapshot.tags[&t_bystander].updated_at, by1_before.updated_at);
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_bystander)), Some(hlc(50, 0, 2)));

    assert_eq!(w.snapshot.tags[&t_bystander2].name, tname("Shared (2)"));
    assert_eq!(w.snapshot.tags[&t_bystander2].created_at, by2_before.created_at);
    assert_eq!(w.snapshot.tags[&t_bystander2].updated_at, by2_before.updated_at);
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t_bystander2)), Some(hlc(70, 0, 3)));
}
