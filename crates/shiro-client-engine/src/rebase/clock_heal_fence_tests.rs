#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use shiro_book_container::{
        BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, parse_container_header,
    };
    use shiro_domain::{
        BookId, BookTitle, BookType, ChainHash, CommandId, ContentHash, DeviceId, FileSize,
        NonEmptyVec, PageCount, Timestamp,
    };
    use shiro_protocol::{
        ClientWsFrame, CommandEnvelope, DepKind, Hlc, LibraryCommand, LocalSeq, NonZeroDuration,
        NonZeroServerSeq, OutboxStatus, PauseEpoch, PushBatchId, RawRuntimeConfig, TimelineCursor,
        ValidatedRuntimeConfig,
    };
    use shiro_sqlite_models::SqliteDriverConfig;
    use tempfile::tempdir;
    use uuid::Uuid;

    use crate::{
        BaseSyncMetaState, ClockHealOutcome, LocalCasRegistry, PersistedOutboxDep,
        PersistedOutboxRow, SyncRuntimeMetaState, WorkspaceHandle, validate_client_runtime_config,
    };
    use crate::rebase::clock_heal::{
        apply_caught_up_fence, apply_clock_drift_paused_fence, run_clock_heal_restamp_tx,
    };

    fn uid(n: u128) -> Uuid { Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n) }
    fn book_id(n: u128) -> BookId { BookId::from_uuid(uid(0x100 + n)) }
    fn cmd_id(n: u128) -> CommandId { CommandId::from_uuid(uid(0x200 + n)) }
    fn dev_id(n: u128) -> DeviceId { DeviceId::from_uuid(uid(0x300 + n)) }
    fn batch_id(n: u128) -> PushBatchId { PushBatchId::from_uuid(uid(0x400 + n)) }
    fn hash_b(b: u8) -> ContentHash { ContentHash::from_bytes([b; 32]) }
    fn chain_b(b: u8) -> ChainHash { ChainHash::from_bytes([b; 32]) }
    fn hlc(w: u64, l: u16, n: u128) -> Hlc { Hlc::new(w, l, dev_id(n)) }
    fn ts(ms: i64) -> Timestamp { Timestamp::from_millis(ms) }
    fn title(s: &str) -> BookTitle { BookTitle::parse(s.to_owned()).unwrap() }
    fn fsize(n: u64) -> FileSize { FileSize::try_new(n).unwrap() }

    fn driver_cfg() -> SqliteDriverConfig {
        SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(std::time::Duration::from_millis(2_000)).unwrap(),
            read_pool_max_connections: NonZeroUsize::new(4).unwrap(),
        }
    }

    fn drift_cfg(max_drift_ms: u64) -> ValidatedRuntimeConfig {
        validate_client_runtime_config(RawRuntimeConfig {
            ui_diff_coalesce_window_ms: 15, idle_keepalive_min_ms: 25_000, idle_keepalive_max_ms: 30_000,
            active_reading_pulse_min_ms: 10_000, active_reading_pulse_max_ms: 15_000, ws_inbound_idle_timeout_ms: 60_000,
            cross_device_progress_query_timeout_ms: 1_500, progress_sample_debounce_min_ms: 1_000, progress_sample_debounce_max_ms: 2_000,
            sensor_aggregation_window_min_ms: 3_000, sensor_aggregation_window_max_ms: 5_000,
            relational_batch_chunk_size: 500, db_max_bind_params: 32_766, max_unacked_ever_sent: 512,
            checkpoint_lag_threshold: 1_000, max_clock_drift_ms: max_drift_ms, actor_idle_hibernation_timeout_ms: 60_000,
            sandbox_task_timeout_ms: 10_000, sandbox_rotation_quota: 50,
        }).unwrap()
    }

    fn register_mem_cas(cas: &LocalCasRegistry, b: u8) {
        let size = 1024u64;
        let mut hdr = [0u8; BOOK_CONTAINER_HEADER_LEN];
        hdr[0] = BOOK_CONTAINER_VERSION_V1;
        hdr[1] = BookType::Epub.to_container_byte();
        hdr[2..34].copy_from_slice(hash_b(b).as_bytes());
        hdr[34..42].copy_from_slice(&size.to_be_bytes());
        cas.register_verified_on_disk(&parse_container_header(&hdr, size + BOOK_CONTAINER_HEADER_LEN as u64).unwrap());
    }

    fn outbox_row(id: u128, seq: u64, status: OutboxStatus, h: Hlc, occ: i64, preconds: Vec<CommandId>, cmd: LibraryCommand) -> PersistedOutboxRow {
        let ever_sent = matches!(status, OutboxStatus::InFlight { .. } | OutboxStatus::Queued { ever_sent: true });
        PersistedOutboxRow {
            command_id: cmd_id(id), local_seq: LocalSeq::new(seq), status, ever_sent, hlc: h, created_at: ts(occ),
            envelope: CommandEnvelope { command_id: cmd_id(id), precondition_cmd_ids: preconds, occurred_at: ts(occ), hlc: h, command: cmd },
        }
    }

    fn add_book(id: u128, h: u8, name: &str) -> LibraryCommand {
        LibraryCommand::AddBook {
            book_id: book_id(id), file_hash: hash_b(h), book_type: BookType::Epub,
            file_size: fsize(1024), page_count: PageCount::new(20), title: title(name), group_id: None,
        }
    }

    #[tokio::test]
    async fn ever_sent_resets_strictly_at_fence1_and_fence2_only_on_drifted_suffix() {
        let dir = tempdir().unwrap();
        let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
        let cfg = drift_cfg(5_000); // MAX_CLOCK_DRIFT = 5_000ms
        let cas = LocalCasRegistry::new();
        for b in 1u8..=6 { register_mem_cas(&cas, b); }

        // Seed InFlight ever_sent=true entries (C1 non-drifted; C2/C3 drifted) + BlockedOnAsset(C5) + BlockedOnCausal(C6) + outbox_deps:
        let c2_orig = outbox_row(2, 2, OutboxStatus::InFlight { push_batch_id: batch_id(1) }, hlc(200_000, 0, 1), 200_000, vec![], add_book(2, 2, "Drift1"));
        let c3_orig = outbox_row(3, 3, OutboxStatus::InFlight { push_batch_id: batch_id(1) }, hlc(201_000, 0, 1), 201_000, vec![], add_book(3, 3, "Drift2"));
        let dep_5_6 = PersistedOutboxDep { parent_cmd_id: cmd_id(5), child_cmd_id: cmd_id(6), dep_kind: DepKind::HardPrecondition };
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(1, 1, OutboxStatus::InFlight { push_batch_id: batch_id(1) }, hlc(101_000, 0, 1), 101_000, vec![], add_book(1, 1, "Ok"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&c2_orig).await.unwrap();
            stx.work_write().upsert_outbox_row(&c3_orig).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(5, 5, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(5)) }, hlc(202_000, 0, 1), 202_000, vec![], add_book(5, 5, "AssetWait"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(6, 6, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() }, hlc(203_000, 0, 1), 203_000, vec![cmd_id(5)], add_book(6, 6, "CausalWait"))).await.unwrap();
            stx.work_write().replace_outbox_deps(cmd_id(6), &[dep_5_6]).await.unwrap();
            stx.commit().await.unwrap();
        }

        // Negative Rule G-6(1) / D-7(4): ordinary disconnect/restart WITHOUT Fence ①/② MUST NEVER reset ever_sent or alter envelopes!
        let _ = ws.close_and_checkpoint().await.unwrap();
        let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            assert_eq!(run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(101_000), ts(100_000)).await.unwrap(), ClockHealOutcome::NotEligible);
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            let r2 = rows.iter().find(|r| r.command_id == cmd_id(2)).unwrap();
            let r3 = rows.iter().find(|r| r.command_id == cmd_id(3)).unwrap();
            assert!(r2.ever_sent && r2.hlc == c2_orig.hlc && r2.envelope == c2_orig.envelope, "restart without fence must preserve C2 bit-for-bit");
            assert!(r3.ever_sent && r3.hlc == c3_orig.hlc && r3.envelope == c3_orig.envelope, "restart without fence must preserve C3 bit-for-bit");
            stx.commit().await.unwrap();
        }

        // Fence ①: ClockDriftPaused { pause_epoch: 3, server_now_ms: 100_000 }
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let reset_cnt = apply_clock_drift_paused_fence(&mut stx, &cfg, PauseEpoch::new(3), ts(100_000)).await.unwrap();
            assert_eq!(reset_cnt, 2);
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            let by_id = |id: u128| rows.iter().find(|r| r.command_id == cmd_id(id)).unwrap();
            assert!(by_id(1).ever_sent && by_id(1).status == OutboxStatus::Queued { ever_sent: true }, "non-drifted C1 keeps ever_sent=true");
            assert!(!by_id(2).ever_sent && by_id(2).status == OutboxStatus::Queued { ever_sent: false }, "drifted C2 resets ever_sent=false");
            assert!(!by_id(3).ever_sent && by_id(3).status == OutboxStatus::Queued { ever_sent: false }, "drifted C3 resets ever_sent=false");
            assert!(!by_id(5).ever_sent && by_id(5).status == OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(5)) });
            assert!(!by_id(6).ever_sent && by_id(6).status == OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() });
            assert_eq!(stx.work_write().load_all_outbox_deps().await.unwrap(), vec![dep_5_6], "outbox_deps MUST stay intact");
            let state = stx.work_write().load_sync_state().await.unwrap();
            assert!(state.clock_drift_paused);
            assert_eq!(state.pending_server_pause_epoch, Some(PauseEpoch::new(3)));
            stx.commit().await.unwrap();
        }

        // Fence ②: CaughtUp { head_cursor, server_now_ms: 100_000 } clears pause latch, transitions non-drifted
        // InFlight -> Queued(ever_sent=true), keeps BlockedOnAsset/BlockedOnCausal intact, and resets drifted suffix.
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(1, 1, OutboxStatus::InFlight { push_batch_id: batch_id(2) }, hlc(105_000, 0, 1), 105_000, vec![], add_book(1, 1, "ExactBoundary"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(4, 4, OutboxStatus::InFlight { push_batch_id: batch_id(2) }, hlc(105_001, 0, 1), 105_001, vec![], add_book(4, 4, "OverBy1ms"))).await.unwrap();
            let cursor = TimelineCursor::At { server_seq: NonZeroServerSeq::try_new(1).unwrap(), event_id: cmd_id(99), chain_hash: chain_b(1) };
            let reset_cnt = apply_caught_up_fence(&mut stx, &cfg, cursor, ts(100_000)).await.unwrap();
            assert_eq!(reset_cnt, 1, "exact boundary 105_000 stays ever_sent=true; only 105_001 resets");
            let state = stx.work_write().load_sync_state().await.unwrap();
            assert!(!state.clock_drift_paused && state.pending_server_pause_epoch.is_none());
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            let by_id = |id: u128| rows.iter().find(|r| r.command_id == cmd_id(id)).unwrap();
            assert!(by_id(1).ever_sent && by_id(1).status == OutboxStatus::Queued { ever_sent: true }, "exact 105_000 falls back to Queued(ever_sent=true)");
            assert!(!by_id(4).ever_sent && by_id(4).status == OutboxStatus::Queued { ever_sent: false }, "105_001 resets ever_sent=false");
            assert_eq!(by_id(5).status, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(5)) });
            assert_eq!(by_id(6).status, OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(1).unwrap() });
            stx.commit().await.unwrap();
        }
    }

    #[tokio::test]
    async fn fence1_and_fence2_strict_suffix_prevents_ever_sent_prefix_holes_and_exact_boundary() {
        let dir = tempdir().unwrap();
        let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
        let cfg = drift_cfg(5_000); // threshold = 100_000 + 5_000 = 105_000
        let cas = LocalCasRegistry::new();
        for b in 20u8..=24 { register_mem_cas(&cas, b); }

        // Hole-prevention layout:
        //   seq 1: wall=200_000 (ever_sent=true) [over-drift, BUT precedes healthy seq 2!]
        //   seq 2: wall=105_000 (ever_sent=true) [exact equality boundary -> NOT over-drift!]
        //   seq 3: wall=105_001 (ever_sent=true) [+1ms over-drift strict suffix -> MUST reset!]
        async fn seed_hole_rows(stx: &mut crate::db::write_db::SyncWriteTx<'_>) {
            stx.work_write().upsert_outbox_row(&outbox_row(21, 1, OutboxStatus::InFlight { push_batch_id: batch_id(10) }, hlc(200_000, 0, 1), 200_000, vec![], add_book(21, 21, "HoleTrap"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(22, 2, OutboxStatus::InFlight { push_batch_id: batch_id(10) }, hlc(105_000, 0, 1), 105_000, vec![], add_book(22, 22, "ExactOk"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(23, 3, OutboxStatus::InFlight { push_batch_id: batch_id(10) }, hlc(105_001, 0, 1), 105_001, vec![], add_book(23, 23, "StrictSuffix"))).await.unwrap();
        }

        // 1) Fence ① (ClockDriftPaused): resets ONLY seq 3; seq 1 & seq 2 MUST keep ever_sent == true!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            seed_hole_rows(&mut stx).await;
            let cnt = apply_clock_drift_paused_fence(&mut stx, &cfg, PauseEpoch::new(1), ts(100_000)).await.unwrap();
            assert_eq!(cnt, 1, "Fence ① must reset ONLY strict suffix seq 3 (no hole at seq 1!)");
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            let by_id = |id: u128| rows.iter().find(|r| r.command_id == cmd_id(id)).unwrap();
            assert!(by_id(21).ever_sent, "seq 1 MUST keep ever_sent=true to avoid prefix hole");
            assert!(by_id(22).ever_sent, "exact boundary seq 2 (105_000) MUST keep ever_sent=true");
            assert!(!by_id(23).ever_sent, "strict suffix seq 3 (105_001) MUST reset ever_sent=false");
            stx.commit().await.unwrap();
        }

        // 2) Fence ② (CaughtUp): identical strict-suffix hole-prevention invariant!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            seed_hole_rows(&mut stx).await;
            let cursor = TimelineCursor::At { server_seq: NonZeroServerSeq::try_new(2).unwrap(), event_id: cmd_id(98), chain_hash: chain_b(2) };
            let cnt = apply_caught_up_fence(&mut stx, &cfg, cursor, ts(100_000)).await.unwrap();
            assert_eq!(cnt, 1, "Fence ② must reset ONLY strict suffix seq 3 (no hole at seq 1!)");
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            let by_id = |id: u128| rows.iter().find(|r| r.command_id == cmd_id(id)).unwrap();
            assert!(by_id(21).ever_sent && by_id(21).status == OutboxStatus::Queued { ever_sent: true });
            assert!(by_id(22).ever_sent && by_id(22).status == OutboxStatus::Queued { ever_sent: true });
            assert!(!by_id(23).ever_sent && by_id(23).status == OutboxStatus::Queued { ever_sent: false });
            stx.commit().await.unwrap();
        }
    }

    #[tokio::test]
    async fn clock_heal_enforces_three_anti_spin_conditions_monotonic_clamp_and_resume_push() {
        let dir = tempdir().unwrap();
        let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
        let cfg = drift_cfg(5_000);
        let cas = LocalCasRegistry::new();
        for b in 10u8..=13 { register_mem_cas(&cas, b); }

        // 1) Anti-spin guard: when |local_now - est_server| >= MAX_CLOCK_DRIFT OR no progress condition (a)/(b)/(c) holds,
        //    run_clock_heal_restamp_tx MUST return ClockHealOutcome::NotEligible (zero spin-loop re-stamping!).
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            stx.base_write().update_sync_meta(&BaseSyncMetaState {
                server_id: None, cursor: TimelineCursor::Genesis, base_max_hlc: hlc(102_000, 5, 2),
            }).await.unwrap();
            stx.work_write().save_sync_state(&SyncRuntimeMetaState {
                hlc_watermark: hlc(102_000, 5, 2), clock_drift_paused: false,
                pending_server_pause_epoch: None, next_local_seq: LocalSeq::new(4),
            }).await.unwrap();
            // Stranded ever_sent == true drifted item with NO server pause epoch yet -> none of (a)/(b)/(c) can advance!
            stx.work_write().upsert_outbox_row(&outbox_row(10, 1, OutboxStatus::Queued { ever_sent: true }, hlc(200_000, 0, 1), 200_000, vec![], add_book(10, 10, "LockedPrefix"))).await.unwrap();

            // Clock not yet recovered (|120_000 - 100_000| = 20_000 >= 5_000) -> NotEligible.
            let unrecovered = run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(120_000), ts(100_000)).await.unwrap();
            assert_eq!(unrecovered, ClockHealOutcome::NotEligible);

            // Clock recovered (101_000 vs 100_000), BUT C10 is ever_sent==true (cannot be restamped!), epoch=None, watermark clean -> NotEligible!
            let no_progress = run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(101_000), ts(100_000)).await.unwrap();
            assert_eq!(no_progress, ClockHealOutcome::NotEligible);
            stx.commit().await.unwrap();
        }

        // 2A) Full 3-step Clock-Heal Re-stamp with local predecessor HLC lower-bound clamp (Rule D-7(5) Step ②):
        //     - C10 (seq 1, ever_sent=true, hlc=(103_000, 9, 1) > base_max_hlc (102_000, 5, 2) > local_now 101_000): immutable prefix!
        //     - C11 (seq 2, ever_sent=false, hlc=220_000, occ=220_000): drifted suffix root -> MUST clamp above C10.hlc!
        //     - C12 (seq 3, ever_sent=false, hlc=221_000, occ=221_000): HardPrecondition -> C11, OrderingBarrier -> C10
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let c10_hlc = hlc(103_000, 9, 1);
            stx.work_write().upsert_outbox_row(&outbox_row(10, 1, OutboxStatus::Queued { ever_sent: true }, c10_hlc, 103_000, vec![], add_book(10, 10, "PrefixFixed"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(11, 2, OutboxStatus::Queued { ever_sent: false }, hlc(220_000, 0, 1), 220_000, vec![], add_book(11, 11, "DriftedA"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(12, 3, OutboxStatus::Queued { ever_sent: false }, hlc(221_000, 0, 1), 221_000, vec![cmd_id(11)],
                LibraryCommand::SetBookTitle { book_id: book_id(11), title: title("DriftedA2") })).await.unwrap();
            stx.work_write().replace_outbox_deps(cmd_id(12), &[
                PersistedOutboxDep { parent_cmd_id: cmd_id(11), child_cmd_id: cmd_id(12), dep_kind: DepKind::HardPrecondition },
                PersistedOutboxDep { parent_cmd_id: cmd_id(10), child_cmd_id: cmd_id(12), dep_kind: DepKind::OrderingBarrier },
            ]).await.unwrap();
            stx.work_write().save_sync_state(&SyncRuntimeMetaState {
                hlc_watermark: hlc(221_000, 0, 1), clock_drift_paused: true,
                pending_server_pause_epoch: Some(PauseEpoch::new(4)), next_local_seq: LocalSeq::new(4),
            }).await.unwrap();

            let outcome = run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(101_000), ts(100_000)).await.unwrap();
            match outcome {
                ClockHealOutcome::Healed { restamped_count, resume_push_epoch, cleared_local_pause, rebase_outcome } => {
                    assert_eq!(restamped_count, 2);
                    assert_eq!(resume_push_epoch, Some(PauseEpoch::new(4)));
                    assert!(cleared_local_pause && rebase_outcome.is_some());
                    let frame = ClientWsFrame::ResumePush { pause_epoch: resume_push_epoch.unwrap() };
                    assert!(matches!(frame, ClientWsFrame::ResumePush { pause_epoch } if pause_epoch == PauseEpoch::new(4)));
                }
                ClockHealOutcome::NotEligible => panic!("expected ClockHealOutcome::Healed"),
            }

            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            let r10 = rows.iter().find(|r| r.command_id == cmd_id(10)).unwrap();
            let r11 = rows.iter().find(|r| r.command_id == cmd_id(11)).unwrap();
            let r12 = rows.iter().find(|r| r.command_id == cmd_id(12)).unwrap();
            assert_eq!(r10.hlc, c10_hlc, "prefix <= last_sent_idx MUST remain bit-for-bit immutable");
            assert!(r11.hlc > c10_hlc, "restamped HLC MUST be clamped above local predecessor C10.hlc (never rolled back!)");
            assert!(r12.hlc > r11.hlc, "restamped suffix HLC MUST stay strictly monotonic");
            assert_eq!(r11.envelope.occurred_at, ts(101_000), "future occurred_at clamped down to local_now_ms");
            assert_eq!(r12.envelope.occurred_at, ts(101_000), "OrderingBarrier C10 (103_000) must NOT raise occurred_at");
            let state_after = stx.work_write().load_sync_state().await.unwrap();
            assert_eq!(state_after.hlc_watermark, r12.hlc);
            assert!(!state_after.clock_drift_paused && state_after.pending_server_pause_epoch.is_none());
            stx.commit().await.unwrap();
        }

        // 2B) Without a higher local predecessor, restamped HLC MUST clamp above server base_max_hlc (104_000, 7, 2) > local_now (101_000).
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let server_floor = hlc(104_000, 7, 2);
            stx.work_write().delete_outbox_rows_chunked(&[cmd_id(10), cmd_id(11), cmd_id(12)], &cfg).await.unwrap();
            stx.base_write().update_sync_meta(&BaseSyncMetaState { server_id: None, cursor: TimelineCursor::Genesis, base_max_hlc: server_floor }).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(13, 4, OutboxStatus::Queued { ever_sent: false }, hlc(230_000, 0, 1), 230_000, vec![], add_book(13, 13, "BaseFloorClamp"))).await.unwrap();
            stx.work_write().save_sync_state(&SyncRuntimeMetaState {
                hlc_watermark: hlc(230_000, 0, 1), clock_drift_paused: true, pending_server_pause_epoch: None, next_local_seq: LocalSeq::new(5),
            }).await.unwrap();
            let out = run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(101_000), ts(100_000)).await.unwrap();
            assert!(matches!(out, ClockHealOutcome::Healed { restamped_count: 1, resume_push_epoch: None, cleared_local_pause: true, .. }));
            let r13 = stx.work_write().load_all_outbox_rows().await.unwrap().into_iter().find(|r| r.command_id == cmd_id(13)).unwrap();
            assert!(r13.hlc > server_floor, "restamped HLC MUST obey base_max_hlc lower bound when no higher local predecessor exists");
            stx.commit().await.unwrap();
        }
    }

    #[tokio::test]
    async fn clock_heal_boundaries_healthy_prefix_protection_past_occ_empty_suffix_and_retain_pause() {
        let dir = tempdir().unwrap();
        let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
        let cfg = drift_cfg(5_000); // MAX_CLOCK_DRIFT = 5_000ms
        let cas = LocalCasRegistry::new();
        for b in 30u8..=36 { register_mem_cas(&cas, b); }

        // 1) Bilateral strict `< MAX_CLOCK_DRIFT` boundary: |local_now - 100_000| == 5_000 (both 105_000 & 95_000) -> NotEligible;
        //    negative slow converged local_now == 95_001 (|95_001 - 100_000| = 4_999 < 5_000) -> Healed!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            stx.base_write().update_sync_meta(&BaseSyncMetaState {
                server_id: None, cursor: TimelineCursor::Genesis, base_max_hlc: hlc(94_000, 0, 2),
            }).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(30, 1, OutboxStatus::Queued { ever_sent: false }, hlc(220_000, 0, 1), 220_000, vec![], add_book(30, 30, "NegDrift"))).await.unwrap();
            stx.work_write().save_sync_state(&SyncRuntimeMetaState {
                hlc_watermark: hlc(220_000, 0, 1), clock_drift_paused: true,
                pending_server_pause_epoch: None, next_local_seq: LocalSeq::new(2),
            }).await.unwrap();

            assert_eq!(run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(105_000), ts(100_000)).await.unwrap(), ClockHealOutcome::NotEligible);
            assert_eq!(run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(95_000), ts(100_000)).await.unwrap(), ClockHealOutcome::NotEligible);
            let neg_ok = run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(95_001), ts(100_000)).await.unwrap();
            assert!(matches!(neg_ok, ClockHealOutcome::Healed { restamped_count: 1, cleared_local_pause: true, .. }));
            stx.work_write().delete_outbox_rows_chunked(&[cmd_id(30)], &cfg).await.unwrap();
            stx.commit().await.unwrap();
        }

        // 2) Step ①-② healthy unsent prefix (< k) protection + past valid occurred_at non-inflation + HardPrecondition floor:
        //    base_max_hlc = 102_600, local_now = 101_000, est_server = 100_000:
        //    - idx 0: C31 (ever_sent=true,  hlc=102_500, occ=102_500)
        //    - idx 1: C32 (ever_sent=false, hlc=102_600, occ=99_000)  -> healthy (< k, k = 2), MUST stay bit-for-bit intact!
        //    - idx 2: C33 (ever_sent=false, hlc=220_000, occ=90_000)  -> restamped; past occ 90_000 MUST NOT inflate to 101_000!
        //    - idx 3: C34 (ever_sent=false, hlc=103_000, occ=250_000, HardPrecondition -> C31) -> restamped; occ clamped to C31.occ (102_500)!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            let c32_orig = outbox_row(32, 2, OutboxStatus::Queued { ever_sent: false }, hlc(102_600, 0, 1), 99_000, vec![], add_book(32, 32, "HealthyUnsent"));
            stx.base_write().update_sync_meta(&BaseSyncMetaState {
                server_id: None, cursor: TimelineCursor::Genesis, base_max_hlc: hlc(102_600, 0, 2),
            }).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(31, 1, OutboxStatus::Queued { ever_sent: true }, hlc(102_500, 0, 1), 102_500, vec![], add_book(31, 31, "SentParent"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&c32_orig).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(33, 3, OutboxStatus::Queued { ever_sent: false }, hlc(220_000, 0, 1), 90_000, vec![], add_book(33, 33, "PastOccDrifted"))).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(34, 4, OutboxStatus::Queued { ever_sent: false }, hlc(103_000, 0, 1), 250_000, vec![cmd_id(31)],
                LibraryCommand::SetBookTitle { book_id: book_id(31), title: title("TailAfterParent") })).await.unwrap();
            stx.work_write().replace_outbox_deps(cmd_id(34), &[
                PersistedOutboxDep { parent_cmd_id: cmd_id(31), child_cmd_id: cmd_id(34), dep_kind: DepKind::HardPrecondition },
            ]).await.unwrap();
            stx.work_write().save_sync_state(&SyncRuntimeMetaState {
                hlc_watermark: hlc(220_000, 0, 1), clock_drift_paused: true,
                pending_server_pause_epoch: None, next_local_seq: LocalSeq::new(5),
            }).await.unwrap();

            let out = run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(101_000), ts(100_000)).await.unwrap();
            assert!(matches!(out, ClockHealOutcome::Healed { restamped_count: 2, cleared_local_pause: true, rebase_outcome: Some(_), .. }));
            let rows = stx.work_write().load_all_outbox_rows().await.unwrap();
            let by_id = |id: u128| rows.iter().find(|r| r.command_id == cmd_id(id)).unwrap();
            assert_eq!(by_id(32).hlc, c32_orig.hlc, "healthy unsent C32 (< k) MUST stay bit-for-bit untouched");
            assert_eq!(by_id(32).envelope, c32_orig.envelope);
            assert!(by_id(33).hlc > c32_orig.hlc);
            assert_eq!(by_id(33).envelope.occurred_at, ts(90_000), "past valid occurred_at (90_000) MUST NOT be pulled up to 101_000");
            assert!(by_id(34).hlc > by_id(33).hlc);
            assert_eq!(by_id(34).envelope.occurred_at, ts(102_500), "HardPrecondition parent C31 (102_500 > 101_000) sets exact floor");
            stx.work_write().delete_outbox_rows_chunked(&[cmd_id(31), cmd_id(32), cmd_id(33), cmd_id(34)], &cfg).await.unwrap();
            stx.commit().await.unwrap();
        }

        // 3) Step ③ empty restamp suffix skips Path ③ (`rebase_outcome: None`) when only watermark / pause_epoch needs clearing.
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            stx.base_write().update_sync_meta(&BaseSyncMetaState {
                server_id: None, cursor: TimelineCursor::Genesis, base_max_hlc: hlc(100_500, 0, 2),
            }).await.unwrap();
            stx.work_write().save_sync_state(&SyncRuntimeMetaState {
                hlc_watermark: hlc(250_000, 0, 1), clock_drift_paused: true,
                pending_server_pause_epoch: Some(PauseEpoch::new(5)), next_local_seq: LocalSeq::new(6),
            }).await.unwrap();

            let empty_heal = run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(101_000), ts(100_000)).await.unwrap();
            assert_eq!(
                empty_heal,
                ClockHealOutcome::Healed {
                    restamped_count: 0,
                    resume_push_epoch: Some(PauseEpoch::new(5)),
                    cleared_local_pause: true,
                    rebase_outcome: None,
                }
            );
            let st = stx.work_write().load_sync_state().await.unwrap();
            assert!(!st.clock_drift_paused && st.pending_server_pause_epoch.is_none());
            stx.commit().await.unwrap();
        }

        // 4) Step ③ retain `clock_drift_paused == true` branch:
        //    base_max_hlc = (110_000, 0, 2) > est_server (100_000) + MAX_CLOCK_DRIFT (5_000), local_now = 101_000.
        //    Unsent entry at 230_000 restamps to (110_000, 1, dev1), still > 105_000 with empty B_push -> cleared_local_pause == false!
        {
            let mut stx = ws.write_db_mut().begin_sync_write_tx().await.unwrap();
            stx.base_write().update_sync_meta(&BaseSyncMetaState {
                server_id: None, cursor: TimelineCursor::Genesis, base_max_hlc: hlc(110_000, 0, 2),
            }).await.unwrap();
            stx.work_write().upsert_outbox_row(&outbox_row(35, 6, OutboxStatus::Queued { ever_sent: false }, hlc(230_000, 0, 1), 230_000, vec![], add_book(35, 35, "StillOverFloor"))).await.unwrap();
            stx.work_write().save_sync_state(&SyncRuntimeMetaState {
                hlc_watermark: hlc(230_000, 0, 1), clock_drift_paused: true,
                pending_server_pause_epoch: None, next_local_seq: LocalSeq::new(7),
            }).await.unwrap();

            let out = run_clock_heal_restamp_tx(&mut stx, &cas, &cfg, dev_id(1), ts(101_000), ts(100_000)).await.unwrap();
            assert!(matches!(out, ClockHealOutcome::Healed { restamped_count: 1, resume_push_epoch: None, cleared_local_pause: false, rebase_outcome: Some(_) }));
            let r35 = stx.work_write().load_all_outbox_rows().await.unwrap().into_iter().find(|r| r.command_id == cmd_id(35)).unwrap();
            assert_eq!(r35.hlc, hlc(110_000, 1, 1));
            assert!(stx.work_write().load_sync_state().await.unwrap().clock_drift_paused, "clock_drift_paused MUST remain true when q_post still exceeds drift threshold");
            stx.commit().await.unwrap();
        }
    }
}
