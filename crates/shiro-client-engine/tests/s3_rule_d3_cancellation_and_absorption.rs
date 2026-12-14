#![cfg(test)]

mod common;

use std::collections::{BTreeMap, HashMap};

use common::{
    add_book_cmd, bm_label, book_id, bookmark_id, clock_in, cmd_id, default_cfg, driver_cfg,
    epub_bm_loc, epub_hl_loc, gname, group_id, hash_b, hlc, make_outbox_meta, quote,
    register_in_memory_cas, span_id, tag_id, tcolor, title, tname, ts, yellow_appearance,
};
use shiro_client_engine::{
    BookEvictionReason, FlatCausalDag, InMemoryTopologyView, LocalCasRegistry, OutboxEdge,
    WorkspaceHandle,
    dag::{CompactionDecision, evaluate_unsent_compaction, submit_local_command},
};
use shiro_domain::{BookType, NonEmptyVec, TagValueRule};
use shiro_protocol::{DepKind, LibraryCommand, OutboxStatus};
use tempfile::tempdir;

#[tokio::test]
async fn create_then_delete_cancellation_covers_all_five_entity_classes_zero_trace() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();
    let cas = LocalCasRegistry::new();
    register_in_memory_cas(&cas, BookType::Epub, hash_b(1), 1024);
    register_in_memory_cas(&cas, BookType::Epub, hash_b(2), 1024);

    let (gp, g1, tp, t1, t_keep) = (group_id(1), group_id(2), tag_id(1), tag_id(2), tag_id(3));
    let (b_keep, b_cancel) = (book_id(1), book_id(2));
    let (bm_sib, bm_cancel, sp_sib, sp_cancel) = (bookmark_id(1), bookmark_id(2), span_id(1), span_id(2));

    let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
    let clk = clock_in(1, 1_000);

    // 1) Group(g1): CreateGroup + RenameGroup + ArchiveGroup + MoveGroup -> DeleteGroup cancels all 4 zero-trace.
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(1), LibraryCommand::CreateGroup {
        group_id: gp, name: gname("HolderG"), parent_id: None,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(2), LibraryCommand::CreateGroup {
        group_id: g1, name: gname("TempG"), parent_id: None,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(3), LibraryCommand::RenameGroup {
        group_id: g1, name: gname("TempG2"),
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(4), LibraryCommand::ArchiveGroup {
        group_id: g1, archived: true,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(5), LibraryCommand::MoveGroup {
        group_id: g1, parent_id: Some(gp),
    }).await.unwrap();
    let g_del = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_100), cmd_id(6), LibraryCommand::DeleteGroup {
        group_id: g1,
    }).await.unwrap();
    assert!(g_del.committed_envelopes.is_empty());
    assert!(g_del.eviction_notice.is_none());
    assert!(g_del.compacted_cmd_ids.contains(&cmd_id(2)));
    assert_eq!(tx.work_write().load_all_outbox_rows().await.unwrap().len(), 1, "only gp remains");

    // 2) Tag(t1): CreateTag + RenameTag + RecolorTag + MoveTag -> DeleteTag cancels all 4 zero-trace.
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(10), LibraryCommand::CreateTag {
        tag_id: tp, name: tname("HolderT"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(11), LibraryCommand::CreateTag {
        tag_id: t1, name: tname("TempT"), parent_id: None, color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(12), LibraryCommand::RenameTag {
        tag_id: t1, name: tname("TempT2"),
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(13), LibraryCommand::RecolorTag {
        tag_id: t1, color: tcolor("#445566"),
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(14), LibraryCommand::MoveTag {
        tag_id: t1, parent_id: Some(tp),
    }).await.unwrap();
    let t_del = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_200), cmd_id(15), LibraryCommand::DeleteTag {
        tag_id: t1,
    }).await.unwrap();
    assert!(t_del.committed_envelopes.is_empty());
    assert!(t_del.eviction_notice.is_none());
    assert!(t_del.compacted_cmd_ids.contains(&cmd_id(11)));
    assert_eq!(tx.work_write().load_all_outbox_rows().await.unwrap().len(), 2, "gp and tp remain");

    // 3) Bookmark(b_keep, bm_cancel) & BookSpan(b_keep, sp_cancel): cancel own lifecycle while retaining AddBook(b_keep) & sibling annotations.
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(20), add_book_cmd(1, 1, "Keeper", None)).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(21), LibraryCommand::AddBookmark {
        bookmark_id: bm_sib, book_id: b_keep, locator: epub_bm_loc("ch1.xhtml", "/6/2"), progression: None, label: Some(bm_label("Sib")),
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(22), LibraryCommand::AddBookmark {
        bookmark_id: bm_cancel, book_id: b_keep, locator: epub_bm_loc("ch1.xhtml", "/6/4"), progression: None, label: Some(bm_label("Tmp")),
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(23), LibraryCommand::UpdateBookmarkLabel {
        book_id: b_keep, bookmark_id: bm_cancel, label: Some(bm_label("Tmp2")),
    }).await.unwrap();
    let bm_del = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_300), cmd_id(24), LibraryCommand::DeleteBookmark {
        book_id: b_keep, bookmark_id: bm_cancel,
    }).await.unwrap();
    assert!(bm_del.committed_envelopes.is_empty());
    assert!(bm_del.eviction_notice.is_none());
    assert!(bm_del.compacted_cmd_ids.contains(&cmd_id(22)));
    let rows_after_bm = tx.work_write().load_all_outbox_rows().await.unwrap();
    assert!(rows_after_bm.iter().any(|r| r.command_id == cmd_id(20)) && rows_after_bm.iter().any(|r| r.command_id == cmd_id(21)));
    assert!(!rows_after_bm.iter().any(|r| r.command_id == cmd_id(22) || r.command_id == cmd_id(23)));

    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(25), LibraryCommand::AddBookSpan {
        span_id: sp_sib, book_id: b_keep, locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"),
        progression: None, quote: quote("SibQ"), appearance: yellow_appearance(),
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(26), LibraryCommand::AddBookSpan {
        span_id: sp_cancel, book_id: b_keep, locator: epub_hl_loc("ch1.xhtml", "/6/4,/1:0,/1:4"),
        progression: None, quote: quote("TmpQ"), appearance: yellow_appearance(),
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(27), LibraryCommand::RestyleBookSpan {
        book_id: b_keep, span_id: sp_cancel, appearance: yellow_appearance(),
    }).await.unwrap();
    let sp_del = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_400), cmd_id(28), LibraryCommand::DeleteBookSpan {
        book_id: b_keep, span_id: sp_cancel,
    }).await.unwrap();
    assert!(sp_del.committed_envelopes.is_empty());
    assert!(sp_del.eviction_notice.is_none());
    assert!(sp_del.compacted_cmd_ids.contains(&cmd_id(26)));
    let rows_after_sp = tx.work_write().load_all_outbox_rows().await.unwrap();
    assert!(rows_after_sp.iter().any(|r| r.command_id == cmd_id(25)));
    assert!(!rows_after_sp.iter().any(|r| r.command_id == cmd_id(26) || r.command_id == cmd_id(27)));

    // 4) Full Book(b_cancel) closed subgraph (AddBook + AttachBookTag + AddBookmark + AddBookSpan -> DeleteBook).
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(30), LibraryCommand::CreateTag {
        tag_id: t_keep, name: tname("SharedTag"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(31), add_book_cmd(2, 2, "EphemeralFull", None)).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(32), LibraryCommand::AttachBookTag {
        book_id: b_cancel, tag_id: t_keep, value: None,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(33), LibraryCommand::AddBookmark {
        bookmark_id: bookmark_id(33), book_id: b_cancel, locator: epub_bm_loc("ch1.xhtml", "/6/2"), progression: None, label: None,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(34), LibraryCommand::AddBookSpan {
        span_id: span_id(34), book_id: b_cancel, locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"),
        progression: None, quote: quote("Gone"), appearance: yellow_appearance(),
    }).await.unwrap();
    let b_del = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_500), cmd_id(35), LibraryCommand::DeleteBook {
        book_id: b_cancel,
    }).await.unwrap();
    assert!(b_del.committed_envelopes.is_empty());
    for cid in [31u128, 32, 33, 34] {
        assert!(b_del.compacted_cmd_ids.contains(&cmd_id(cid)), "cmd {cid} must be cancelled inside Book subgraph");
    }
    assert_eq!(b_del.eviction_notice.unwrap().reason, BookEvictionReason::UnsentCompacted);
    let final_rows = tx.work_write().load_all_outbox_rows().await.unwrap();
    assert!(final_rows.iter().any(|r| r.command_id == cmd_id(30)), "CreateTag(t_keep) MUST survive book cancellation");
    assert!(final_rows.iter().all(|r| ![cmd_id(31), cmd_id(32), cmd_id(33), cmd_id(34), cmd_id(35)].contains(&r.command_id)));
    tx.commit().await.unwrap();
}

#[test]
fn cancellation_never_pulls_subgroups_subtags_or_member_books_into_q_cancel() {
    let (g_parent, g_child) = (group_id(40), group_id(41));
    let (t_parent, t_child, b1) = (tag_id(40), tag_id(41), book_id(40));
    let topo = InMemoryTopologyView { book_directory: BTreeMap::new(), books_by_tag: HashMap::new() };

    // 1) CreateGroup(g_parent) -> CreateGroup(g_child, Some(g_parent)) -> MoveGroup(g_child, None):
    //    g_child is NOT in Q_cancel(g_parent) and has HardPrecondition on CreateGroup(g_parent) -> MUST FallbackToAppend!
    let dag_sub_g = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateGroup { group_id: g_parent, name: gname("P"), parent_id: None }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(1)],
                LibraryCommand::CreateGroup { group_id: g_child, name: gname("C"), parent_id: Some(g_parent) }),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(300, 0, 1), 300, vec![cmd_id(2)],
                LibraryCommand::MoveGroup { group_id: g_child, parent_id: None }),
        ],
        [
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(2), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition },
        ],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_sub_g, cmd_id(4), &LibraryCommand::DeleteGroup { group_id: g_parent }, ts(400), &topo),
        CompactionDecision::FallbackToAppend
    );

    // 2) CreateGroup(g_parent) -> AddBook(b1, Some(g_parent)) -> MoveBook(b1, None): MUST FallbackToAppend!
    let dag_book_g = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateGroup { group_id: g_parent, name: gname("P"), parent_id: None }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(1)],
                add_book_cmd(40, 40, "MemberBook", Some(g_parent))),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(300, 0, 1), 300, vec![cmd_id(2)],
                LibraryCommand::MoveBook { book_id: b1, group_id: None }),
        ],
        [
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(2), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition },
        ],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_book_g, cmd_id(4), &LibraryCommand::DeleteGroup { group_id: g_parent }, ts(400), &topo),
        CompactionDecision::FallbackToAppend
    );

    // 3) CreateTag(t_parent) depended on by CreateTag(t_child, Some(t_parent)) or AttachBookTag(b1, t_parent): MUST FallbackToAppend!
    let dag_sub_t = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateTag { tag_id: t_parent, name: tname("TP"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(1)],
                LibraryCommand::CreateTag { tag_id: t_child, name: tname("TC"), parent_id: Some(t_parent), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
        ],
        [OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition }],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_sub_t, cmd_id(3), &LibraryCommand::DeleteTag { tag_id: t_parent }, ts(300), &topo),
        CompactionDecision::FallbackToAppend
    );

    let dag_attach_t = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateTag { tag_id: t_parent, name: tname("TP"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![cmd_id(1)],
                LibraryCommand::AttachBookTag { book_id: b1, tag_id: t_parent, value: None }),
        ],
        [OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition }],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_attach_t, cmd_id(3), &LibraryCommand::DeleteTag { tag_id: t_parent }, ts(300), &topo),
        CompactionDecision::FallbackToAppend
    );
}

#[tokio::test]
async fn tx_level_unsent_add_book_absorption_preserves_asset_status_and_hard_precond_occurred_at_floor() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();
    let cas = LocalCasRegistry::new();
    for seed in [80u8, 81, 82, 83] {
        register_in_memory_cas(&cas, BookType::Epub, hash_b(seed), 1024);
    }
    let (g_hi, b_sib, b_blocked, b_ready, b_wait) = (group_id(80), book_id(80), book_id(81), book_id(82), book_id(83));

    let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();

    // Part A: BlockedOnAsset AddBook(b_blocked) absorbs MoveBook(Some(g_hi)) and SetBookTitle("Halo (1)"):
    // - Status MUST stay BlockedOnAsset;
    // - occurred_at MUST follow HardPrecondition CreateGroup(g_hi) [5_000], NOT OrderingBarrier b_sib [9_000]!
    submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 5_000), cmd_id(1), LibraryCommand::CreateGroup {
        group_id: g_hi, name: gname("HighOcc"), parent_id: None,
    }).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 9_000), cmd_id(2), add_book_cmd(80, 80, "Halo", Some(g_hi))).await.unwrap();
    submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_000), cmd_id(3), add_book_cmd(81, 81, "Draft", None)).await.unwrap();

    // Ensure b_blocked row is BlockedOnAsset before absorption.
    let mut rows = tx.work_write().load_all_outbox_rows().await.unwrap();
    let b1_row = rows.iter_mut().find(|r| r.command_id == cmd_id(3)).unwrap();
    b1_row.status = OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(81)) };
    tx.work_write().upsert_outbox_row(b1_row).await.unwrap();

    let mv_out = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 2_000), cmd_id(4), LibraryCommand::MoveBook {
        book_id: b_blocked, group_id: Some(g_hi),
    }).await.unwrap();
    assert_eq!(mv_out.committed_envelopes.len(), 1);
    assert_eq!(mv_out.committed_envelopes[0].occurred_at, ts(5_000), "must respect HardPrecondition CreateGroup(g_hi) 5000ms floor");
    let rows_mid = tx.work_write().load_all_outbox_rows().await.unwrap();
    let absorbed_mv = rows_mid.iter().find(|r| r.command_id == mv_out.committed_envelopes[0].command_id).unwrap();
    assert_eq!(absorbed_mv.status, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(81)) });

    let ren_out = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 3_000), cmd_id(5), LibraryCommand::SetBookTitle {
        book_id: b_blocked, title: title("Halo (1)"),
    }).await.unwrap();
    assert_eq!(ren_out.committed_envelopes.len(), 1);
    assert_eq!(ren_out.committed_envelopes[0].occurred_at, ts(5_000), "OrderingBarrier b_sib (9000ms) MUST NOT inflate occurred_at");
    let rows_post = tx.work_write().load_all_outbox_rows().await.unwrap();
    let absorbed_ren = rows_post.iter().find(|r| r.command_id == ren_out.committed_envelopes[0].command_id).unwrap();
    assert_eq!(absorbed_ren.status, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(81)) });

    // Part B: Asset-verified (Queued) AddBook(b_ready) absorbs SetBookTitle and stays Queued (NEVER regresses to BlockedOnAsset!);
    //         then absorbs a second SetBookTitle creating an OrderingBarrier on BlockedOnAsset b_wait -> transitions to BlockedOnCausal (NOT BlockedOnAsset!).
    submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_000), cmd_id(10), add_book_cmd(83, 83, "StemWait", None)).await.unwrap();
    let mut rows_w = tx.work_write().load_all_outbox_rows().await.unwrap();
    let bw = rows_w.iter_mut().find(|r| r.command_id == cmd_id(10)).unwrap();
    bw.status = OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(83)) };
    tx.work_write().upsert_outbox_row(bw).await.unwrap();

    submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 1_000), cmd_id(11), add_book_cmd(82, 82, "ReadyDraft", None)).await.unwrap();
    let mut rows_r = tx.work_write().load_all_outbox_rows().await.unwrap();
    let br = rows_r.iter_mut().find(|r| r.command_id == cmd_id(11)).unwrap();
    br.status = OutboxStatus::Queued { ever_sent: false };
    tx.work_write().upsert_outbox_row(br).await.unwrap();

    let ready_out = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 2_000), cmd_id(12), LibraryCommand::SetBookTitle {
        book_id: b_ready, title: title("ReadyClean"),
    }).await.unwrap();
    let rows_r2 = tx.work_write().load_all_outbox_rows().await.unwrap();
    let r2 = rows_r2.iter().find(|r| r.command_id == ready_out.committed_envelopes[0].command_id).unwrap();
    assert_eq!(r2.status, OutboxStatus::Queued { ever_sent: false }, "verified AddBook must stay Queued, never regress to BlockedOnAsset");

    let causal_out = submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 2_500), cmd_id(13), LibraryCommand::SetBookTitle {
        book_id: b_ready, title: title("StemWait (1)"),
    }).await.unwrap();
    let rows_r3 = tx.work_write().load_all_outbox_rows().await.unwrap();
    let r3 = rows_r3.iter().find(|r| r.command_id == causal_out.committed_envelopes[0].command_id).unwrap();
    assert!(matches!(r3.status, OutboxStatus::BlockedOnCausal { .. }), "verified AddBook with blocked OrderingBarrier parent becomes BlockedOnCausal, never BlockedOnAsset");
    let _ = (b_sib, b_wait);
    tx.commit().await.unwrap();
}
