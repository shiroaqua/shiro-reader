#![cfg(test)]

mod common;

use common::{
    add_book_cmd, bm_label, book_id, bookmark_id, cmd_id, epub_hl_loc, gname, group_id, hlc,
    make_outbox_meta, pdf_bm_loc, quote, span_id, subtitle, tag_id, tcolor, title, tname, ts,
    yellow_appearance,
};
use shiro_client_engine::{DepExtractionContext, FlatCausalDag, OutboxEdge};
use shiro_domain::TagValueRule;
use shiro_protocol::{BookMetadataFieldPatch, DepKind, LibraryCommand, OutboxStatus};

fn has_edge(edges: &[OutboxEdge], parent: u128, child: u128, kind: DepKind) -> bool {
    edges.contains(&OutboxEdge {
        parent_cmd_id: cmd_id(parent),
        child_cmd_id: cmd_id(child),
        dep_kind: kind,
    })
}

#[test]
fn book_and_annotation_dep_whitelist_forbids_orthogonal_tail_edges() {
    let (b1, b_other, g1, t1, bm1, sp1) = (
        book_id(1), book_id(2), group_id(1), tag_id(1), bookmark_id(1), span_id(1),
    );
    let dag = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(1_000, 0, 1), 1_000, vec![],
                add_book_cmd(1, 1, "Alpha", None)),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(1_100, 0, 1), 1_100, vec![cmd_id(1)],
                LibraryCommand::SetBookTitle { book_id: b1, title: title("Alpha II") }),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(1_200, 0, 1), 1_200, vec![cmd_id(1)],
                LibraryCommand::ArchiveBook { book_id: b1, archived: true }),
            make_outbox_meta(4, 4, OutboxStatus::Queued { ever_sent: false }, hlc(1_300, 0, 1), 1_300, vec![cmd_id(1)],
                LibraryCommand::AddBookmark { bookmark_id: bm1, book_id: b1, locator: pdf_bm_loc(1), progression: None, label: Some(bm_label("P1")) }),
            make_outbox_meta(5, 5, OutboxStatus::Queued { ever_sent: false }, hlc(1_400, 0, 1), 1_400, vec![cmd_id(1)],
                LibraryCommand::AddBookSpan { span_id: sp1, book_id: b1, locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"), progression: None, quote: quote("Q"), appearance: yellow_appearance() }),
            make_outbox_meta(6, 6, OutboxStatus::Queued { ever_sent: false }, hlc(1_500, 0, 1), 1_500, vec![],
                LibraryCommand::CreateGroup { group_id: g1, name: gname("Shelf"), parent_id: None }),
            make_outbox_meta(7, 7, OutboxStatus::Queued { ever_sent: false }, hlc(1_600, 0, 1), 1_600, vec![cmd_id(6)],
                LibraryCommand::MoveGroup { group_id: g1, parent_id: None }),
            make_outbox_meta(8, 8, OutboxStatus::Queued { ever_sent: false }, hlc(1_700, 0, 1), 1_700, vec![cmd_id(6)],
                LibraryCommand::DeleteGroup { group_id: g1 }),
            make_outbox_meta(9, 9, OutboxStatus::Queued { ever_sent: false }, hlc(1_800, 0, 1), 1_800, vec![],
                LibraryCommand::CreateTag { tag_id: t1, name: tname("T1"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(10, 10, OutboxStatus::Queued { ever_sent: false }, hlc(1_900, 0, 1), 1_900, vec![],
                add_book_cmd(2, 2, "Unrelated", None)),
        ],
        vec![],
    );
    let empty_ctx = DepExtractionContext::default();

    // Orthogonal book commands mount ONLY AddBook(b1) as HardPrecondition (NEVER prior SetBookTitle/ArchiveBook/unrelated book!).
    for (cid, cmd) in [
        (20, LibraryCommand::SetBookTitle { book_id: b1, title: title("UniqueNew") }),
        (21, LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("Sub"))) }),
        (22, LibraryCommand::ArchiveBook { book_id: b1, archived: false }),
        (23, LibraryCommand::DeleteBook { book_id: b1 }),
        (24, LibraryCommand::AddBookmark { bookmark_id: bookmark_id(9), book_id: b1, locator: pdf_bm_loc(2), progression: None, label: None }),
        (25, LibraryCommand::AddBookSpan { span_id: span_id(9), book_id: b1, locator: epub_hl_loc("ch1.xhtml", "/6/4,/1:0,/1:2"), progression: None, quote: quote("X"), appearance: yellow_appearance() }),
    ] {
        let res = dag.extract_dependencies_for(cmd_id(cid), &cmd, ts(900), &empty_ctx);
        assert_eq!(res.hard_precondition_ids, vec![cmd_id(1)], "cmd {cid} must mount only AddBook(b1)");
        assert!(res.edges.iter().all(|e| e.parent_cmd_id != cmd_id(2) && e.parent_cmd_id != cmd_id(3) && e.parent_cmd_id != cmd_id(10)),
            "cmd {cid} must not mount orthogonal tail or unrelated book");
        assert_eq!(res.occurred_at_floor, ts(1_000));
    }

    // UpdateBookmarkLabel & DeleteBookmark mount BOTH AddBook(b1) and AddBookmark(bm1).
    for (cid, cmd) in [
        (26, LibraryCommand::UpdateBookmarkLabel { book_id: b1, bookmark_id: bm1, label: Some(bm_label("P2")) }),
        (27, LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm1 }),
    ] {
        let res = dag.extract_dependencies_for(cmd_id(cid), &cmd, ts(900), &empty_ctx);
        assert!(res.hard_precondition_ids.contains(&cmd_id(1)) && res.hard_precondition_ids.contains(&cmd_id(4)));
        assert_eq!(res.hard_precondition_ids.len(), 2);
        assert_eq!(res.occurred_at_floor, ts(1_300));
    }

    // RestyleBookSpan & DeleteBookSpan mount BOTH AddBook(b1) and AddBookSpan(sp1).
    for (cid, cmd) in [
        (28, LibraryCommand::RestyleBookSpan { book_id: b1, span_id: sp1, appearance: yellow_appearance() }),
        (29, LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp1 }),
    ] {
        let res = dag.extract_dependencies_for(cmd_id(cid), &cmd, ts(900), &empty_ctx);
        assert!(res.hard_precondition_ids.contains(&cmd_id(1)) && res.hard_precondition_ids.contains(&cmd_id(5)));
        assert_eq!(res.hard_precondition_ids.len(), 2);
        assert_eq!(res.occurred_at_floor, ts(1_400));
    }

    // AddBook(B, ..., Some(g1)): Hard -> CreateGroup(g1); Ordering -> MoveGroup(g1), DeleteGroup(g1).
    let ab = dag.extract_dependencies_for(
        cmd_id(33),
        &add_book_cmd(33, 33, "BookInGroup", Some(g1)),
        ts(900),
        &empty_ctx,
    );
    assert_eq!(ab.hard_precondition_ids, vec![cmd_id(6)]);
    assert!(has_edge(&ab.edges, 7, 33, DepKind::OrderingBarrier), "AddBook(..., Some(g)) must mount MoveGroup(g) OrderingBarrier");
    assert!(has_edge(&ab.edges, 8, 33, DepKind::OrderingBarrier), "AddBook(..., Some(g)) must mount DeleteGroup(g) OrderingBarrier");
    assert!(!ab.hard_precondition_ids.contains(&cmd_id(7)) && !ab.hard_precondition_ids.contains(&cmd_id(8)));

    // MoveBook(b1, Some(g1)): Hard -> AddBook(b1), CreateGroup(g1); Ordering -> MoveGroup(g1), DeleteGroup(g1).
    let mv = dag.extract_dependencies_for(cmd_id(30), &LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) }, ts(900), &empty_ctx);
    assert!(mv.hard_precondition_ids.contains(&cmd_id(1)) && mv.hard_precondition_ids.contains(&cmd_id(6)));
    assert!(has_edge(&mv.edges, 7, 30, DepKind::OrderingBarrier));
    assert!(has_edge(&mv.edges, 8, 30, DepKind::OrderingBarrier));
    assert!(!mv.hard_precondition_ids.contains(&cmd_id(7)) && !mv.hard_precondition_ids.contains(&cmd_id(8)));

    // DetachBookTag(b1, t1): Hard -> AddBook(b1), CreateTag(t1).
    let det = dag.extract_dependencies_for(cmd_id(31), &LibraryCommand::DetachBookTag { book_id: b1, tag_id: t1 }, ts(900), &empty_ctx);
    assert!(det.hard_precondition_ids.contains(&cmd_id(1)) && det.hard_precondition_ids.contains(&cmd_id(9)));
    assert_eq!(det.hard_precondition_ids.len(), 2);

    // Manual-merge trailing DeleteBook(source=b1) mounts AddBook(b1) + all retained same_tx_fanout commands as HardPrecondition.
    let merge_ctx = DepExtractionContext {
        same_tx_fanout_cmd_ids: vec![cmd_id(4), cmd_id(5)],
        ..Default::default()
    };
    let merge_del = dag.extract_dependencies_for(cmd_id(32), &LibraryCommand::DeleteBook { book_id: b1 }, ts(900), &merge_ctx);
    assert!(merge_del.hard_precondition_ids.contains(&cmd_id(1)));
    assert!(merge_del.hard_precondition_ids.contains(&cmd_id(4)));
    assert!(merge_del.hard_precondition_ids.contains(&cmd_id(5)));
    assert!(!merge_del.hard_precondition_ids.contains(&cmd_id(10)));
    let _ = b_other;
}

#[test]
fn group_tag_tree_and_delete_tag_complete_dual_edge_whitelist() {
    let (gp, gc, g_new) = (group_id(10), group_id(11), group_id(12));
    let (tp, tc, t_new, t_sub_tmp, b1) = (tag_id(10), tag_id(11), tag_id(12), tag_id(13), book_id(10));

    let dag = FlatCausalDag::from_persisted(
        [
            // Group tree entries: CreateGroup(gp), MoveGroup(gp), DeleteGroup(gp), CreateGroup(gc), MoveGroup(gc), ArchiveGroup(gc)
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateGroup { group_id: gp, name: gname("ParentG"), parent_id: None }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(1)],
                LibraryCommand::MoveGroup { group_id: gp, parent_id: None }),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(300, 0, 1), 300, vec![cmd_id(1)],
                LibraryCommand::DeleteGroup { group_id: gp }),
            make_outbox_meta(4, 4, OutboxStatus::Queued { ever_sent: false }, hlc(150, 0, 1), 150, vec![],
                LibraryCommand::CreateGroup { group_id: gc, name: gname("ChildG"), parent_id: None }),
            make_outbox_meta(5, 5, OutboxStatus::Queued { ever_sent: false }, hlc(250, 0, 1), 250, vec![cmd_id(4)],
                LibraryCommand::MoveGroup { group_id: gc, parent_id: None }),
            make_outbox_meta(6, 6, OutboxStatus::Queued { ever_sent: false }, hlc(260, 0, 1), 260, vec![cmd_id(4)],
                LibraryCommand::ArchiveGroup { group_id: gc, archived: true }),
            make_outbox_meta(7, 7, OutboxStatus::Queued { ever_sent: false }, hlc(270, 0, 1), 270, vec![cmd_id(4)],
                LibraryCommand::DeleteGroup { group_id: gc }),
            // Tag tree entries: CreateTag(tp), MoveTag(tp), DeleteTag(tp), CreateTag(tc), MoveTag(tc), RecolorTag(tc),
            // DeleteTag(tc), AttachBookTag(b1, tp), DetachBookTag(b1, tp), transient CreateTag(t_sub_tmp, Some(tp))
            make_outbox_meta(11, 11, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateTag { tag_id: tp, name: tname("ParentT"), parent_id: None, color: tcolor("#111111"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(12, 12, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(11)],
                LibraryCommand::MoveTag { tag_id: tp, parent_id: None }),
            make_outbox_meta(13, 13, OutboxStatus::Queued { ever_sent: false }, hlc(300, 0, 1), 300, vec![cmd_id(11)],
                LibraryCommand::DeleteTag { tag_id: tp }),
            make_outbox_meta(14, 14, OutboxStatus::Queued { ever_sent: false }, hlc(150, 0, 1), 150, vec![],
                LibraryCommand::CreateTag { tag_id: tc, name: tname("ChildT"), parent_id: None, color: tcolor("#222222"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(15, 15, OutboxStatus::Queued { ever_sent: false }, hlc(250, 0, 1), 250, vec![cmd_id(14)],
                LibraryCommand::MoveTag { tag_id: tc, parent_id: None }),
            make_outbox_meta(16, 16, OutboxStatus::Queued { ever_sent: false }, hlc(260, 0, 1), 260, vec![cmd_id(14)],
                LibraryCommand::RecolorTag { tag_id: tc, color: tcolor("#333333") }),
            make_outbox_meta(17, 17, OutboxStatus::Queued { ever_sent: false }, hlc(400, 0, 1), 400, vec![cmd_id(11)],
                LibraryCommand::AttachBookTag { book_id: b1, tag_id: tp, value: None }),
            make_outbox_meta(18, 18, OutboxStatus::Queued { ever_sent: false }, hlc(450, 0, 1), 450, vec![cmd_id(11)],
                LibraryCommand::DetachBookTag { book_id: b1, tag_id: tp }),
            make_outbox_meta(19, 19, OutboxStatus::Queued { ever_sent: false }, hlc(460, 0, 1), 460, vec![cmd_id(11)],
                LibraryCommand::CreateTag { tag_id: t_sub_tmp, name: tname("TmpSub"), parent_id: Some(tp), color: tcolor("#444444"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(20, 20, OutboxStatus::Queued { ever_sent: false }, hlc(270, 0, 1), 270, vec![cmd_id(14)],
                LibraryCommand::DeleteTag { tag_id: tc }),
        ],
        vec![],
    );
    let ctx = DepExtractionContext::default();

    // CreateGroup(g_new, Some(gp)) / RenameGroup(gc) / ArchiveGroup(gc) / DeleteGroup(gc)
    let cg = dag.extract_dependencies_for(cmd_id(40), &LibraryCommand::CreateGroup { group_id: g_new, name: gname("Fresh"), parent_id: Some(gp) }, ts(50), &ctx);
    assert_eq!(cg.hard_precondition_ids, vec![cmd_id(1)]);
    assert!(has_edge(&cg.edges, 2, 40, DepKind::OrderingBarrier) && has_edge(&cg.edges, 3, 40, DepKind::OrderingBarrier));

    let rg = dag.extract_dependencies_for(cmd_id(41), &LibraryCommand::RenameGroup { group_id: gc, name: gname("Renamed") }, ts(50), &ctx);
    assert_eq!(rg.hard_precondition_ids, vec![cmd_id(4)]);
    assert!(has_edge(&rg.edges, 7, 41, DepKind::OrderingBarrier), "RenameGroup(gc) must mount prior DeleteGroup(gc) OrderingBarrier");
    assert!(!rg.hard_precondition_ids.contains(&cmd_id(7)));
    assert!(rg.edges.iter().all(|e| e.parent_cmd_id != cmd_id(6)), "RenameGroup must not mount ArchiveGroup");

    let ag = dag.extract_dependencies_for(cmd_id(42), &LibraryCommand::ArchiveGroup { group_id: gc, archived: false }, ts(50), &ctx);
    assert_eq!(ag.hard_precondition_ids, vec![cmd_id(4)]);
    assert!(has_edge(&ag.edges, 7, 42, DepKind::OrderingBarrier), "ArchiveGroup(gc) must mount prior DeleteGroup(gc) OrderingBarrier");
    assert!(!ag.hard_precondition_ids.contains(&cmd_id(7)));

    // MoveGroup(gc, Some(gp)): BOTH gc and gp HardPrecondition + OrderingBarrier (including own DeleteGroup(gc))!
    let mg = dag.extract_dependencies_for(cmd_id(43), &LibraryCommand::MoveGroup { group_id: gc, parent_id: Some(gp) }, ts(50), &ctx);
    assert!(mg.hard_precondition_ids.contains(&cmd_id(4)) && mg.hard_precondition_ids.contains(&cmd_id(1)));
    assert!(has_edge(&mg.edges, 5, 43, DepKind::OrderingBarrier), "MoveGroup mounts prior MoveGroup(gc)");
    assert!(has_edge(&mg.edges, 7, 43, DepKind::OrderingBarrier), "MoveGroup mounts prior DeleteGroup(gc)");
    assert!(!mg.hard_precondition_ids.contains(&cmd_id(7)));
    assert!(has_edge(&mg.edges, 2, 43, DepKind::OrderingBarrier), "MoveGroup mounts MoveGroup(gp)");
    assert!(has_edge(&mg.edges, 3, 43, DepKind::OrderingBarrier), "MoveGroup mounts DeleteGroup(gp)");
    assert!(mg.edges.iter().all(|e| e.parent_cmd_id != cmd_id(6)), "MoveGroup must not mount orthogonal ArchiveGroup(gc)");

    // Subsequent DeleteGroup(gc): Hard -> CreateGroup(gc); Ordering -> MoveGroup(gc), prior DeleteGroup(gc)!
    let dg = dag.extract_dependencies_for(cmd_id(49), &LibraryCommand::DeleteGroup { group_id: gc }, ts(50), &ctx);
    assert_eq!(dg.hard_precondition_ids, vec![cmd_id(4)]);
    assert!(has_edge(&dg.edges, 5, 49, DepKind::OrderingBarrier), "DeleteGroup(gc) mounts prior MoveGroup(gc)");
    assert!(has_edge(&dg.edges, 7, 49, DepKind::OrderingBarrier), "DeleteGroup(gc) mounts prior DeleteGroup(gc)");
    assert!(!dg.hard_precondition_ids.contains(&cmd_id(5)) && !dg.hard_precondition_ids.contains(&cmd_id(7)));

    // Symmetric Tag commands: CreateTag, RenameTag, RecolorTag, MoveTag (including own prior DeleteTag(tc) OrderingBarrier).
    let ct = dag.extract_dependencies_for(cmd_id(44), &LibraryCommand::CreateTag { tag_id: t_new, name: tname("FreshT"), parent_id: Some(tp), color: tcolor("#555555"), value_rule: TagValueRule::FlagOnly }, ts(50), &ctx);
    assert_eq!(ct.hard_precondition_ids, vec![cmd_id(11)]);
    assert!(has_edge(&ct.edges, 12, 44, DepKind::OrderingBarrier) && has_edge(&ct.edges, 13, 44, DepKind::OrderingBarrier));

    let rt = dag.extract_dependencies_for(cmd_id(45), &LibraryCommand::RenameTag { tag_id: tc, name: tname("RenamedT") }, ts(50), &ctx);
    assert_eq!(rt.hard_precondition_ids, vec![cmd_id(14)]);
    assert!(has_edge(&rt.edges, 20, 45, DepKind::OrderingBarrier), "RenameTag(tc) must mount prior DeleteTag(tc) OrderingBarrier");
    assert!(!rt.hard_precondition_ids.contains(&cmd_id(20)));
    assert!(rt.edges.iter().all(|e| e.parent_cmd_id != cmd_id(16)), "RenameTag must not mount RecolorTag");

    let rc = dag.extract_dependencies_for(cmd_id(46), &LibraryCommand::RecolorTag { tag_id: tc, color: tcolor("#666666") }, ts(50), &ctx);
    assert_eq!(rc.hard_precondition_ids, vec![cmd_id(14)]);
    assert!(has_edge(&rc.edges, 20, 46, DepKind::OrderingBarrier), "RecolorTag(tc) must mount prior DeleteTag(tc) OrderingBarrier");
    assert!(!rc.hard_precondition_ids.contains(&cmd_id(20)));

    let mt = dag.extract_dependencies_for(cmd_id(47), &LibraryCommand::MoveTag { tag_id: tc, parent_id: Some(tp) }, ts(50), &ctx);
    assert!(mt.hard_precondition_ids.contains(&cmd_id(14)) && mt.hard_precondition_ids.contains(&cmd_id(11)));
    assert!(has_edge(&mt.edges, 15, 47, DepKind::OrderingBarrier));
    assert!(has_edge(&mt.edges, 20, 47, DepKind::OrderingBarrier), "MoveTag(tc) must mount prior DeleteTag(tc) OrderingBarrier");
    assert!(!mt.hard_precondition_ids.contains(&cmd_id(20)));
    assert!(has_edge(&mt.edges, 12, 47, DepKind::OrderingBarrier));
    assert!(has_edge(&mt.edges, 13, 47, DepKind::OrderingBarrier));
    assert!(mt.edges.iter().all(|e| e.parent_cmd_id != cmd_id(16)), "MoveTag must not mount RecolorTag");

    // DeleteTag(tp) complete dual-edge whitelist:
    // - HardPrecondition -> CreateTag(tp) [11] + same_tx_fanout [15]
    // - OrderingBarrier  -> MoveTag(tp) [12], prior DeleteTag(tp) [13], ALL AttachBookTag(_, tp) [17] & DetachBookTag(_, tp) [18],
    //                       and non-base transient CreateTag(t_sub_tmp, Some(tp)) [19]!
    let del_tag_ctx = DepExtractionContext {
        same_tx_fanout_cmd_ids: vec![cmd_id(15)],
        ..Default::default()
    };
    let dt = dag.extract_dependencies_for(cmd_id(48), &LibraryCommand::DeleteTag { tag_id: tp }, ts(50), &del_tag_ctx);
    assert!(dt.hard_precondition_ids.contains(&cmd_id(11)) && dt.hard_precondition_ids.contains(&cmd_id(15)));
    assert!(!dt.hard_precondition_ids.contains(&cmd_id(17)) && !dt.hard_precondition_ids.contains(&cmd_id(18)));
    for ob_parent in [12u128, 13, 17, 18, 19] {
        assert!(has_edge(&dt.edges, ob_parent, 48, DepKind::OrderingBarrier), "DeleteTag must mount OrderingBarrier on cmd {ob_parent}");
    }
    assert_eq!(dt.occurred_at_floor, ts(250), "occurred_at_floor follows HardPrecondition (250), ignoring OrderingBarrier (460)");
}

#[test]
fn canonical_stem_ordering_barrier_covers_entering_and_vacating_across_all_three_domains() {
    let (gp, g1, g2, g3, g4) = (group_id(50), group_id(51), group_id(52), group_id(53), group_id(54));
    let (tp, t1, t2, t3, t4) = (tag_id(50), tag_id(51), tag_id(52), tag_id(53), tag_id(54));
    let (b1, b2) = (book_id(51), book_id(52));

    let dag = FlatCausalDag::from_persisted(
        [
            // Book domain: B1 created as "Dune" under gp [1], then vacated via SetBookTitle -> "Solaris" [2].
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                add_book_cmd(51, 1, "Dune", Some(gp))),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(1)],
                LibraryCommand::SetBookTitle { book_id: b1, title: title("Solaris") }),
            // Group domain: G1 created as "Shelf" under gp [3], vacated via MoveGroup -> None [4];
            // G3 unrelated "Other" under gp [5]; G4 "Shelf (1)" at root [9] ready to MoveGroup -> Some(gp).
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateGroup { group_id: g1, name: gname("Shelf"), parent_id: Some(gp) }),
            make_outbox_meta(4, 4, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(3)],
                LibraryCommand::MoveGroup { group_id: g1, parent_id: None }),
            make_outbox_meta(5, 5, OutboxStatus::Queued { ever_sent: false }, hlc(150, 0, 1), 150, vec![],
                LibraryCommand::CreateGroup { group_id: g3, name: gname("Other"), parent_id: Some(gp) }),
            make_outbox_meta(9, 9, OutboxStatus::Queued { ever_sent: false }, hlc(160, 0, 1), 160, vec![],
                LibraryCommand::CreateGroup { group_id: g4, name: gname("Shelf (1)"), parent_id: None }),
            // Tag domain: T1 created as "Topic" under tp [6], vacated via RenameTag -> "Archive" [7];
            // T3 unrelated "Misc" under tp [8]; T4 "Topic (2)" at root [10] ready to MoveTag -> Some(tp).
            make_outbox_meta(6, 6, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateTag { tag_id: t1, name: tname("Topic"), parent_id: Some(tp), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(7, 7, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(6)],
                LibraryCommand::RenameTag { tag_id: t1, name: tname("Archive") }),
            make_outbox_meta(8, 8, OutboxStatus::Queued { ever_sent: false }, hlc(150, 0, 1), 150, vec![],
                LibraryCommand::CreateTag { tag_id: t3, name: tname("Misc"), parent_id: Some(tp), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(10, 10, OutboxStatus::Queued { ever_sent: false }, hlc(160, 0, 1), 160, vec![],
                LibraryCommand::CreateTag { tag_id: t4, name: tname("Topic (2)"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
        ],
        vec![],
    );
    let ctx = DepExtractionContext::default();

    // Book entering vacated slot (Some(gp), "Dune") via AddBook("Dune (1)") must mount OrderingBarrier on BOTH [1] and vacating [2].
    let b_enter = dag.extract_dependencies_for(cmd_id(60), &add_book_cmd(52, 2, "Dune (1)", Some(gp)), ts(300), &ctx);
    assert!(has_edge(&b_enter.edges, 1, 60, DepKind::OrderingBarrier));
    assert!(has_edge(&b_enter.edges, 2, 60, DepKind::OrderingBarrier), "vacating SetBookTitle must mount OrderingBarrier");
    let _ = b2;

    // Group entering vacated slot (Some(gp), "Shelf") via CreateGroup, RenameGroup, AND MoveGroup.
    let g_create = dag.extract_dependencies_for(cmd_id(61), &LibraryCommand::CreateGroup { group_id: g2, name: gname("Shelf"), parent_id: Some(gp) }, ts(300), &ctx);
    assert!(has_edge(&g_create.edges, 3, 61, DepKind::OrderingBarrier));
    assert!(has_edge(&g_create.edges, 4, 61, DepKind::OrderingBarrier), "vacating MoveGroup must mount OrderingBarrier");
    assert!(g_create.edges.iter().all(|e| e.parent_cmd_id != cmd_id(5)));

    let g_rename = dag.extract_dependencies_for(cmd_id(62), &LibraryCommand::RenameGroup { group_id: g3, name: gname("Shelf (2)") }, ts(300), &ctx);
    assert!(has_edge(&g_rename.edges, 3, 62, DepKind::OrderingBarrier) && has_edge(&g_rename.edges, 4, 62, DepKind::OrderingBarrier));

    let g_move = dag.extract_dependencies_for(cmd_id(65), &LibraryCommand::MoveGroup { group_id: g4, parent_id: Some(gp) }, ts(300), &ctx);
    assert!(has_edge(&g_move.edges, 3, 65, DepKind::OrderingBarrier) && has_edge(&g_move.edges, 4, 65, DepKind::OrderingBarrier));

    // Tag entering vacated slot (Some(tp), "Topic") via CreateTag, RenameTag, AND MoveTag.
    let t_create = dag.extract_dependencies_for(cmd_id(63), &LibraryCommand::CreateTag { tag_id: t2, name: tname("Topic (1)"), parent_id: Some(tp), color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly }, ts(300), &ctx);
    assert!(has_edge(&t_create.edges, 6, 63, DepKind::OrderingBarrier));
    assert!(has_edge(&t_create.edges, 7, 63, DepKind::OrderingBarrier), "vacating RenameTag must mount OrderingBarrier");
    assert!(t_create.edges.iter().all(|e| e.parent_cmd_id != cmd_id(8)));

    let t_rename = dag.extract_dependencies_for(cmd_id(64), &LibraryCommand::RenameTag { tag_id: t3, name: tname("Topic") }, ts(300), &ctx);
    assert!(has_edge(&t_rename.edges, 6, 64, DepKind::OrderingBarrier) && has_edge(&t_rename.edges, 7, 64, DepKind::OrderingBarrier));

    let t_move = dag.extract_dependencies_for(cmd_id(66), &LibraryCommand::MoveTag { tag_id: t4, parent_id: Some(tp) }, ts(300), &ctx);
    assert!(has_edge(&t_move.edges, 6, 66, DepKind::OrderingBarrier) && has_edge(&t_move.edges, 7, 66, DepKind::OrderingBarrier));
}
