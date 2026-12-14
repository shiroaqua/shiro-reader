#![cfg(test)]
mod common;

use std::{collections::HashMap, num::NonZeroUsize};
use common::{
    add_book_cmd, batch_id, bm_label, book_id, bookmark_id, cmd_id, gname, group_id, hash_b, hlc,
    make_outbox_meta, pdf_bm_loc, subtitle, tag_id, tcolor, title, tname, ts,
};
use shiro_client_engine::{DepExtractionContext, FlatCausalDag, OutboxEdge};
use shiro_domain::{NonEmptyVec, TagValueRule};
use shiro_protocol::{BookMetadataFieldPatch, DepKind, LibraryCommand, OutboxStatus};

#[test]
fn dep_extraction_distinguishes_hard_precondition_from_ordering_barrier_and_canonical_stem() {
    let (g1, g2) = (group_id(1), group_id(2));
    let (b1, b_base) = (book_id(1), book_id(4));
    let t1 = tag_id(1);

    let dag = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(1_000, 0, 1), 1_000, vec![],
                LibraryCommand::CreateGroup { group_id: g1, name: gname("SciFi"), parent_id: None }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(2_000, 0, 1), 2_000, vec![cmd_id(1)],
                LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g2) }),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(1_500, 0, 1), 1_500, vec![],
                add_book_cmd(1, 1, "Dune", Some(g1))),
            make_outbox_meta(4, 4, OutboxStatus::Queued { ever_sent: false }, hlc(1_600, 0, 1), 1_600, vec![],
                LibraryCommand::CreateTag { tag_id: t1, name: tname("Fav"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(5, 5, OutboxStatus::Queued { ever_sent: false }, hlc(1_700, 0, 1), 1_700, vec![],
                add_book_cmd(3, 3, "Foundation", Some(g1))),
            make_outbox_meta(6, 6, OutboxStatus::Queued { ever_sent: false }, hlc(1_750, 0, 1), 1_750, vec![],
                LibraryCommand::MoveBook { book_id: b_base, group_id: None }),
        ],
        [
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition },
        ],
    );
    let ctx = DepExtractionContext::default();

    // 1) AddBook(B2, "Dune (1)", Some(g1)):
    //    - HardPrecondition -> CreateGroup(g1) [cmd 1]
    //    - OrderingBarrier  -> MoveGroup(g1) [cmd 2]
    //    - OrderingBarrier  -> AddBook(B1, "Dune", Some(g1)) [cmd 3] via same CanonicalStem ("Dune") in g1!
    //    - ZERO edge to unrelated stem AddBook(B3, "Foundation", Some(g1)) [cmd 5]!
    let res = dag.extract_dependencies_for(cmd_id(10), &add_book_cmd(2, 2, "Dune (1)", Some(g1)), ts(1_200), &ctx);
    assert_eq!(res.hard_precondition_ids, vec![cmd_id(1)]);
    assert!(res.edges.contains(&OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(10), dep_kind: DepKind::HardPrecondition }));
    assert!(res.edges.contains(&OutboxEdge { parent_cmd_id: cmd_id(2), child_cmd_id: cmd_id(10), dep_kind: DepKind::OrderingBarrier }));
    assert!(res.edges.contains(&OutboxEdge { parent_cmd_id: cmd_id(3), child_cmd_id: cmd_id(10), dep_kind: DepKind::OrderingBarrier }));
    assert!(!res.edges.iter().any(|e| e.parent_cmd_id == cmd_id(5)), "unrelated stem must not mount barrier");
    assert_eq!(res.occurred_at_floor, ts(1_200), "OrderingBarrier (2000ms) must NOT inflate occurred_at_floor");

    // 2) AttachBookTag(B1, T1) mounts BOTH AddBook(B1) and CreateTag(T1) as HardPrecondition.
    let tag_res = dag.extract_dependencies_for(
        cmd_id(11),
        &LibraryCommand::AttachBookTag { book_id: b1, tag_id: t1, value: None },
        ts(1_000),
        &ctx,
    );
    assert!(tag_res.hard_precondition_ids.contains(&cmd_id(3)));
    assert!(tag_res.hard_precondition_ids.contains(&cmd_id(4)));
    assert_eq!(tag_res.occurred_at_floor, ts(1_600), "occurred_at_floor respects HardPrecondition parents");

    // 3) Rule D-2(1) DeleteGroup(g1):
    //    - HardPrecondition -> CreateGroup(g1) [cmd 1], same_tx_fanout [cmd 3],
    //      base_* member book evacuation MoveBook(b_base, None) [cmd 6],
    //      AND base_* member subgroup evacuation MoveGroup(g_sub_base, None) [cmd 7];
    //    - OrderingBarrier  -> MoveGroup(g1, _) [cmd 2], non-base_* transient AddBook(b3, _, Some(g1)) [cmd 5],
    //      AND non-base_* transient CreateGroup(g_tmp, _, Some(g1)) [cmd 8] (NEVER in hard_precondition_ids!).
    let (g_sub_base, g_tmp) = (group_id(7), group_id(8));
    let dag_with_subgroups = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(1_000, 0, 1), 1_000, vec![],
                LibraryCommand::CreateGroup { group_id: g1, name: gname("SciFi"), parent_id: None }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(2_000, 0, 1), 2_000, vec![cmd_id(1)],
                LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g2) }),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(1_500, 0, 1), 1_500, vec![],
                add_book_cmd(1, 1, "Dune", Some(g1))),
            make_outbox_meta(5, 5, OutboxStatus::Queued { ever_sent: false }, hlc(1_700, 0, 1), 1_700, vec![],
                add_book_cmd(3, 3, "Foundation", Some(g1))),
            make_outbox_meta(6, 6, OutboxStatus::Queued { ever_sent: false }, hlc(1_750, 0, 1), 1_750, vec![],
                LibraryCommand::MoveBook { book_id: b_base, group_id: None }),
            make_outbox_meta(7, 7, OutboxStatus::Queued { ever_sent: false }, hlc(1_800, 0, 1), 1_800, vec![],
                LibraryCommand::MoveGroup { group_id: g_sub_base, parent_id: None }),
            make_outbox_meta(8, 8, OutboxStatus::Queued { ever_sent: false }, hlc(1_950, 0, 1), 1_950, vec![cmd_id(1)],
                LibraryCommand::CreateGroup { group_id: g_tmp, name: gname("TransientSub"), parent_id: Some(g1) }),
        ],
        [
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(8), dep_kind: DepKind::HardPrecondition },
        ],
    );
    let del_ctx = DepExtractionContext {
        base_group_member_books: HashMap::from([(g1, vec![b_base])]),
        base_group_member_subgroups: HashMap::from([(g1, vec![g_sub_base])]),
        same_tx_fanout_cmd_ids: vec![cmd_id(3)],
    };
    let del_res = dag_with_subgroups.extract_dependencies_for(
        cmd_id(12),
        &LibraryCommand::DeleteGroup { group_id: g1 },
        ts(1_600),
        &del_ctx,
    );
    assert!(del_res.hard_precondition_ids.contains(&cmd_id(1)));
    assert!(del_res.hard_precondition_ids.contains(&cmd_id(3)));
    assert!(del_res.hard_precondition_ids.contains(&cmd_id(6)), "base_* member book evacuation MUST mount HardPrecondition");
    assert!(del_res.hard_precondition_ids.contains(&cmd_id(7)), "base_* member subgroup evacuation MUST mount HardPrecondition");
    assert!(!del_res.hard_precondition_ids.contains(&cmd_id(2)), "MoveGroup(g1) must NOT enter hard_precondition_ids");
    assert!(!del_res.hard_precondition_ids.contains(&cmd_id(5)), "non-base_* transient AddBook must NOT enter hard_precondition_ids");
    assert!(!del_res.hard_precondition_ids.contains(&cmd_id(8)), "non-base_* transient CreateGroup must NOT enter hard_precondition_ids");
    assert!(del_res.edges.contains(&OutboxEdge { parent_cmd_id: cmd_id(6), child_cmd_id: cmd_id(12), dep_kind: DepKind::HardPrecondition }));
    assert!(del_res.edges.contains(&OutboxEdge { parent_cmd_id: cmd_id(7), child_cmd_id: cmd_id(12), dep_kind: DepKind::HardPrecondition }));
    assert!(del_res.edges.contains(&OutboxEdge { parent_cmd_id: cmd_id(2), child_cmd_id: cmd_id(12), dep_kind: DepKind::OrderingBarrier }));
    assert!(del_res.edges.contains(&OutboxEdge { parent_cmd_id: cmd_id(5), child_cmd_id: cmd_id(12), dep_kind: DepKind::OrderingBarrier }));
    assert!(del_res.edges.contains(&OutboxEdge { parent_cmd_id: cmd_id(8), child_cmd_id: cmd_id(12), dep_kind: DepKind::OrderingBarrier }));
    assert_eq!(del_res.occurred_at_floor, ts(1_800), "floor follows HardPrecondition cmd 7 (1800ms), NOT OrderingBarrier cmd 2 (2000ms) or cmd 8 (1950ms)");
}

#[test]
fn hard_precondition_eviction_cascades_while_ordering_barrier_unlocks_without_collateral_damage() {
    let (b1, b2) = (book_id(20), book_id(21));
    let bm1 = bookmark_id(20);
    let g1 = group_id(20);

    // C1: AddBook(B1, "Dune", None) [root]
    // C2: AddBookmark(B1) --HardPrecondition--> C1
    // C3: UpdateBookmarkLabel(B1) --HardPrecondition--> C2 & C1
    // C4: AddBook(B2, "Dune (1)", None) --OrderingBarrier--> C1 (same stem "Dune" at root!)
    // C5: MoveBook(B2, Some(g1)) --HardPrecondition--> C4 (NO hard edge to C1)
    // C6: SetBookMetadata(B2, Subtitle) --HardPrecondition--> C4 & OrderingBarrier--> C1
    // C7: AddBook(B3, "Dune (2)", None) [BlockedOnAsset] --OrderingBarrier--> C1
    // C8: SetBookTitle(B3, "Dune X") [BlockedOnCausal] --HardPrecondition--> C7
    let b3 = book_id(22);
    let dag = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(1)) }, hlc(100, 0, 1), 100, vec![], add_book_cmd(20, 1, "Dune", None)),
            make_outbox_meta(2, 2, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() }, hlc(200, 0, 1), 200, vec![cmd_id(1)],
                LibraryCommand::AddBookmark { bookmark_id: bm1, book_id: b1, locator: pdf_bm_loc(1), progression: None, label: Some(bm_label("A")) }),
            make_outbox_meta(3, 3, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(2).unwrap() }, hlc(300, 0, 1), 300, vec![cmd_id(1), cmd_id(2)],
                LibraryCommand::UpdateBookmarkLabel { book_id: b1, bookmark_id: bm1, label: Some(bm_label("B")) }),
            make_outbox_meta(4, 4, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() }, hlc(400, 0, 1), 400, vec![], add_book_cmd(21, 2, "Dune (1)", None)),
            make_outbox_meta(5, 5, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() }, hlc(500, 0, 1), 500, vec![cmd_id(4)],
                LibraryCommand::MoveBook { book_id: b2, group_id: Some(g1) }),
            make_outbox_meta(6, 6, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(2).unwrap() }, hlc(600, 0, 1), 600, vec![cmd_id(4)],
                LibraryCommand::SetBookMetadata { book_id: b2, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("Safe"))) }),
            make_outbox_meta(7, 7, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(3)) }, hlc(700, 0, 1), 700, vec![], add_book_cmd(22, 3, "Dune (2)", None)),
            make_outbox_meta(8, 8, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() }, hlc(800, 0, 1), 800, vec![cmd_id(7)],
                LibraryCommand::SetBookTitle { book_id: b3, title: title("Dune X") }),
        ],
        [
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(2), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(4), dep_kind: DepKind::OrderingBarrier },
            OutboxEdge { parent_cmd_id: cmd_id(4), child_cmd_id: cmd_id(5), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(4), child_cmd_id: cmd_id(6), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(6), dep_kind: DepKind::OrderingBarrier },
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(7), dep_kind: DepKind::OrderingBarrier },
            OutboxEdge { parent_cmd_id: cmd_id(7), child_cmd_id: cmd_id(8), dep_kind: DepKind::HardPrecondition },
        ],
    );

    let plan = dag.plan_hard_precondition_eviction(&[cmd_id(1)]);
    assert_eq!(plan.evicted_cmd_ids, vec![cmd_id(1), cmd_id(2), cmd_id(3)]);
    for survivor in [cmd_id(4), cmd_id(5), cmd_id(6), cmd_id(7), cmd_id(8)] {
        assert!(!plan.evicted_cmd_ids.contains(&survivor), "survivor {survivor:?} MUST NOT be collateral-evicted");
    }
    assert!(plan.removed_ordering_barriers.contains(&(cmd_id(1), cmd_id(4))));
    assert!(plan.removed_ordering_barriers.contains(&(cmd_id(1), cmd_id(6))));
    assert!(plan.removed_ordering_barriers.contains(&(cmd_id(1), cmd_id(7))));
    // Multi-hop fixpoint propagation unlocks C4 AND its transitive children C5 & C6!
    assert!(plan.refreshed_ready_ids.contains(&cmd_id(4)), "removing OrderingBarrier unlocks C4 immediately");
    assert!(plan.refreshed_ready_ids.contains(&cmd_id(5)), "fixpoint propagation must also unlock C5");
    assert!(plan.refreshed_ready_ids.contains(&cmd_id(6)), "fixpoint propagation must also unlock C6");
    // C7 remains BlockedOnAsset and C8 remains BlockedOnCausal; neither may be promoted!
    assert!(!plan.refreshed_ready_ids.contains(&cmd_id(7)), "BlockedOnAsset C7 must stay blocked");
    assert!(!plan.refreshed_ready_ids.contains(&cmd_id(8)), "child C8 of BlockedOnAsset C7 must stay blocked");
}

#[test]
fn readiness_fixpoint_and_max_unacked_ever_sent_budget_preserve_topo_order() {
    let (b1, b_diamond) = (book_id(30), book_id(32));
    let t_diamond = tag_id(32);
    // C1: InFlight (ever_sent=true); C2: Queued (ever_sent=true, re-queued after reconnect);
    // C3: BlockedOnCausal (parent C2 is Queued -> fixpoint must promote C3 to Queued);
    // C4: Queued (ever_sent=false, depends on C3 via OrderingBarrier);
    // Two-parent diamond: C5 (CreateTag, Queued) + C6 (AddBook, BlockedOnAsset) -> C7 (AttachBookTag, BlockedOnCausal);
    // C8: independent ready CreateGroup at higher seq MUST still be selected past blocked diamond C7!
    let mut dag = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::InFlight { push_batch_id: batch_id(1) }, hlc(100, 0, 1), 100, vec![], add_book_cmd(30, 1, "A", None)),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: true }, hlc(200, 0, 1), 200, vec![cmd_id(1)],
                LibraryCommand::SetBookTitle { book_id: b1, title: title("A2") }),
            make_outbox_meta(3, 3, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() }, hlc(300, 0, 1), 300, vec![cmd_id(2)],
                LibraryCommand::ArchiveBook { book_id: b1, archived: true }),
            make_outbox_meta(4, 4, OutboxStatus::Queued { ever_sent: false }, hlc(400, 0, 1), 400, vec![],
                add_book_cmd(31, 2, "A2 (1)", None)),
            make_outbox_meta(5, 5, OutboxStatus::Queued { ever_sent: false }, hlc(500, 0, 1), 500, vec![],
                LibraryCommand::CreateTag { tag_id: t_diamond, name: tname("DiamondTag"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(6, 6, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(32)) }, hlc(600, 0, 1), 600, vec![],
                add_book_cmd(32, 32, "PendingAssetBook", None)),
            make_outbox_meta(7, 7, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() }, hlc(700, 0, 1), 700, vec![cmd_id(5), cmd_id(6)],
                LibraryCommand::AttachBookTag { book_id: b_diamond, tag_id: t_diamond, value: None }),
            make_outbox_meta(8, 8, OutboxStatus::Queued { ever_sent: false }, hlc(800, 0, 1), 800, vec![],
                LibraryCommand::CreateGroup { group_id: group_id(32), name: gname("IndepReady"), parent_id: None }),
        ],
        [
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(2), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(3), child_cmd_id: cmd_id(4), dep_kind: DepKind::OrderingBarrier },
            OutboxEdge { parent_cmd_id: cmd_id(5), child_cmd_id: cmd_id(7), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(6), child_cmd_id: cmd_id(7), dep_kind: DepKind::HardPrecondition },
        ],
    );

    let promoted = dag.recompute_readiness_fixpoint();
    assert!(promoted.contains(&cmd_id(3)));
    assert!(!promoted.contains(&cmd_id(7)), "diamond child C7 with one BlockedOnAsset parent MUST stay blocked");

    // Budget = 3 total unacked ever_sent: C1 & C2 already ever_sent (2 slots), so only 1 new slot (C3) allowed!
    let cand = dag.select_topological_ready_candidates(NonZeroUsize::new(3).unwrap());
    assert_eq!(cand.b_sent.iter().map(|e| e.command_id).collect::<Vec<_>>(), vec![cmd_id(2)]);
    assert_eq!(cand.b_new.iter().map(|e| e.command_id).collect::<Vec<_>>(), vec![cmd_id(3)]);

    // Wide budget = 10: C3, C4, C5, C8 are all admitted in topo order; blocked C6 & diamond C7 are skipped!
    let wide = dag.select_topological_ready_candidates(NonZeroUsize::new(10).unwrap());
    assert_eq!(wide.b_sent.iter().map(|e| e.command_id).collect::<Vec<_>>(), vec![cmd_id(2)]);
    assert_eq!(
        wide.b_new.iter().map(|e| e.command_id).collect::<Vec<_>>(),
        vec![cmd_id(3), cmd_id(4), cmd_id(5), cmd_id(8)]
    );

    // Budget = 2: C1 & C2 already fill budget, so b_sent still drains C2 while b_new MUST be empty.
    let tight = dag.select_topological_ready_candidates(NonZeroUsize::new(2).unwrap());
    assert_eq!(tight.b_sent.len(), 1);
    assert!(tight.b_new.is_empty());
}
