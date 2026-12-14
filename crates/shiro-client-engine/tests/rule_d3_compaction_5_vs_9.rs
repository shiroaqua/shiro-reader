#![cfg(test)]
mod common;

use std::collections::{BTreeMap, HashMap};
use common::{
    add_book_cmd, batch_id, bm_label, book_id, bookmark_id, cmd_id, epub_hl_loc, gname, group_id,
    hlc, make_outbox_meta, pdf_bm_loc, quote, span_id, subtitle, tag_id, tcolor, title, tname, ts,
    tval, yellow_appearance,
};
use shiro_client_engine::{
    FlatCausalDag, InMemoryTopologyView, OutboxEdge,
    dag::{
        CompactionDecision, CompactionLeafClass, classify_compaction_trigger,
        evaluate_unsent_compaction,
    },
};
use shiro_domain::{BookPublisher, TagValueRule};
use shiro_protocol::{BookMetadataFieldPatch, DepKind, LibraryCommand, OutboxStatus};

#[test]
fn classify_compaction_trigger_separates_exact_5_pure_vs_9_structural_classes() {
    let dag = FlatCausalDag::default();
    let (b1, g1, g2, t1, t2) = (book_id(1), group_id(1), group_id(2), tag_id(1), tag_id(2));
    let (bm1, sp1) = (bookmark_id(1), span_id(1));

    // Exact 5 PureSingleEntityNonStructural leaf classes (Rule D-3(3)(a)①)
    let five_pure = [
        LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("S"))) },
        LibraryCommand::ArchiveBook { book_id: b1, archived: true },
        LibraryCommand::RecolorTag { tag_id: t1, color: tcolor("#112233") },
        LibraryCommand::UpdateBookmarkLabel { book_id: b1, bookmark_id: bm1, label: Some(bm_label("L")) },
        LibraryCommand::RestyleBookSpan { book_id: b1, span_id: sp1, appearance: yellow_appearance() },
    ];
    for cmd in &five_pure {
        assert_eq!(
            classify_compaction_trigger(&dag, cmd),
            Some(CompactionLeafClass::PureSingleEntityNonStructural),
            "expected 5-class pure leaf for {cmd:?}"
        );
    }

    // Exact 9 StructuralOrNamespaceLeaf classes (Rule D-3(3)(a)②)
    let nine_structural = [
        LibraryCommand::SetBookTitle { book_id: b1, title: title("T") },
        LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) },
        LibraryCommand::RenameGroup { group_id: g1, name: gname("G") },
        LibraryCommand::ArchiveGroup { group_id: g1, archived: true },
        LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g2) },
        LibraryCommand::RenameTag { tag_id: t1, name: tname("TN") },
        LibraryCommand::MoveTag { tag_id: t1, parent_id: Some(t2) },
        LibraryCommand::AttachBookTag { book_id: b1, tag_id: t1, value: Some(tval("v")) },
        LibraryCommand::DetachBookTag { book_id: b1, tag_id: t1 },
    ];
    for cmd in &nine_structural {
        assert_eq!(
            classify_compaction_trigger(&dag, cmd),
            Some(CompactionLeafClass::StructuralOrNamespaceLeaf),
            "expected 9-class structural leaf for {cmd:?}"
        );
    }

    // Pure create commands are NEVER compaction triggers (None).
    for create_cmd in [
        add_book_cmd(1, 1, "B", None),
        LibraryCommand::CreateGroup { group_id: g1, name: gname("G"), parent_id: None },
        LibraryCommand::CreateTag { tag_id: t1, name: tname("T"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly },
        LibraryCommand::AddBookmark { bookmark_id: bm1, book_id: b1, locator: pdf_bm_loc(1), progression: None, label: None },
        LibraryCommand::AddBookSpan { span_id: sp1, book_id: b1, locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"), progression: None, quote: quote("Q"), appearance: yellow_appearance() },
    ] {
        assert_eq!(classify_compaction_trigger(&dag, &create_cmd), None, "pure create must return None");
    }

    // With unsent creates in the DAG: SetBookTitle/MoveBook -> UnsentAddBookAbsorption;
    // all 5 Delete* commands -> CreateThenDeleteCancellation.
    let dag_with_creates = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![], add_book_cmd(1, 1, "B", None)),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(101, 0, 1), 101, vec![],
                LibraryCommand::CreateGroup { group_id: g1, name: gname("G"), parent_id: None }),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(102, 0, 1), 102, vec![],
                LibraryCommand::CreateTag { tag_id: t1, name: tname("T"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            make_outbox_meta(4, 4, OutboxStatus::Queued { ever_sent: false }, hlc(103, 0, 1), 103, vec![cmd_id(1)],
                LibraryCommand::AddBookmark { bookmark_id: bm1, book_id: b1, locator: pdf_bm_loc(1), progression: None, label: None }),
            make_outbox_meta(5, 5, OutboxStatus::Queued { ever_sent: false }, hlc(104, 0, 1), 104, vec![cmd_id(1)],
                LibraryCommand::AddBookSpan { span_id: sp1, book_id: b1, locator: epub_hl_loc("ch1.xhtml", "/6/2,/1:0,/1:4"), progression: None, quote: quote("Q"), appearance: yellow_appearance() }),
        ],
        [],
    );
    for absorb_cmd in [
        LibraryCommand::SetBookTitle { book_id: b1, title: title("T2") },
        LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) },
    ] {
        assert_eq!(
            classify_compaction_trigger(&dag_with_creates, &absorb_cmd),
            Some(CompactionLeafClass::UnsentAddBookAbsorption)
        );
    }
    for cancel_cmd in [
        LibraryCommand::DeleteBook { book_id: b1 },
        LibraryCommand::DeleteGroup { group_id: g1 },
        LibraryCommand::DeleteTag { tag_id: t1 },
        LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm1 },
        LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp1 },
    ] {
        assert_eq!(
            classify_compaction_trigger(&dag_with_creates, &cancel_cmd),
            Some(CompactionLeafClass::CreateThenDeleteCancellation),
            "expected CreateThenDeleteCancellation for {cancel_cmd:?}"
        );
    }
}

#[test]
fn entity_attr_key_granularity_never_swallows_distinct_metadata_tags_or_annotations() {
    let b1 = book_id(50);
    let (t1, t2) = (tag_id(50), tag_id(51));
    let (bm1, bm2, sp1, sp2) = (bookmark_id(50), bookmark_id(51), span_id(50), span_id(51));
    let topo = InMemoryTopologyView {
        book_directory: BTreeMap::from([(b1, (None, title("Granular")))]),
        books_by_tag: HashMap::new(),
    };
    let pub_v = BookPublisher::parse("Chilton".into()).unwrap();

    // 1) Same book, different metadata fields: Subtitle vs Publisher MUST NOT merge;
    //    a second Subtitle drops ONLY the earlier Subtitle while preserving Publisher.
    let dag_meta = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("S1"))) }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![],
                LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Publisher(Some(pub_v.clone())) }),
        ],
        [],
    );
    // Submitting Publisher against Subtitle-only DAG must NOT drop Subtitle.
    let dag_sub_only = FlatCausalDag::from_persisted(
        [make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
            LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("S1"))) })],
        [],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_sub_only, cmd_id(2), &LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Publisher(Some(pub_v)) }, ts(200), &topo),
        CompactionDecision::FallbackToAppend
    );
    match evaluate_unsent_compaction(&dag_meta, cmd_id(3), &LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("S2"))) }, ts(300), &topo) {
        CompactionDecision::ApplyCompaction(plan) => {
            assert_eq!(plan.class, CompactionLeafClass::PureSingleEntityNonStructural);
            assert_eq!(plan.dropped_cmd_ids, vec![cmd_id(1)], "must drop ONLY Subtitle cmd 1, keeping Publisher cmd 2");
        }
        CompactionDecision::FallbackToAppend => panic!("same (Book, Subtitle) attr key must compact"),
    }

    // 2) Same book, different BookmarkId / SpanId / TagId MUST NOT swallow sibling keys!
    let dag_siblings = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(10, 10, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::UpdateBookmarkLabel { book_id: b1, bookmark_id: bm1, label: Some(bm_label("A")) }),
            make_outbox_meta(11, 11, OutboxStatus::Queued { ever_sent: false }, hlc(110, 0, 1), 110, vec![],
                LibraryCommand::RestyleBookSpan { book_id: b1, span_id: sp1, appearance: yellow_appearance() }),
            make_outbox_meta(12, 12, OutboxStatus::Queued { ever_sent: false }, hlc(120, 0, 1), 120, vec![],
                LibraryCommand::AttachBookTag { book_id: b1, tag_id: t1, value: None }),
        ],
        [],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_siblings, cmd_id(20), &LibraryCommand::UpdateBookmarkLabel { book_id: b1, bookmark_id: bm2, label: Some(bm_label("B")) }, ts(200), &topo),
        CompactionDecision::FallbackToAppend
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_siblings, cmd_id(21), &LibraryCommand::RestyleBookSpan { book_id: b1, span_id: sp2, appearance: yellow_appearance() }, ts(210), &topo),
        CompactionDecision::FallbackToAppend
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_siblings, cmd_id(22), &LibraryCommand::AttachBookTag { book_id: b1, tag_id: t2, value: None }, ts(220), &topo),
        CompactionDecision::FallbackToAppend
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_siblings, cmd_id(23), &LibraryCommand::DetachBookTag { book_id: b1, tag_id: t2 }, ts(230), &topo),
        CompactionDecision::FallbackToAppend
    );
}

#[test]
fn ever_sent_or_inflight_and_outgoing_dep_guards_forbid_unsent_compaction() {
    let b1 = book_id(10);
    let topo = InMemoryTopologyView {
        book_directory: BTreeMap::from([(b1, (None, title("Orig")))]),
        books_by_tag: HashMap::new(),
    };
    let trigger = LibraryCommand::SetBookMetadata {
        book_id: b1,
        patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("NewSub"))),
    };

    // 1) InFlight (ever_sent == true) -> MUST FallbackToAppend (Rule D-3(1) & Rule G-6(1))
    let dag_inflight = FlatCausalDag::from_persisted(
        [make_outbox_meta(
            1, 1, OutboxStatus::InFlight { push_batch_id: batch_id(1) }, hlc(100, 0, 1), 100, vec![],
            LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("OldSub"))) },
        )],
        [],
    );
    assert_eq!(evaluate_unsent_compaction(&dag_inflight, cmd_id(2), &trigger, ts(200), &topo), CompactionDecision::FallbackToAppend);

    // 2) Queued but ever_sent == true (e.g. re-queued after reconnect) -> MUST FallbackToAppend
    let dag_ever_sent = FlatCausalDag::from_persisted(
        [make_outbox_meta(
            1, 1, OutboxStatus::Queued { ever_sent: true }, hlc(100, 0, 1), 100, vec![],
            LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("OldSub"))) },
        )],
        [],
    );
    assert_eq!(evaluate_unsent_compaction(&dag_ever_sent, cmd_id(2), &trigger, ts(200), &topo), CompactionDecision::FallbackToAppend);

    // 3) Outgoing OrderingBarrier from candidate `d` to external node -> MUST FallbackToAppend (Rule D-3(1)②)
    let dag_out_dep = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::SetBookTitle { book_id: b1, title: title("Dune") }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![],
                LibraryCommand::SetBookTitle { book_id: book_id(11), title: title("Dune (1)") }),
        ],
        [OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::OrderingBarrier }],
    );
    assert_eq!(
        evaluate_unsent_compaction(
            &dag_out_dep, cmd_id(3), &LibraryCommand::SetBookTitle { book_id: b1, title: title("Dune2") }, ts(300), &topo
        ),
        CompactionDecision::FallbackToAppend
    );
}

#[test]
fn inflight_prefix_safety_guard_and_5_vs_9_q_replay_suffix_guard_divergence() {
    let b1 = book_id(20);
    let g1 = group_id(20);
    let topo = InMemoryTopologyView {
        book_directory: BTreeMap::from([(b1, (Some(g1), title("Alpha")))]),
        books_by_tag: HashMap::new(),
    };

    // A) Rule D-3(2) In-Flight Prefix Safety Guard:
    //    `d` (seq 1, unsent ArchiveBook) precedes `e` (seq 2, ever_sent=true SetBookMetadata on same BookSlice(b1)).
    //    Because `e in Q_replay` has `e.ever_sent == true && e.local_seq > d.local_seq`, even 5-class MUST FallbackToAppend!
    let dag_prefix_violation = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::ArchiveBook { book_id: b1, archived: true }),
            make_outbox_meta(2, 2, OutboxStatus::InFlight { push_batch_id: batch_id(1) }, hlc(200, 0, 1), 200, vec![],
                LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("Sent"))) }),
        ],
        [],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_prefix_violation, cmd_id(3), &LibraryCommand::ArchiveBook { book_id: b1, archived: false }, ts(300), &topo),
        CompactionDecision::FallbackToAppend
    );

    // B) 5-class EXEMPT from extra unsent `Q_replay` suffix guard:
    //    `d` (seq 1, unsent ArchiveBook) precedes unsent `q` (seq 2, ever_sent=false SetBookMetadata on same BookSlice(b1)).
    //    No ever_sent after `d` and no outgoing dep -> 5-class MUST compact!
    let dag_5_ok = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 500, vec![],
                LibraryCommand::ArchiveBook { book_id: b1, archived: true }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![],
                LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("Unsent"))) }),
        ],
        [],
    );
    match evaluate_unsent_compaction(&dag_5_ok, cmd_id(3), &LibraryCommand::ArchiveBook { book_id: b1, archived: false }, ts(300), &topo) {
        CompactionDecision::ApplyCompaction(plan) => {
            assert_eq!(plan.class, CompactionLeafClass::PureSingleEntityNonStructural);
            assert_eq!(plan.dropped_cmd_ids, vec![cmd_id(1)]);
            let repl = plan.replacement.expect("leaf compaction emits replacement envelope");
            assert_eq!(repl.occurred_at, ts(500), "occurred_at preserves max(local_now, dropped.occurred_at)");
        }
        CompactionDecision::FallbackToAppend => panic!("5-class leaf must compact across unsent Q_replay sibling"),
    }

    // C) 9-class ENFORCES extra unsent `Q_replay` suffix guard:
    //    `d` (seq 1, unsent SetBookTitle) precedes unsent `q` (seq 2, ever_sent=false RenameGroup on same GroupTree slice).
    //    Because `q in Q_replay \ {c_new}` has `q.local_seq > d.local_seq`, 9-class MUST FallbackToAppend!
    let dag_9_blocked = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::SetBookTitle { book_id: b1, title: title("Beta") }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![],
                LibraryCommand::RenameGroup { group_id: g1, name: gname("Renamed") }),
        ],
        [],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_9_blocked, cmd_id(3), &LibraryCommand::SetBookTitle { book_id: b1, title: title("Gamma") }, ts(300), &topo),
        CompactionDecision::FallbackToAppend
    );

    // D) 9-class SUCCEEDS when no `q in Q_replay \ {c_new}` follows `d` (including AttachBookTag -> DetachBookTag shared key!).
    let t1 = tag_id(20);
    let dag_9_ok = FlatCausalDag::from_persisted(
        [make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
            LibraryCommand::AttachBookTag { book_id: b1, tag_id: t1, value: Some(tval("v1")) })],
        [],
    );
    match evaluate_unsent_compaction(&dag_9_ok, cmd_id(2), &LibraryCommand::DetachBookTag { book_id: b1, tag_id: t1 }, ts(200), &topo) {
        CompactionDecision::ApplyCompaction(plan) => {
            assert_eq!(plan.class, CompactionLeafClass::StructuralOrNamespaceLeaf);
            assert_eq!(plan.dropped_cmd_ids, vec![cmd_id(1)]);
        }
        CompactionDecision::FallbackToAppend => panic!("unblocked 9-class shared BookTag key must compact"),
    }
}
