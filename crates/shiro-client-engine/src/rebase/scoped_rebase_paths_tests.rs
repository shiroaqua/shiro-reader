#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, num::NonZeroUsize};
    use shiro_book_container::{
        BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, parse_container_header,
    };
    use shiro_domain::{
        ArchiveState, BookId, BookSnapshot, BookSubtitle, BookTitle, BookType, BookmarkId,
        BookmarkLocator, ChainHash, CommandId, ContentHash, DeviceId, FileSize, GroupId, GroupName,
        GroupSnapshot, PageCount, PdfDestination, TagColor, TagId, TagName, TagSnapshot,
        TagValueRule, Timestamp,
    };
    use shiro_error_catalog::ErrorCode;
    use shiro_protocol::{
        AppliedCommandReceipt, BookMetadataFieldPatch, CommandEnvelope, DepKind,
        HistoricalCasManifestEntry, Hlc, LibraryCommand, NonZeroDuration,
        NonZeroServerSeq, OutboxStatus, SnapshotChunkPayload, TimelineCursor,
    };
    use shiro_sqlite_models::SqliteDriverConfig;
    use shiro_sync_kernel::{
        DomainSliceSnapshot, Footprint, HlcDelta, RichGroupTombstone, SliceMutation, StateSliceId,
        StateTransitionEffect, Tombstone, TombstoneDelta,
    };
    use tempfile::tempdir;
    use uuid::Uuid;

    use crate::{
        BookEvictionReason, InboundServerDelta, LocalCasRegistry, PersistedOutboxRow, RebasePath,
        StagedCheckpointBundle, WorkspaceHandle, default_client_runtime_config,
        dag::{LocalWriteClockInput, submit_local_command},
        db::{
            query_book_detail, query_bookshelf_cards, query_conflict_inbox,
            query_pending_historical_cas,
        },
        execute_local_work_replay,
    };
    use crate::rebase::scoped_rebase::{
        execute_remote_delta_rebase, land_prefix_checkpoint_atomic,
    };

    fn uid(n: u128) -> Uuid { Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n) }
    fn book_id(n: u128) -> BookId { BookId::from_uuid(uid(0x100 + n)) }
    fn group_id(n: u128) -> GroupId { GroupId::from_uuid(uid(0x200 + n)) }
    fn tag_id(n: u128) -> TagId { TagId::from_uuid(uid(0x280 + n)) }
    fn bookmark_id(n: u128) -> BookmarkId { BookmarkId::from_uuid(uid(0x2C0 + n)) }
    fn cmd_id(n: u128) -> CommandId { CommandId::from_uuid(uid(0x300 + n)) }
    fn dev_id(n: u128) -> DeviceId { DeviceId::from_uuid(uid(0x400 + n)) }
    fn hash_b(b: u8) -> ContentHash { ContentHash::from_bytes([b; 32]) }
    fn chain_b(b: u8) -> ChainHash { ChainHash::from_bytes([b; 32]) }
    fn hlc(w: u64, l: u16, n: u128) -> Hlc { Hlc::new(w, l, dev_id(n)) }
    fn ts(ms: i64) -> Timestamp { Timestamp::from_millis(ms) }
    fn title(s: &str) -> BookTitle { BookTitle::parse(s.to_owned()).unwrap() }
    fn gname(s: &str) -> GroupName { GroupName::parse(s.to_owned()).unwrap() }
    fn tname(s: &str) -> TagName { TagName::parse(s.to_owned()).unwrap() }
    fn tcolor(s: &str) -> TagColor { TagColor::parse(s.to_owned()).unwrap() }
    fn fsize(n: u64) -> FileSize { FileSize::try_new(n).unwrap() }
    fn seq(n: u64) -> NonZeroServerSeq { NonZeroServerSeq::try_new(n).unwrap() }
    fn pdf_bm(page: u32) -> BookmarkLocator {
        BookmarkLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } }
    }
    fn clk(now_ms: i64) -> LocalWriteClockInput {
        LocalWriteClockInput { local_device_id: dev_id(1), local_now_ms: ts(now_ms) }
    }

    fn driver_cfg() -> SqliteDriverConfig {
        SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(std::time::Duration::from_millis(2_000)).unwrap(),
            read_pool_max_connections: NonZeroUsize::new(4).unwrap(),
        }
    }

    /// Zero-disk-I/O in-memory CAS registration (no `.book` file exists on disk!).
    fn register_mem_cas(cas: &LocalCasRegistry, b: u8) {
        let size = 1024u64;
        let mut hdr = [0u8; BOOK_CONTAINER_HEADER_LEN];
        hdr[0] = BOOK_CONTAINER_VERSION_V1;
        hdr[1] = BookType::Epub.to_container_byte();
        hdr[2..34].copy_from_slice(hash_b(b).as_bytes());
        hdr[34..42].copy_from_slice(&size.to_be_bytes());
        let verified = parse_container_header(&hdr, size + BOOK_CONTAINER_HEADER_LEN as u64).unwrap();
        cas.register_verified_on_disk(&verified);
    }

    fn add_book_cmd(id: u128, h: u8, name: &str, group: Option<GroupId>) -> LibraryCommand {
        LibraryCommand::AddBook {
            book_id: book_id(id), file_hash: hash_b(h), book_type: BookType::Epub,
            file_size: fsize(1024), page_count: PageCount::new(40), title: title(name), group_id: group,
        }
    }

    #[tokio::test]
    async fn path1_ack_unlock_non_head_reconciled_and_path2_evictions_and_hlc_watermark() {
        let dir = tempdir().unwrap();
        let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
        let cfg = default_client_runtime_config().unwrap();
        let cas = LocalCasRegistry::new();
        for b in 1u8..=5 { register_mem_cas(&cas, b); }

        // 1) Local queues AddBook(B1) [head, BlockedOnAsset] + dependent SetBookMetadata(B1) [BlockedOnCausal]
        //    + independent CreateGroup(G2) [non-head, Queued] + RenameGroup(G2) [dependent on G2].
        let (head_env, g2_env) = {
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            let o1 = submit_local_command(&mut tx, &cas, &cfg, clk(1_000), cmd_id(1), add_book_cmd(1, 1, "LocalHead", None)).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(1_010), cmd_id(2), LibraryCommand::SetBookMetadata {
                book_id: book_id(1), patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("ChildSub".into()).unwrap())),
            }).await.unwrap();
            let o3 = submit_local_command(&mut tx, &cas, &cfg, clk(1_020), cmd_id(3), LibraryCommand::CreateGroup {
                group_id: group_id(2), name: gname("NonHeadG"), parent_id: None,
            }).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(1_030), cmd_id(4), LibraryCommand::RenameGroup {
                group_id: group_id(2), name: gname("NonHeadG2"),
            }).await.unwrap();
            tx.commit().await.unwrap();
            (o1.committed_envelopes.into_iter().next().unwrap(), o3.committed_envelopes.into_iter().next().unwrap())
        };

        // 2) Non-head ack for CreateGroup(G2) [cmd 3] arrives while head cmd 1 is still BlockedOnAsset!
        //    Rule D-5(1): advances base_*, removes cmd 3, unlocks downstream cmd 4, and takes Path ③!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let out = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(1), event_id: g2_env.command_id, chain_hash: chain_b(1), envelope: g2_env.clone(),
            }).await.unwrap();
            assert_eq!(out.path_taken, RebasePath::CollidingScopedReplay);
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            assert!(rows.iter().all(|r| r.command_id != cmd_id(3)), "non-head acked cmd 3 must be removed");
            assert!(rows.iter().any(|r| r.command_id == cmd_id(1)), "unacked head cmd 1 must remain");
            assert_eq!(
                rows.iter().find(|r| r.command_id == cmd_id(4)).unwrap().status,
                OutboxStatus::Queued { ever_sent: false },
                "downstream child cmd 4 must unlock after non-head ack"
            );
            assert!(stx.work_write().load_all_outbox_deps().await.unwrap().iter().all(|d| d.parent_cmd_id != cmd_id(3)));
            stx.commit().await.unwrap();
        }

        // 3) Path ① Exact head ack for cmd 1 -> AckShortCircuit, clears outbox_deps for cmd 1, auto-promotes BlockedOnCausal cmd 2 to Queued!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let out = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(2), event_id: head_env.command_id, chain_hash: chain_b(2), envelope: head_env.clone(),
            }).await.unwrap();
            assert_eq!(out.path_taken, RebasePath::AckShortCircuit);
            assert!(out.affected_footprint.slices.is_empty(), "Path ① skips work_* rewrite and UI Diff");
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            assert!(rows.iter().all(|r| r.command_id != cmd_id(1)));
            assert_eq!(
                rows.iter().find(|r| r.command_id == cmd_id(2)).unwrap().status,
                OutboxStatus::Queued { ever_sent: false },
                "Path ① head ack MUST promote BlockedOnCausal child cmd 2 to Queued"
            );
            assert!(stx.work_write().load_all_outbox_deps().await.unwrap().iter().all(|d| d.parent_cmd_id != cmd_id(1)));
            // Verify base_read loaders reflect SyncWriteTx base_* state (Defect 6)!
            assert!(stx.base_read().load_base_book_directory().await.unwrap().contains_key(&book_id(1)));
            assert!(stx.base_read().load_base_group_tree().await.unwrap().iter().any(|g| g.id == group_id(2)));
            stx.commit().await.unwrap();
        }

        // 4) Reconciled head ack: server returns same command_id (cmd 4) with reconciled envelope (title/name altered)
        //    -> Rule D-5(1): advances base_*, removes cmd 4, and routes to Path ③ CollidingScopedReplay!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            // First ack cmd 2 verbatim so cmd 4 becomes queue head.
            let row2 = stx.work_write().load_all_outbox_rows().await.unwrap().into_iter().find(|r| r.command_id == cmd_id(2)).unwrap();
            let o2 = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(3), event_id: cmd_id(2), chain_hash: chain_b(3), envelope: row2.envelope,
            }).await.unwrap();
            assert_eq!(o2.path_taken, RebasePath::AckShortCircuit);

            let mut row4_env = stx.work_write().load_all_outbox_rows().await.unwrap().into_iter().find(|r| r.command_id == cmd_id(4)).unwrap().envelope;
            row4_env.command = LibraryCommand::RenameGroup { group_id: group_id(2), name: gname("NonHeadG2 (1)") };
            let o4 = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(4), event_id: cmd_id(4), chain_hash: chain_b(4), envelope: row4_env,
            }).await.unwrap();
            assert_eq!(o4.path_taken, RebasePath::CollidingScopedReplay, "reconciled head ack must take Path ③");
            assert!(stx.work_write().load_all_outbox_rows().await.unwrap().is_empty(), "reconciled head must not linger in outbox");
            stx.commit().await.unwrap();
        }

        // 5) Path ② DisjointPassThrough: remote adds G3 + B2(in G3) + B3, then remote ArchiveGroup(G3) -> EffectivelyArchived eviction,
        //    and remote DeleteBook(B3) -> Deleted eviction, while local pending edit on B1 stays untouched!
        {
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(2_000), cmd_id(10), LibraryCommand::SetBookMetadata {
                book_id: book_id(1), patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("LocalSub".into()).unwrap())),
            }).await.unwrap();
            tx.commit().await.unwrap();
        }
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            for (s, cid, h, cmd) in [
                (5u64, 11u128, hlc(4_000, 0, 2), LibraryCommand::CreateGroup { group_id: group_id(3), name: gname("RemG"), parent_id: None }),
                (6, 12, hlc(4_100, 0, 2), add_book_cmd(2, 2, "RemB2", Some(group_id(3)))),
                (7, 13, hlc(4_200, 0, 2), add_book_cmd(3, 3, "RemB3", None)),
            ] {
                let env = CommandEnvelope { command_id: cmd_id(cid), precondition_cmd_ids: vec![], occurred_at: ts(4_000), hlc: h, command: cmd };
                let out = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                    server_seq: seq(s), event_id: cmd_id(cid), chain_hash: chain_b(s as u8), envelope: env,
                }).await.unwrap();
                assert_eq!(out.path_taken, RebasePath::DisjointPassThrough);
            }
            let arch_env = CommandEnvelope {
                command_id: cmd_id(14), precondition_cmd_ids: vec![], occurred_at: ts(4_300), hlc: hlc(5_000, 0, 2),
                command: LibraryCommand::ArchiveGroup { group_id: group_id(3), archived: true },
            };
            let arch_out = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(8), event_id: cmd_id(14), chain_hash: chain_b(8), envelope: arch_env,
            }).await.unwrap();
            assert_eq!(arch_out.path_taken, RebasePath::DisjointPassThrough);
            assert_eq!(arch_out.eviction_notice.unwrap().reason, BookEvictionReason::EffectivelyArchived);

            let del_env = CommandEnvelope {
                command_id: cmd_id(15), precondition_cmd_ids: vec![], occurred_at: ts(4_400), hlc: hlc(5_500, 0, 2),
                command: LibraryCommand::DeleteBook { book_id: book_id(3) },
            };
            let del_out = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(9), event_id: cmd_id(15), chain_hash: chain_b(9), envelope: del_env,
            }).await.unwrap();
            assert_eq!(del_out.path_taken, RebasePath::DisjointPassThrough);
            assert_eq!(del_out.eviction_notice.unwrap().reason, BookEvictionReason::Deleted);

            // Rule D-6(2): base_max_hlc and hlc_watermark monotonically advance to >= 5_500!
            let bmeta = stx.base_read().load_sync_meta().await.unwrap();
            assert_eq!(bmeta.cursor, TimelineCursor::At { server_seq: seq(9), event_id: cmd_id(15), chain_hash: chain_b(9) });
            assert_eq!(bmeta.base_max_hlc, hlc(5_500, 0, 2));
            assert!(stx.work_write().load_sync_state().await.unwrap().hlc_watermark >= bmeta.base_max_hlc);
            stx.commit().await.unwrap();
        }

        // Submitting a new local command with a SMALLER local_now_ms (100ms) MUST still produce HLC > base_max_hlc (5_500)!
        {
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            let out = submit_local_command(&mut tx, &cas, &cfg, clk(100), cmd_id(16), LibraryCommand::ArchiveBook {
                book_id: book_id(1), archived: true,
            }).await.unwrap();
            assert!(out.committed_envelopes[0].hlc > hlc(5_500, 0, 2), "Rule D-6(2): local HLC must strictly exceed base_max_hlc");
            tx.commit().await.unwrap();
        }
    }

    #[tokio::test]
    async fn path3_bystander_dual_edge_eviction_multihop_local_replay_and_checkpoint_d5_4() {
        let dir = tempdir().unwrap();
        let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
        let cfg = default_client_runtime_config().unwrap();
        let cas = LocalCasRegistry::new();
        for b in 10u8..=20 { register_mem_cas(&cas, b); } // Note: hash_b(99) intentionally NOT registered!

        // 1) Seed base_*: B11("Victim"), T10("HopTag"), B16("Hop1"), B17("Hop2") (B10 arrives at seq 5 with HLC 6_000 > B12's 5_000 so Rule G-7(2) cascades 2_000 < 5_000 < 6_000).
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            for (s, cid, cmd) in [
                (1u64, 11u128, add_book_cmd(11, 11, "Victim", None)),
                (2, 12, LibraryCommand::CreateTag { tag_id: tag_id(10), name: tname("HopTag"), parent_id: None, color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly }),
                (3, 13, add_book_cmd(16, 16, "Hop1", None)),
                (4, 14, add_book_cmd(17, 17, "Hop2", None)),
            ] {
                let env = CommandEnvelope { command_id: cmd_id(cid), precondition_cmd_ids: vec![], occurred_at: ts(1_000), hlc: hlc(1_000 + s, 0, 2), command: cmd };
                execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                    server_seq: seq(s), event_id: cmd_id(cid), chain_hash: chain_b(s as u8), envelope: env,
                }).await.unwrap();
            }
            stx.commit().await.unwrap();
        }

        // 2) Local queues:
        //    - B12("Dune") [20] -> bystander cascade test
        //    - B14("Solaris") [22] + HardPrecondition AddBookmark(B14) [23] + same-stem OrderingBarrier B15("Solaris (1)") [24]
        //    - Multi-hop chain: AttachBookTag(B16, T10) [25] & AttachBookTag(B17, T10) [26]
        {
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(5_000), cmd_id(20), add_book_cmd(12, 12, "Dune", None)).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(5_010), cmd_id(22), add_book_cmd(14, 14, "Solaris", None)).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(5_020), cmd_id(23), LibraryCommand::AddBookmark {
                bookmark_id: bookmark_id(23), book_id: book_id(14), locator: pdf_bm(1), progression: None, label: None,
            }).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(5_030), cmd_id(24), add_book_cmd(15, 15, "Solaris (1)", None)).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(5_040), cmd_id(25), LibraryCommand::AttachBookTag {
                book_id: book_id(16), tag_id: tag_id(10), value: None,
            }).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(5_050), cmd_id(26), LibraryCommand::AttachBookTag {
                book_id: book_id(17), tag_id: tag_id(10), value: None,
            }).await.unwrap();
            tx.commit().await.unwrap();
        }

        // 3) Path ③ bystander cascade (zero disk I/O): remote B10("Dune (1)", HLC 6_000) + remote AddBook(B13, "Dune", HLC 2_000) shifts B10 -> "Dune (2)" preserving timestamps.
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let env_b10 = CommandEnvelope {
                command_id: cmd_id(10), precondition_cmd_ids: vec![], occurred_at: ts(1_000), hlc: hlc(6_000, 0, 2),
                command: add_book_cmd(10, 10, "Dune (1)", None),
            };
            execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(5), event_id: cmd_id(10), chain_hash: chain_b(5), envelope: env_b10,
            }).await.unwrap();
            let env_rem = CommandEnvelope {
                command_id: cmd_id(30), precondition_cmd_ids: vec![], occurred_at: ts(2_000), hlc: hlc(2_000, 0, 2),
                command: add_book_cmd(13, 13, "Dune", None),
            };
            let out = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(6), event_id: cmd_id(30), chain_hash: chain_b(30), envelope: env_rem,
            }).await.unwrap();
            assert_eq!(out.path_taken, RebasePath::CollidingScopedReplay);
            stx.commit().await.unwrap();
        }
        let bystander = query_book_detail(ws.read_pool(), book_id(10)).await.unwrap().unwrap();
        assert_eq!(bystander.card.title, "Dune (2)");
        assert_eq!(bystander.card.created_at, ts(1_000));
        assert_eq!(bystander.card.updated_at, ts(1_000));

        // 4) Path ③ dual-edge selective eviction: remote claims book_id(14) first -> local cmd 22 hits State ③ EntityAlreadyExists:
        //    ONLY cmd 22 + HardPrecondition child cmd 23 enter conflict_inbox; OrderingBarrier sibling cmd 24 unlocks & replays cleanly!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let env_dup = CommandEnvelope {
                command_id: cmd_id(31), precondition_cmd_ids: vec![], occurred_at: ts(2_500), hlc: hlc(2_500, 0, 2),
                command: add_book_cmd(14, 20, "RemoteSolaris", None),
            };
            let out = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(7), event_id: cmd_id(31), chain_hash: chain_b(31), envelope: env_dup,
            }).await.unwrap();
            assert_eq!(out.path_taken, RebasePath::CollidingScopedReplay);
            assert!(out.evicted_to_inbox.contains(&cmd_id(22)) && out.evicted_to_inbox.contains(&cmd_id(23)));
            assert!(!out.evicted_to_inbox.contains(&cmd_id(24)), "OrderingBarrier sibling cmd 24 MUST NOT be evicted");
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            assert!(rows.iter().any(|r| r.command_id == cmd_id(24)), "OrderingBarrier sibling cmd 24 survives & replays");
            assert!(stx.work_write().load_all_outbox_deps().await.unwrap().iter().all(|d| d.parent_cmd_id != cmd_id(22)));
            stx.commit().await.unwrap();
        }
        assert!(query_book_detail(ws.read_pool(), book_id(15)).await.unwrap().is_some(), "replayed sibling B15 exists in work_*");

        // 5) Path ③ multi-hop fixpoint closure: remote edits BookSlice(B16) -> pulls TagTree via cmd 25 -> pulls BookSlice(B17) via cmd 26!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let env_hop = CommandEnvelope {
                command_id: cmd_id(32), precondition_cmd_ids: vec![], occurred_at: ts(3_000), hlc: hlc(3_000, 0, 2),
                command: LibraryCommand::SetBookMetadata {
                    book_id: book_id(16), patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse("HopSeed".into()).unwrap())),
                },
            };
            let out = execute_remote_delta_rebase(&mut stx, &cas, &cfg, &InboundServerDelta {
                server_seq: seq(8), event_id: cmd_id(32), chain_hash: chain_b(32), envelope: env_hop,
            }).await.unwrap();
            assert_eq!(out.path_taken, RebasePath::CollidingScopedReplay);
            assert!(out.affected_footprint.slices.contains(&StateSliceId::BookSlice(book_id(16))));
            assert!(out.affected_footprint.slices.contains(&StateSliceId::TagTree));
            assert!(out.affected_footprint.slices.contains(&StateSliceId::BookSlice(book_id(17))));
            stx.commit().await.unwrap();
        }

        // 6) Public Write Path A entrypoint `execute_local_work_replay` replays work_* from read-only base_* without modifying base_*.
        {
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            let base_meta_before = tx.base_read().load_sync_meta().await.unwrap();
            let seed_fp = Footprint { slices: BTreeSet::from([StateSliceId::BookSlice(book_id(15))]) };
            let local_out = execute_local_work_replay(&mut tx, &cas, &cfg, seed_fp).await.unwrap();
            assert_eq!(local_out.path_taken, RebasePath::CollidingScopedReplay);
            assert_eq!(tx.base_read().load_sync_meta().await.unwrap(), base_meta_before);
            tx.commit().await.unwrap();
        }

        // 7) Rule D-5(4) Prefix Checkpoint `land_prefix_checkpoint_atomic`:
        //    - Multi-level Groups & Tags chunks (verified via base_read loaders);
        //    - historical_cas_manifests contains BOTH locally present hash_b(11) AND missing hash_b(99):
        //      ONLY missing hash_b(99) MUST enter pending_historical_cas (NEVER hash_b(11)!);
        //    - Accepted receipt (cmd 20), Rejected receipt cascading HardPrecondition + unlocking OrderingBarrier,
        //      idempotent Rejected receipt for ALREADY-in-inbox cmd 22, and surviving pending cmd 24 replayed on new work_*!
        {
            // Queue a local chain (cmd 40 -> HardPrecondition cmd 41, OrderingBarrier cmd 42) so Rejected(cmd 40) tests cascade+unlock!
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(6_000), cmd_id(40), add_book_cmd(18, 18, "CkptRoot", None)).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(6_010), cmd_id(41), LibraryCommand::AddBookmark {
                bookmark_id: bookmark_id(41), book_id: book_id(18), locator: pdf_bm(2), progression: None, label: None,
            }).await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(6_020), cmd_id(42), add_book_cmd(19, 19, "CkptRoot (1)", None)).await.unwrap();
            tx.commit().await.unwrap();
        }
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let bundle = StagedCheckpointBundle {
                checkpoint_seq: seq(50), event_id_k: cmd_id(50), chain_hash_k: chain_b(50), max_hlc_k: hlc(9_000, 0, 2),
                reconciled_commands: vec![
                    AppliedCommandReceipt::Accepted { command_id: cmd_id(20), server_seq: seq(45) },
                    AppliedCommandReceipt::Rejected { command_id: cmd_id(40), code: ErrorCode::EntityAlreadyExists },
                    AppliedCommandReceipt::Rejected { command_id: cmd_id(22), code: ErrorCode::EntityAlreadyExists }, // idempotent re-reject!
                ],
                historical_cas_manifests: vec![
                    HistoricalCasManifestEntry { book_id: book_id(11), file_hash: hash_b(11), book_type: BookType::Epub, file_size: fsize(1024) },
                    HistoricalCasManifestEntry { book_id: book_id(99), file_hash: hash_b(99), book_type: BookType::Epub, file_size: fsize(2048) },
                ],
                chunks: vec![
                    SnapshotChunkPayload::Groups(vec![
                        GroupSnapshot { id: group_id(50), parent_id: None, name: gname("CkptRootG"), archive_state: ArchiveState::Active, created_at: ts(1_000), updated_at: ts(1_000) },
                        GroupSnapshot { id: group_id(51), parent_id: Some(group_id(50)), name: gname("CkptChildG"), archive_state: ArchiveState::Active, created_at: ts(1_000), updated_at: ts(1_000) },
                    ]),
                    SnapshotChunkPayload::Tags(vec![
                        TagSnapshot { id: tag_id(50), parent_id: None, name: tname("CkptRootT"), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly, created_at: ts(1_000), updated_at: ts(1_000) },
                        TagSnapshot { id: tag_id(51), parent_id: Some(tag_id(50)), name: tname("CkptChildT"), color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly, created_at: ts(1_000), updated_at: ts(1_000) },
                    ]),
                    SnapshotChunkPayload::Books(vec![BookSnapshot {
                        id: book_id(13), group_id: Some(group_id(51)), file_hash: hash_b(13), book_type: BookType::Epub,
                        file_size: fsize(1024), page_count: PageCount::new(40), title: title("Dune"),
                        archive_state: ArchiveState::Active, created_at: ts(2_000), updated_at: ts(2_000),
                    }]),
                ],
            };
            let ckpt_out = land_prefix_checkpoint_atomic(&mut stx, &cas, &cfg, &bundle).await.unwrap();
            assert_eq!(ckpt_out.path_taken, RebasePath::PrefixCheckpointLanded);
            assert_eq!(ckpt_out.eviction_notice.unwrap().reason, BookEvictionReason::CheckpointRemoved);
            assert!(ckpt_out.evicted_to_inbox.contains(&cmd_id(40)) && ckpt_out.evicted_to_inbox.contains(&cmd_id(41)));
            assert!(!ckpt_out.evicted_to_inbox.contains(&cmd_id(42)), "OrderingBarrier sibling cmd 42 survives checkpoint reject");
            let rem_rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            assert!(rem_rows.iter().all(|r| ![cmd_id(20), cmd_id(40), cmd_id(41)].contains(&r.command_id)));
            assert!(rem_rows.iter().any(|r| r.command_id == cmd_id(24)) && rem_rows.iter().any(|r| r.command_id == cmd_id(42)));
            // Rule D-6(2) & base_read loaders post-checkpoint:
            let bmeta = stx.base_read().load_sync_meta().await.unwrap();
            assert_eq!(bmeta.cursor, TimelineCursor::At { server_seq: seq(50), event_id: cmd_id(50), chain_hash: chain_b(50) });
            assert_eq!(bmeta.base_max_hlc, hlc(9_000, 0, 2));
            assert!(stx.work_write().load_sync_state().await.unwrap().hlc_watermark >= bmeta.base_max_hlc);
            assert_eq!(stx.base_read().load_base_group_tree().await.unwrap().len(), 2);
            assert_eq!(stx.base_read().load_base_tag_tree().await.unwrap().len(), 2);
            assert!(stx.base_read().load_base_book_directory().await.unwrap().contains_key(&book_id(13)));
            stx.commit().await.unwrap();
        }

        // Verify Rule D-5(4)① missing-only historical_cas_manifests: ONLY hash_b(99), NEVER locally present hash_b(11)!
        let pending_cas = query_pending_historical_cas(ws.read_pool(), NonZeroUsize::new(10).unwrap()).await.unwrap();
        assert_eq!(pending_cas.len(), 1, "only locally missing CAS manifest hash_b(99) may be enqueued");
        assert_eq!(pending_cas[0].file_hash, hash_b(99));
        assert_eq!(pending_cas[0].book_id, book_id(99));

        // Verify surviving local outbox books (B15 from cmd 24 & B19 from cmd 42) were replayed on top of checkpoint base B13!
        let cards = query_bookshelf_cards(ws.read_pool()).await.unwrap();
        assert!(cards.iter().any(|c| c.id == book_id(13)));
        assert!(cards.iter().any(|c| c.id == book_id(15)));
        assert!(cards.iter().any(|c| c.id == book_id(19)));
        // Idempotent conflict_inbox check: cmd 22 appears EXACTLY once despite second Rejected receipt!
        let inbox = query_conflict_inbox(ws.read_pool()).await.unwrap();
        assert_eq!(inbox.iter().filter(|e| e.command_id == cmd_id(22)).count(), 1);
        assert!(inbox.iter().any(|e| e.command_id == cmd_id(40)) && inbox.iter().any(|e| e.command_id == cmd_id(41)));
    }

    #[tokio::test]
    async fn base_tag_subtag_evacuation_hard_precondition_and_base_group_blocks_zero_trace_cancel() {
        let dir = tempdir().unwrap();
        let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
        let cfg = default_client_runtime_config().unwrap();
        let cas = LocalCasRegistry::new();

        // Seed base_* via SyncWriteTx:
        // - Tag tree: T1 -> T2 (move evacuation) and T3 -> T4 (delete evacuation);
        // - Group live G_live(70) AND RichGroup tombstone G_tomb(71) in base_tombstones.
        let (t1, t2, t3, t4, g_live, g_tomb) = (
            tag_id(70), tag_id(71), tag_id(72), tag_id(73), group_id(70), group_id(71),
        );
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let bundle = StagedCheckpointBundle {
                checkpoint_seq: seq(1), event_id_k: cmd_id(70), chain_hash_k: chain_b(70), max_hlc_k: hlc(1_000, 0, 2),
                reconciled_commands: vec![], historical_cas_manifests: vec![],
                chunks: vec![
                    SnapshotChunkPayload::Tags(vec![
                        TagSnapshot { id: t1, parent_id: None, name: tname("BaseTP1"), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly, created_at: ts(500), updated_at: ts(500) },
                        TagSnapshot { id: t2, parent_id: Some(t1), name: tname("BaseTC1"), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly, created_at: ts(500), updated_at: ts(500) },
                        TagSnapshot { id: t3, parent_id: None, name: tname("BaseTP2"), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly, created_at: ts(500), updated_at: ts(500) },
                        TagSnapshot { id: t4, parent_id: Some(t3), name: tname("BaseTC2"), color: tcolor("#112233"), value_rule: TagValueRule::FlagOnly, created_at: ts(500), updated_at: ts(500) },
                    ]),
                    SnapshotChunkPayload::Groups(vec![
                        GroupSnapshot { id: g_live, parent_id: None, name: gname("BaseLiveG"), archive_state: ArchiveState::Active, created_at: ts(500), updated_at: ts(500) },
                    ]),
                    SnapshotChunkPayload::Tombstones(vec![Tombstone::RichGroup(RichGroupTombstone {
                        group_id: g_tomb, deleted_hlc: hlc(800, 0, 2), last_name: gname("BaseTombG"),
                        last_parent_id: None, last_created_at: ts(400), last_updated_at: ts(700),
                        last_archive_state: ArchiveState::Active,
                    })]),
                ],
            };
            land_prefix_checkpoint_atomic(&mut stx, &cas, &cfg, &bundle).await.unwrap();
            stx.commit().await.unwrap();
        }

        // Defect 7 #3 DB test: MoveTag(t2, None) + DeleteTag(t1) AND DeleteTag(t4) + DeleteTag(t3) MUST mount HardPrecondition!
        {
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            submit_local_command(&mut tx, &cas, &cfg, clk(2_000), cmd_id(71), LibraryCommand::MoveTag {
                tag_id: t2, parent_id: None,
            }).await.unwrap();
            let dt1 = submit_local_command(&mut tx, &cas, &cfg, clk(2_010), cmd_id(72), LibraryCommand::DeleteTag {
                tag_id: t1,
            }).await.unwrap();
            assert!(dt1.committed_envelopes[0].precondition_cmd_ids.contains(&cmd_id(71)),
                "DeleteTag(t1) MUST mount base_tag_definitions subtag MoveTag(t2, None) as HardPrecondition");

            submit_local_command(&mut tx, &cas, &cfg, clk(2_020), cmd_id(73), LibraryCommand::DeleteTag {
                tag_id: t4,
            }).await.unwrap();
            let dt3 = submit_local_command(&mut tx, &cas, &cfg, clk(2_030), cmd_id(74), LibraryCommand::DeleteTag {
                tag_id: t3,
            }).await.unwrap();
            assert!(dt3.committed_envelopes[0].precondition_cmd_ids.contains(&cmd_id(73)),
                "DeleteTag(t3) MUST mount base_tag_definitions subtag DeleteTag(t4) as HardPrecondition");

            let deps = tx.work_write().load_all_outbox_deps().await.unwrap();
            assert!(deps.iter().any(|d| d.parent_cmd_id == cmd_id(71) && d.child_cmd_id == cmd_id(72) && d.dep_kind == DepKind::HardPrecondition));
            assert!(deps.iter().any(|d| d.parent_cmd_id == cmd_id(73) && d.child_cmd_id == cmd_id(74) && d.dep_kind == DepKind::HardPrecondition));

            // Defect 8 #2(ii) DB test:
            // (a) G_live exists in base_book_groups -> RenameGroup + DeleteGroup MUST NOT zero-trace cancel; DeleteGroup enqueues!
            submit_local_command(&mut tx, &cas, &cfg, clk(2_040), cmd_id(75), LibraryCommand::RenameGroup {
                group_id: g_live, name: gname("BaseLiveG2"),
            }).await.unwrap();
            let dg_live = submit_local_command(&mut tx, &cas, &cfg, clk(2_050), cmd_id(76), LibraryCommand::DeleteGroup {
                group_id: g_live,
            }).await.unwrap();
            assert_eq!(dg_live.committed_envelopes.len(), 1, "base_* live group MUST enqueue DeleteGroup, never zero-trace cancel");
            assert_eq!(dg_live.committed_envelopes[0].command_id, cmd_id(76));
            assert!(dg_live.compacted_cmd_ids.is_empty(), "Rule D-3(3)(b) fallback optimistic append must leave Q_cancel intact");

            // (b) G_tomb exists as RichGroup tombstone in base_tombstones (even if resurrected in work_* with unsent outbox op):
            //     DeleteGroup(g_tomb) MUST NOT zero-trace cancel; DeleteGroup MUST enqueue!
            let resurrect_eff = StateTransitionEffect {
                slice_delta: Some(SliceMutation {
                    upsert_groups: vec![GroupSnapshot {
                        id: g_tomb, parent_id: None, name: gname("BaseTombG"),
                        archive_state: ArchiveState::Active, created_at: ts(400), updated_at: ts(2_060),
                    }],
                    ..Default::default()
                }),
                hlc_delta: HlcDelta::default(),
                tombstone_delta: TombstoneDelta { upserted: vec![], removed_rich_groups: vec![g_tomb] },
            };
            tx.work_write().apply_work_slice_mutation_four_phase(&DomainSliceSnapshot::default(), &resurrect_eff, &cfg).await.unwrap();
            let fake_create = CommandEnvelope {
                command_id: cmd_id(77), precondition_cmd_ids: vec![], occurred_at: ts(2_060), hlc: hlc(2_060, 0, 1),
                command: LibraryCommand::CreateGroup { group_id: g_tomb, name: gname("BaseTombG"), parent_id: None },
            };
            let mut st = tx.work_write().load_sync_state().await.unwrap();
            let seq_77 = st.next_local_seq;
            st.next_local_seq = seq_77.next().expect("next_local_seq must advance");
            st.hlc_watermark = st.hlc_watermark.max(hlc(2_060, 0, 1));
            tx.work_write().save_sync_state(&st).await.unwrap();
            tx.work_write().upsert_outbox_row(&PersistedOutboxRow {
                command_id: cmd_id(77), local_seq: seq_77,
                status: OutboxStatus::Queued { ever_sent: false }, ever_sent: false,
                hlc: hlc(2_060, 0, 1), created_at: ts(2_060), envelope: fake_create,
            }).await.unwrap();
            let dg_tomb = submit_local_command(&mut tx, &cas, &cfg, clk(2_070), cmd_id(78), LibraryCommand::DeleteGroup {
                group_id: g_tomb,
            }).await.unwrap();
            assert_eq!(dg_tomb.committed_envelopes.len(), 1, "base_tombstones group MUST enqueue DeleteGroup, never zero-trace cancel");
            assert_eq!(dg_tomb.committed_envelopes[0].command_id, cmd_id(78));
            assert!(dg_tomb.compacted_cmd_ids.is_empty(), "Rule D-3(3)(b) fallback optimistic append must leave Q_cancel intact");

            let outbox_rows = tx.work_write().load_all_outbox_rows().await.unwrap();
            let row_75 = outbox_rows.iter().find(|r| r.command_id == cmd_id(75)).expect("cmd 75 must remain queued");
            let row_76 = outbox_rows.iter().find(|r| r.command_id == cmd_id(76)).expect("cmd 76 must remain queued");
            let row_77 = outbox_rows.iter().find(|r| r.command_id == cmd_id(77)).expect("cmd 77 must remain queued");
            let row_78 = outbox_rows.iter().find(|r| r.command_id == cmd_id(78)).expect("cmd 78 must remain queued");
            assert!(row_75.local_seq < row_76.local_seq, "parent cmd 75 local_seq must precede child cmd 76");
            assert!(row_77.local_seq < row_78.local_seq, "parent cmd 77 local_seq must precede child cmd 78");
            tx.commit().await.unwrap();
        }
    }
}
