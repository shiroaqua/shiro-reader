#![cfg(test)]
mod common;

use std::collections::{BTreeMap, HashMap};
use common::{
    add_book_cmd, book_id, clock_in, cmd_id, default_cfg, driver_cfg, gname, group_id, hash_b, hlc,
    make_outbox_meta, register_in_memory_cas, subtitle, tag_id, tcolor, title, tname, ts,
};
use shiro_client_engine::{
    BookEvictionReason, ClientEngineError, FlatCausalDag, InMemoryTopologyView, LocalCasRegistry,
    LocalCasStore, OutboxEdge, WorkspaceHandle,
    dag::{
        CompactionDecision, CompactionLeafClass, evaluate_unsent_compaction,
        submit_local_command, submit_single_tx_fanout,
    },
};
use shiro_domain::{
    BookTitle, BookType, DomainError, GroupName, NonEmptyVec, RESERVED_TEMP_NAME_PREFIX, TagName,
    TagValueRule,
};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{BookMetadataFieldPatch, DepKind, LibraryCommand, OutboxStatus};
use shiro_sync_kernel::{
    DomainSliceSnapshot, HlcDelta, StateTransitionEffect, TagTombstone, Tombstone, TombstoneDelta,
};
use tempfile::tempdir;

#[test]
fn unsent_add_book_absorption_guard_rewrites_payload_and_blocks_on_external_deps_or_sent() {
    let (b1, g1) = (book_id(1), group_id(1));
    let topo = InMemoryTopologyView {
        book_directory: BTreeMap::from([(b1, (None, title("Draft")))]),
        books_by_tag: HashMap::new(),
    };

    // 1a) Legal MoveBook absorption: BlockedOnAsset unsent AddBook(B1, "Draft", None) + CreateGroup(g1) preceding it.
    //     Trigger MoveBook(B1, Some(g1)) MUST fold into AddBook(B1, "Draft", Some(g1)) and recompute HardPrecondition -> CreateGroup(g1)!
    let dag_legal = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateGroup { group_id: g1, name: gname("Target"), parent_id: None }),
            make_outbox_meta(2, 2, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(1)) }, hlc(200, 0, 1), 200, vec![],
                add_book_cmd(1, 1, "Draft", None)),
        ],
        [],
    );
    match evaluate_unsent_compaction(
        &dag_legal, cmd_id(3), &LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) }, ts(300), &topo
    ) {
        CompactionDecision::ApplyCompaction(plan) => {
            assert_eq!(plan.class, CompactionLeafClass::UnsentAddBookAbsorption);
            assert_eq!(plan.dropped_cmd_ids, vec![cmd_id(2)]);
            let repl = plan.replacement.expect("absorbed AddBook replacement");
            assert!(matches!(
                repl.command,
                LibraryCommand::AddBook { book_id: id, group_id: Some(g), .. } if id == b1 && g == g1
            ));
            assert!(plan.recomputed_edges.contains(&OutboxEdge {
                parent_cmd_id: cmd_id(1), child_cmd_id: repl.command_id, dep_kind: DepKind::HardPrecondition
            }));
        }
        CompactionDecision::FallbackToAppend => panic!("unblocked unsent AddBook MoveBook absorption must succeed"),
    }

    // 1b) Legal direct & chained SetBookTitle absorption (Rule D-3(3)(a)②):
    //     Queue has CreateGroup(g1) [cmd 1], sibling AddBook(B2, "Final", Some(g1)) [cmd 2],
    //     BlockedOnAsset AddBook(B1, "Draft", None) [cmd 3], and unsent MoveBook(B1, Some(g1)) [cmd 4].
    //     Triggering SetBookTitle(B1, "Final (1)") MUST drop BOTH cmd 3 & cmd 4, emit
    //     AddBook { title: "Final (1)", group_id: Some(g1) }, and recompute BOTH
    //     HardPrecondition -> CreateGroup(g1) AND canonical-stem OrderingBarrier -> AddBook(B2, "Final", Some(g1))!
    let b2 = book_id(2);
    let topo_chained = InMemoryTopologyView {
        book_directory: BTreeMap::from([(b1, (Some(g1), title("Draft"))), (b2, (Some(g1), title("Final")))]),
        books_by_tag: HashMap::new(),
    };
    let dag_chained = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(100, 0, 1), 100, vec![],
                LibraryCommand::CreateGroup { group_id: g1, name: gname("Target"), parent_id: None }),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(150, 0, 1), 150, vec![cmd_id(1)],
                add_book_cmd(2, 2, "Final", Some(g1))),
            make_outbox_meta(3, 3, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(1)) }, hlc(200, 0, 1), 200, vec![],
                add_book_cmd(1, 1, "Draft", None)),
            make_outbox_meta(4, 4, OutboxStatus::BlockedOnCausal { unmet_parent_count: std::num::NonZeroUsize::new(1).unwrap() }, hlc(250, 0, 1), 250, vec![cmd_id(1), cmd_id(3)],
                LibraryCommand::MoveBook { book_id: b1, group_id: Some(g1) }),
        ],
        [
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(4), dep_kind: DepKind::HardPrecondition },
            OutboxEdge { parent_cmd_id: cmd_id(3), child_cmd_id: cmd_id(4), dep_kind: DepKind::HardPrecondition },
        ],
    );
    match evaluate_unsent_compaction(
        &dag_chained, cmd_id(5), &LibraryCommand::SetBookTitle { book_id: b1, title: title("Final (1)") }, ts(350), &topo_chained
    ) {
        CompactionDecision::ApplyCompaction(plan) => {
            assert_eq!(plan.class, CompactionLeafClass::UnsentAddBookAbsorption);
            assert_eq!(plan.dropped_cmd_ids.len(), 2);
            assert!(plan.dropped_cmd_ids.contains(&cmd_id(3)));
            assert!(plan.dropped_cmd_ids.contains(&cmd_id(4)));
            let repl = plan.replacement.expect("chained AddBook absorption replacement");
            assert!(matches!(
                &repl.command,
                LibraryCommand::AddBook { book_id: id, group_id: Some(g), title: t, .. }
                    if *id == b1 && *g == g1 && t.as_str() == "Final (1)"
            ));
            assert!(plan.recomputed_edges.contains(&OutboxEdge {
                parent_cmd_id: cmd_id(1), child_cmd_id: repl.command_id, dep_kind: DepKind::HardPrecondition
            }));
            assert!(plan.recomputed_edges.contains(&OutboxEdge {
                parent_cmd_id: cmd_id(2), child_cmd_id: repl.command_id, dep_kind: DepKind::OrderingBarrier
            }), "recomputed canonical-stem OrderingBarrier -> sibling Final MUST be mounted");
        }
        CompactionDecision::FallbackToAppend => panic!("unblocked chained unsent AddBook SetBookTitle absorption must succeed"),
    }

    // 2) Illegal absorption & cancellation #1: AddBook already has ever_sent == true -> SetBookTitle AND DeleteBook MUST FallbackToAppend.
    let dag_sent = FlatCausalDag::from_persisted(
        [make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: true }, hlc(200, 0, 1), 200, vec![],
            add_book_cmd(1, 1, "Draft", None))],
        [],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_sent, cmd_id(3), &LibraryCommand::SetBookTitle { book_id: b1, title: title("Final") }, ts(300), &topo),
        CompactionDecision::FallbackToAppend
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_sent, cmd_id(4), &LibraryCommand::DeleteBook { book_id: b1 }, ts(350), &topo),
        CompactionDecision::FallbackToAppend
    );

    // 3) Illegal absorption #2: Intermediate external HardPrecondition child depends on AddBook -> MUST FallbackToAppend.
    let dag_child = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![],
                add_book_cmd(1, 1, "Draft", None)),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(250, 0, 1), 250, vec![cmd_id(2)],
                LibraryCommand::SetBookMetadata { book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("Note"))) }),
        ],
        [OutboxEdge { parent_cmd_id: cmd_id(2), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition }],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_child, cmd_id(4), &LibraryCommand::SetBookTitle { book_id: b1, title: title("Final") }, ts(300), &topo),
        CompactionDecision::FallbackToAppend
    );

    // 4) Illegal absorption #3: Later unsent GroupTree command in Q_replay after AddBook -> MUST FallbackToAppend.
    let dag_suffix_block = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(200, 0, 1), 200, vec![],
                add_book_cmd(1, 1, "Draft", None)),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(250, 0, 1), 250, vec![],
                LibraryCommand::CreateGroup { group_id: g1, name: gname("Later"), parent_id: None }),
        ],
        [],
    );
    assert_eq!(
        evaluate_unsent_compaction(&dag_suffix_block, cmd_id(4), &LibraryCommand::SetBookTitle { book_id: b1, title: title("Final") }, ts(300), &topo),
        CompactionDecision::FallbackToAppend
    );
}

#[tokio::test]
async fn create_then_delete_cancellation_emits_eviction_preserves_cas_and_facade_rejects_invalid_writes() {
    let dir = tempdir().unwrap();
    let cas_store = LocalCasStore::open_or_create(
        dir.path().join("cas"), dir.path().join("staging"), dir.path().join("covers"),
    ).unwrap();
    let mut payload_bytes: &[u8] = b"mock-epub-payload-bytes";
    let token = cas_store.import_payload_fsync(
        BookType::Epub, shiro_domain::FileSize::try_new(payload_bytes.len() as u64).unwrap(), &mut payload_bytes,
    ).unwrap();
    let cas_file_path = cas_store.container_path(token.content_hash());

    let mut ws = WorkspaceHandle::open_local(&dir.path().join("workspaces"), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();
    let b1 = book_id(50);

    // 1) Unsent AddBook + SetBookMetadata followed by DeleteBook -> CreateThenDeleteCancellation:
    //    - Zero commands remain in pending_outbox;
    //    - Emits BookEvictionNotice(UnsentCompacted);
    //    - NEVER physically deletes `.book` from LocalCasStore (Rule G-4(3) & Rule D-3(3)(b))!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 1_000);
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clk, cmd_id(50), LibraryCommand::AddBook {
            book_id: b1, file_hash: token.content_hash(), book_type: token.book_type(),
            file_size: token.payload_size(), page_count: shiro_domain::PageCount::new(10),
            title: title("Ephemeral"), group_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clk, cmd_id(51), LibraryCommand::SetBookMetadata {
            book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("Temp"))),
        }).await.unwrap();
        let del_out = submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 1_500), cmd_id(52),
            LibraryCommand::DeleteBook { book_id: b1 }).await.unwrap();
        assert!(del_out.committed_envelopes.is_empty(), "cancelled DeleteBook must not enqueue");
        assert!(del_out.compacted_cmd_ids.contains(&cmd_id(50)));
        assert!(del_out.compacted_cmd_ids.contains(&cmd_id(51)));
        let notice = del_out.eviction_notice.expect("cancelled book MUST emit BookEvictionNotice");
        assert_eq!(notice.reason, BookEvictionReason::UnsentCompacted);
        assert_eq!(*notice.book_ids.head(), b1);
        assert!(tx.work_write().load_all_outbox_rows().await.unwrap().is_empty());
        tx.commit().await.unwrap();
    }
    assert!(cas_file_path.exists(), "Rule G-4(3): local `.book` container MUST NEVER be deleted");

    // 2) Pre-write facade validation gate (Rule D-2(1) clauses 1-4) with zero side-effect assertions.
    let cas_mem = LocalCasRegistry::new();
    for seed in [60u8, 61, 62, 63] {
        register_in_memory_cas(&cas_mem, BookType::Epub, hash_b(seed), 1024);
    }
    let (g1, g2, g_book_only, g_sub_only, g_sub_child) = (group_id(60), group_id(61), group_id(62), group_id(63), group_id(64));
    let (t1, t2, t3) = (tag_id(60), tag_id(61), tag_id(62));
    let (b_tomb, t_tomb) = (book_id(98), tag_id(98));
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 2_000);
        // Seed tombstones in work_tombstones for clause 1/2 tombstone checks.
        let tomb_eff = StateTransitionEffect {
            slice_delta: None,
            hlc_delta: HlcDelta::default(),
            tombstone_delta: TombstoneDelta {
                upserted: vec![
                    Tombstone::Book { book_id: b_tomb, deleted_hlc: hlc(1_000, 0, 1) },
                    Tombstone::Tag(TagTombstone { tag_id: t_tomb, deleted_hlc: hlc(1_000, 1, 1), last_parent_id: None }),
                ],
                removed_rich_groups: vec![],
            },
        };
        tx.work_write().apply_work_slice_mutation_four_phase(&DomainSliceSnapshot::default(), &tomb_eff, &cfg).await.unwrap();

        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(60), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("Parent"), parent_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(61), LibraryCommand::CreateGroup {
            group_id: g2, name: gname("Child"), parent_id: Some(g1),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(62), LibraryCommand::CreateGroup {
            group_id: g_book_only, name: gname("BookOnly"), parent_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(63), LibraryCommand::CreateGroup {
            group_id: g_sub_only, name: gname("SubOnly"), parent_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(64), LibraryCommand::CreateGroup {
            group_id: g_sub_child, name: gname("Nested"), parent_id: Some(g_sub_only),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(65), LibraryCommand::CreateTag {
            tag_id: t1, name: tname("T1"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(66), LibraryCommand::CreateTag {
            tag_id: t2, name: tname("T2"), parent_id: Some(t1), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(67), LibraryCommand::CreateTag {
            tag_id: t3, name: tname("T3"), parent_id: Some(t2), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(68), add_book_cmd(60, 60, "Owned", Some(g1))).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(69), add_book_cmd(61, 61, "RootBook", None)).await.unwrap();
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(70), add_book_cmd(62, 62, "SoloMember", Some(g_book_only))).await.unwrap();

        let outbox_before = tx.work_write().load_all_outbox_rows().await.unwrap().len();
        let dir_before = tx.work_write().load_work_book_directory().await.unwrap();
        let groups_before = tx.work_write().load_work_group_tree().await.unwrap();
        let tags_before = tx.work_write().load_work_tag_tree().await.unwrap();

        // Clause 1: live ID collision & tombstone ID collision -> EntityAlreadyExists.
        for (cid, cmd) in [
            (80, LibraryCommand::CreateGroup { group_id: g1, name: gname("DupId"), parent_id: None }),
            (81, add_book_cmd(98, 63, "ReviveBook", None)),
            (82, LibraryCommand::CreateTag { tag_id: t_tomb, name: tname("ReviveTag"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
        ] {
            let err = submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(cid), cmd).await.unwrap_err();
            assert_eq!(err.error_code(), ErrorCode::EntityAlreadyExists, "cmd {cid} must reject duplicate/tombstoned ID");
        }

        // Clause 2: nonexistent/tombstoned targets & refs, plus single-book-only & single-subgroup-only DeleteGroup.
        for (cid, cmd, expected_codes) in [
            (83, LibraryCommand::RenameGroup { group_id: group_id(999), name: gname("Ghost") }, &[ErrorCode::EntityNotFound, ErrorCode::GroupNotFound][..]),
            (84, LibraryCommand::SetBookTitle { book_id: b_tomb, title: title("Purged") }, &[ErrorCode::BookPurged, ErrorCode::EntityNotFound][..]),
            (85, LibraryCommand::AttachBookTag { book_id: book_id(60), tag_id: t_tomb, value: None }, &[ErrorCode::TagDeleted, ErrorCode::EntityNotFound][..]),
            (86, LibraryCommand::MoveBook { book_id: book_id(60), group_id: Some(group_id(999)) }, &[ErrorCode::EntityNotFound, ErrorCode::GroupNotFound][..]),
        ] {
            let err = submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(cid), cmd).await.unwrap_err();
            assert!(expected_codes.contains(&err.error_code()), "cmd {cid}: got {:?}", err.error_code());
        }
        for (cid, gid) in [(87, g_book_only), (88, g_sub_only), (89, g1)] {
            assert!(matches!(
                submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(cid), LibraryCommand::DeleteGroup { group_id: gid }).await,
                Err(ClientEngineError::PreWriteRejected { .. })
            ), "non-empty DeleteGroup({gid:?}) must be rejected");
        }

        // Clause 3: Group self-loop, Group cycle, Tag self-loop, Tag 3-level subtree cycle -> CycleDetected.
        for (cid, cmd) in [
            (90, LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g1) }),
            (91, LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g2) }),
            (92, LibraryCommand::MoveTag { tag_id: t1, parent_id: Some(t1) }),
            (93, LibraryCommand::MoveTag { tag_id: t1, parent_id: Some(t3) }),
        ] {
            let err = submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(cid), cmd).await.unwrap_err();
            assert!(matches!(err, ClientEngineError::PreWriteRejected { code: ErrorCode::CycleDetected, .. }), "cmd {cid} must reject cycle");
        }

        // Clause 4: Root & child sibling name conflicts (Book, Group, Tag), TagRuleViolation,
        //           unregistered CAS AssetNotInCas, and RESERVED_TEMP_NAME_PREFIX boundary.
        for (cid, cmd) in [
            (94, add_book_cmd(63, 63, "RootBook", None)),
            (95, add_book_cmd(64, 63, "Owned", Some(g1))),
            (96, LibraryCommand::CreateGroup { group_id: group_id(65), name: gname("Parent"), parent_id: None }),
            (97, LibraryCommand::CreateGroup { group_id: group_id(66), name: gname("Child"), parent_id: Some(g1) }),
            (98, LibraryCommand::CreateTag { tag_id: tag_id(65), name: tname("T1"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
            (99, LibraryCommand::CreateTag { tag_id: tag_id(66), name: tname("T2"), parent_id: Some(t1), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
        ] {
            assert!(matches!(
                submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(cid), cmd).await,
                Err(ClientEngineError::PreWriteRejected { .. })
            ), "sibling name conflict cmd {cid} must be rejected");
        }
        assert!(matches!(
            submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(100), LibraryCommand::AttachBookTag {
                book_id: book_id(60), tag_id: t1, value: Some(common::tval("illegal"))
            }).await,
            Err(ClientEngineError::PreWriteRejected { code: ErrorCode::TagRuleViolation, .. })
        ));
        assert!(matches!(
            submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(101), add_book_cmd(65, 250, "NoCasBlob", None)).await,
            Err(ClientEngineError::PreWriteRejected { code: ErrorCode::AssetNotInCas, .. })
        ));
        let reserved = format!("{RESERVED_TEMP_NAME_PREFIX}illegal");
        for dom_err in [
            BookTitle::parse(reserved.clone()).unwrap_err(),
            GroupName::parse(reserved.clone()).unwrap_err(),
            TagName::parse(reserved).unwrap_err(),
        ] {
            assert_eq!(dom_err, DomainError::ReservedNamePrefix);
            assert_eq!(ClientEngineError::from(dom_err).error_code(), ErrorCode::ReservedNamePrefix);
        }

        // ZERO side effects across all rejections above!
        assert_eq!(tx.work_write().load_all_outbox_rows().await.unwrap().len(), outbox_before);
        assert_eq!(tx.work_write().load_work_book_directory().await.unwrap(), dir_before);
        assert_eq!(tx.work_write().load_work_group_tree().await.unwrap(), groups_before);
        assert_eq!(tx.work_write().load_work_tag_tree().await.unwrap(), tags_before);

        // Self-rename to own current name MUST be permitted (not treated as sibling conflict).
        submit_local_command(&mut tx, &cas_mem, &cfg, clk, cmd_id(102), LibraryCommand::RenameGroup {
            group_id: g1, name: gname("Parent"),
        }).await.unwrap();

        // Single-Tx Fan-out evacuates children then deletes g1 cleanly.
        let fanout = submit_single_tx_fanout(&mut tx, &cas_mem, &cfg, clk, vec![
            (cmd_id(103), LibraryCommand::MoveBook { book_id: book_id(60), group_id: None }),
            (cmd_id(104), LibraryCommand::MoveGroup { group_id: g2, parent_id: None }),
            (cmd_id(105), LibraryCommand::DeleteGroup { group_id: g1 }),
        ]).await.unwrap();
        assert_eq!(fanout.committed_envelopes.len(), 3);
        tx.commit().await.unwrap();
    }
}
