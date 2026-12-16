#[cfg(test)]
mod tests {
    use std::{
        net::{IpAddr, Ipv4Addr, SocketAddr},
        num::{NonZeroU32, NonZeroUsize},
        path::PathBuf,
        sync::{Arc, atomic::{AtomicBool, Ordering}},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use shiro_crypto::{Argon2Params, JwtSigningKey, JwtVerifyingKey};
    use shiro_domain::{
        ChainHash, CommandId, DeviceId, GroupId, GroupName, SessionId, Timestamp, UserId,
    };
    use shiro_error_catalog::{CatalogMappedError, ErrorCode};
    use shiro_protocol::{
        CommandEnvelope, Hlc, LibraryCommand, NonZeroDuration, NonZeroServerSeq, PushBatchId,
        PushCommandAck, RawRuntimeConfig, ServerSeq, ServerWsFrame, TimelineCursor,
        ValidatedRuntimeConfig,
    };
    use shiro_sqlite_models::{ConnectionDrainBarrier, SqliteDriverConfig};
    use shiro_telemetry::{ProjectedWatermark, ServerLsmStore};
    use tempfile::TempDir;
    use tokio::sync::mpsc;
    use uuid::Uuid;
    use crate::{
        CasRegistry, CatchUpPlan, EpubIngestionLimits, PdfSandboxLimits, ServerError,
        ServerLoggingConfig, ServerRuntimeConfig, SubscribeSessionInput, UserLibraryActor,
        actor::catchup::plan_catchup_after_gate2,
        db::projection_db::{PinnedWatermarkAnchor, ProjectionReadPool},
    };

    fn u(n: u128) -> Uuid { Uuid::from_u128(0x0194_0000_0000_7000_8000_0000_0000_0000u128 | n) }

    fn raw_cfg(max_unacked: usize, lag_threshold: u64, drift_ms: u64) -> RawRuntimeConfig {
        RawRuntimeConfig {
            ui_diff_coalesce_window_ms: 80,
            idle_keepalive_min_ms: 25_000, idle_keepalive_max_ms: 30_000,
            active_reading_pulse_min_ms: 10_000, active_reading_pulse_max_ms: 15_000,
            ws_inbound_idle_timeout_ms: 60_000, cross_device_progress_query_timeout_ms: 1_500,
            progress_sample_debounce_min_ms: 1_500, progress_sample_debounce_max_ms: 2_000,
            sensor_aggregation_window_min_ms: 3_000, sensor_aggregation_window_max_ms: 5_000,
            relational_batch_chunk_size: 200, db_max_bind_params: 32_766,
            max_unacked_ever_sent: max_unacked, checkpoint_lag_threshold: lag_threshold,
            max_clock_drift_ms: drift_ms, actor_idle_hibernation_timeout_ms: 60_000,
            sandbox_task_timeout_ms: 10_000, sandbox_rotation_quota: 50,
        }
    }

    fn runtime_with_lag(lag_threshold: u64) -> ValidatedRuntimeConfig {
        ServerRuntimeConfig::validate_runtime_raw(raw_cfg(500, lag_threshold, 300_000)).unwrap()
    }

    fn make_cfg(root: PathBuf, max_unacked: usize, lag_threshold: u64, drift_ms: u64) -> Arc<ServerRuntimeConfig> {
        let key = [0x44u8; 32];
        Arc::new(ServerRuntimeConfig {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            data_root: root,
            runtime: ServerRuntimeConfig::validate_runtime_raw(raw_cfg(max_unacked, lag_threshold, drift_ms)).unwrap(),
            sqlite_driver: SqliteDriverConfig {
                busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000)).unwrap(),
                read_pool_max_connections: NonZeroUsize::new(4).unwrap(),
            },
            argon2: Argon2Params {
                memory_kib: NonZeroU32::new(1024).unwrap(),
                iterations: NonZeroU32::new(1).unwrap(),
                parallelism: NonZeroU32::new(1).unwrap(),
            },
            jwt_signing_key: JwtSigningKey::try_from_bytes(&key).unwrap(),
            jwt_verifying_key: JwtVerifyingKey::try_from_bytes(&key).unwrap(),
            access_token_ttl: NonZeroDuration::try_new(Duration::from_secs(900)).unwrap(),
            refresh_token_ttl: NonZeroDuration::try_new(Duration::from_secs(86_400)).unwrap(),
            epub_limits: EpubIngestionLimits {
                max_entry_bytes: NonZeroUsize::new(64 * 1024).unwrap(),
                max_total_bytes: NonZeroUsize::new(128 * 1024).unwrap(),
                max_concurrent_parses: NonZeroUsize::new(2).unwrap(),
            },
            pdf_limits: PdfSandboxLimits {
                max_workers: NonZeroUsize::new(1).unwrap(),
                idle_scale_down: NonZeroDuration::try_new(Duration::from_secs(30)).unwrap(),
            },
            actor_mailbox_capacity: NonZeroUsize::new(64).unwrap(),
            logging: ServerLoggingConfig::default(),
        })
    }

    fn group_env(n: u128, dev: DeviceId, wall_ms: u64) -> CommandEnvelope {
        CommandEnvelope {
            command_id: CommandId::from_uuid(u(0x600 + n)),
            precondition_cmd_ids: vec![],
            occurred_at: Timestamp::from_millis(wall_ms as i64),
            hlc: Hlc::new(wall_ms, 0, dev),
            command: LibraryCommand::CreateGroup {
                group_id: GroupId::from_uuid(u(0x200 + n)),
                name: GroupName::parse(format!("Group-{n}")).unwrap(),
                parent_id: None,
            },
        }
    }

    #[tokio::test]
    async fn gate0_budget_boundary_and_gate1_fencing_resets_drift_latch_without_affecting_peer_device() {
        let tmp = TempDir::new().unwrap();
        let drift_ms: u64 = 60_000;
        let cfg = make_cfg(tmp.path().to_path_buf(), 4, 1_000, drift_ms);
        let cas = Arc::new(CasRegistry::new());
        let uid = UserId::from_uuid(u(1));
        let did = DeviceId::from_uuid(u(2));
        let did2 = DeviceId::from_uuid(u(202));
        let s1 = SessionId::from_uuid(u(3));
        let s2 = SessionId::from_uuid(u(4));
        let s_peer = SessionId::from_uuid(u(5));

        let (actor, handle) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), cas).await.unwrap();
        let task = tokio::spawn(actor.run());

        // Subscribe with ever_sent_cmd_ids.len() == 5 > MAX_UNACKED_EVER_SENT (4) MUST be rejected!
        let (tx_over, _rx_over) = mpsc::channel(8);
        let over_ids: Vec<CommandId> = (1..=5).map(|i| CommandId::from_uuid(u(0x900 + i))).collect();
        let err_budget = handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: s1, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: over_ids, outbound_tx: tx_over,
        }).await.unwrap_err();
        assert!(matches!(err_budget, ServerError::ProtocolRejection { code: ErrorCode::SubscribeBudgetExceeded }));

        // Gate ③(b) (Rule D-8(2)): after_seq == 0 with non-empty event_id or chain_hash MUST reject TimelineDiverged!
        let (tx_g3a, _rx_g3a) = mpsc::channel(4);
        let err_g3_id = handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: s1, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: Some(CommandId::from_uuid(u(0x999))), after_chain_hash: None,
            ever_sent_cmd_ids: vec![], outbound_tx: tx_g3a,
        }).await.unwrap_err();
        assert!(matches!(err_g3_id, ServerError::ProtocolRejection { code: ErrorCode::TimelineDiverged }));

        let (tx_g3b, _rx_g3b) = mpsc::channel(4);
        let err_g3_hash = handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: s1, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: Some(ChainHash::from_bytes([0xAB; 32])),
            ever_sent_cmd_ids: vec![], outbound_tx: tx_g3b,
        }).await.unwrap_err();
        assert!(matches!(err_g3_hash, ServerError::ProtocolRejection { code: ErrorCode::TimelineDiverged }));

        // Exact boundary ever_sent_cmd_ids.len() == 4 == MAX_UNACKED_EVER_SENT MUST be accepted!
        let exact_budget_ids: Vec<CommandId> = (1..=4).map(|i| CommandId::from_uuid(u(0x910 + i))).collect();
        let (tx1, mut rx1) = mpsc::channel(16);
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: s1, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: exact_budget_ids, outbound_tx: tx1,
        }).await.unwrap();
        assert!(matches!(rx1.recv().await, Some(ServerWsFrame::CaughtUp { .. })));

        // Connect another device did2 (s_peer) on the same user -> MUST remain unaffected when did reconnects!
        let (tx_peer, mut rx_peer) = mpsc::channel(16);
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: s_peer, device_id: did2, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx_peer,
        }).await.unwrap();
        assert!(matches!(rx_peer.recv().await, Some(ServerWsFrame::CaughtUp { .. })));

        // Put s1 into drift_paused = true, pause_epoch == 1 via forward clock drift above real-time SystemTime::now().
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let _ = handle
            .push_batch(s1, did, PushBatchId::from_uuid(u(0xC00)), vec![group_env(90, did, now_ms + drift_ms + 120_000)])
            .await;
        let mut s1_paused = None;
        while let Ok(f) = rx1.try_recv() {
            if let ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms } = f {
                s1_paused = Some((pause_epoch, server_now_ms));
            }
        }
        let (s1_ep, s1_srv_now) = s1_paused.expect("s1 must enter ClockDriftPaused");
        assert_eq!(s1_ep.as_u64(), 1);
        assert!(
            s1_srv_now.as_millis() >= now_ms as i64 && s1_srv_now.as_millis() < (now_ms + drift_ms + 120_000) as i64,
            "ClockDriftPaused server_now_ms must reflect live effective_server_now_ms >= now_ms, got {s1_srv_now:?}",
        );

        // Gate ①: Reconnect same device did with s2 -> fences s1 AND resets drift_paused=false, pause_epoch=0!
        let (tx2, mut rx2) = mpsc::channel(16);
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: s2, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx2,
        }).await.unwrap();
        assert!(matches!(rx2.recv().await, Some(ServerWsFrame::CaughtUp { .. })));

        // Old session s1 must receive DeviceFenced or closed channel, and stale push from s1 MUST fail!
        let old_msg = rx1.recv().await;
        assert!(
            matches!(old_msg, None | Some(ServerWsFrame::ProtocolError { code: ErrorCode::DeviceFenced, fatal: true })),
            "expected DeviceFenced or disconnect on S1, got {old_msg:?}"
        );
        let stale_err = handle
            .push_batch(s1, did, PushBatchId::from_uuid(u(0xC01)), vec![group_env(1, did, 1_700_000_001_000)])
            .await
            .unwrap_err();
        assert_eq!(stale_err.error_code(), ErrorCode::DeviceFenced);

        // New session s2 MUST succeed push_batch directly WITHOUT ResumePush (drift latch reset to initial)!
        let ok_acks = handle
            .push_batch(s2, did, PushBatchId::from_uuid(u(0xC02)), vec![group_env(2, did, 1_700_000_002_000)])
            .await
            .unwrap();
        assert!(matches!(ok_acks[0], PushCommandAck::Accepted { server_seq, .. } if server_seq.get() == 1));

        // Peer device did2 MUST NOT be fenced: it receives ServerDelta and can push normally!
        let peer_delta = tokio::time::timeout(Duration::from_secs(2), rx_peer.recv()).await.unwrap().unwrap();
        assert!(matches!(peer_delta, ServerWsFrame::ServerDelta { server_seq, .. } if server_seq.get() == 1));
        let peer_acks = handle
            .push_batch(s_peer, did2, PushBatchId::from_uuid(u(0xC03)), vec![group_env(3, did2, 1_700_000_003_000)])
            .await
            .unwrap();
        assert!(matches!(peer_acks[0], PushCommandAck::Accepted { server_seq, .. } if server_seq.get() == 2));

        assert_eq!(handle.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = task.await;
    }

    #[tokio::test]
    async fn gate2_reverse_pin_gate3_o1_chain_verification_and_rule_d8_path_ab_boundary_matrix() {
        let tmp = TempDir::new().unwrap();
        let cfg = make_cfg(tmp.path().to_path_buf(), 500, 1_000, 300_000);
        let cas = Arc::new(CasRegistry::new());
        let uid = UserId::from_uuid(u(20));
        let did = DeviceId::from_uuid(u(21));
        let sid = SessionId::from_uuid(u(22));

        let (actor, handle) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        let actor_task = tokio::spawn(actor.run());
        let (tx, _rx) = mpsc::channel(64);
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx,
        }).await.unwrap();

        // Concurrent writer pushes 16 events while reader executes Gate ② pin_watermark_first.
        let done = Arc::new(AtomicBool::new(false));
        let done_w = Arc::clone(&done);
        let h_w = handle.clone();
        let writer = tokio::spawn(async move {
            let mut first_ack = None;
            for i in 1..=16u128 {
                let acks = h_w
                    .push_batch(sid, did, PushBatchId::from_uuid(u(0xD00 + i)), vec![group_env(100 + i, did, 1_700_000_000_000 + (i as u64) * 1000)])
                    .await
                    .unwrap();
                if i == 1 { first_ack = Some(acks[0].clone()); }
            }
            done_w.store(true, Ordering::Release);
            first_ack.unwrap()
        });

        let ro_barrier = ConnectionDrainBarrier::new();
        let proj_path = cfg.user_projection_db_path(uid);
        let rpool = ProjectionReadPool::open(&proj_path, &cfg.sqlite_driver, Arc::clone(&ro_barrier)).await.unwrap();
        let mut prev_k = 0u64;
        while !done.load(Ordering::Acquire) {
            let mut rh = rpool.checkout();
            let (anchor, ptx) = rh.begin_read_tx().await.unwrap().pin_watermark_first().await.unwrap();
            let k = match anchor.watermark {
                ProjectedWatermark::Genesis => 0,
                ProjectedWatermark::At { projected_seq, .. } => projected_seq.get(),
            };
            assert!(k >= prev_k, "projection watermark must be monotonic");
            prev_k = k;
            ptx.finish().await.unwrap();
            tokio::task::yield_now().await;
        }
        let first_ack = writer.await.unwrap();
        let (seq1, id1, hash1) = match first_ack {
            PushCommandAck::Accepted { command_id, server_seq, chain_hash, .. } => (server_seq, command_id, chain_hash),
            other => panic!("expected Accepted, got {other:?}"),
        };

        drop(rpool);
        ro_barrier.wait_zero().await;
        assert_eq!(handle.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = actor_task.await;

        let ro_barrier2 = ConnectionDrainBarrier::new();
        let rpool2 = ProjectionReadPool::open(&proj_path, &cfg.sqlite_driver, Arc::clone(&ro_barrier2)).await.unwrap();
        let lsm = ServerLsmStore::open(&cfg.user_lsm_dir(uid), uid).unwrap();

        // Gate ② exact reverse order: pin SQLite watermark FIRST, THEN take LSM snapshot!
        let mut rh2 = rpool2.checkout();
        let (anchor, ptx2) = rh2.begin_read_tx().await.unwrap().pin_watermark_first().await.unwrap();
        let lsm_snap = lsm.snapshot();
        let head = lsm_snap.head_seq().unwrap().as_u64();
        let k_val = match anchor.watermark {
            ProjectedWatermark::Genesis => 0,
            ProjectedWatermark::At { projected_seq, .. } => projected_seq.get(),
        };
        assert!(k_val <= head && head == 16);

        // Gate ③ matrix: after_seq > head, wrong chain_hash, wrong event_id -> TimelineDiverged.
        let now = Timestamp::from_millis(1_700_000_050_000);
        let err_ahead = plan_catchup_after_gate2(
            TimelineCursor::At { server_seq: NonZeroServerSeq::try_new(99).unwrap(), event_id: id1, chain_hash: hash1 },
            &[], anchor, &lsm_snap, &cas, &cfg.runtime, now,
        ).unwrap_err();
        assert_eq!(err_ahead.error_code(), ErrorCode::TimelineDiverged);

        let err_bad_hash = plan_catchup_after_gate2(
            TimelineCursor::At { server_seq: seq1, event_id: id1, chain_hash: ChainHash::from_bytes([0xEE; 32]) },
            &[], anchor, &lsm_snap, &cas, &cfg.runtime, now,
        ).unwrap_err();
        assert_eq!(err_bad_hash.error_code(), ErrorCode::TimelineDiverged);

        let err_bad_id = plan_catchup_after_gate2(
            TimelineCursor::At { server_seq: seq1, event_id: CommandId::from_uuid(u(0xFFF)), chain_hash: hash1 },
            &[], anchor, &lsm_snap, &cas, &cfg.runtime, now,
        ).unwrap_err();
        assert_eq!(err_bad_id.error_code(), ErrorCode::TimelineDiverged);

        // Rule D-8(3) exact Path A vs Path B split formula boundaries:
        // Path B iff K > after_seq && (after_seq == 0 || head_seq - after_seq > CHECKPOINT_LAG_THRESHOLD)
        let ev2 = lsm_snap.get_event(NonZeroServerSeq::try_new(2).unwrap()).unwrap().unwrap();
        let ev3 = lsm_snap.get_event(NonZeroServerSeq::try_new(3).unwrap()).unwrap().unwrap();
        let ev5 = lsm_snap.get_event(NonZeroServerSeq::try_new(5).unwrap()).unwrap().unwrap();
        let ev16 = lsm_snap.get_event(NonZeroServerSeq::try_new(16).unwrap()).unwrap().unwrap();
        let head_cursor_16 = TimelineCursor::At {
            server_seq: ev16.server_seq,
            event_id: ev16.event_id,
            chain_hash: ev16.chain_hash,
        };
        let anchor_k0 = PinnedWatermarkAnchor { watermark: ProjectedWatermark::Genesis, max_hlc: Hlc::ZERO };
        let anchor_k2 = PinnedWatermarkAnchor {
            watermark: ProjectedWatermark::At { projected_seq: ev2.server_seq, projected_chain_hash: ev2.chain_hash },
            max_hlc: ev2.envelope.hlc,
        };
        let anchor_k5 = PinnedWatermarkAnchor {
            watermark: ProjectedWatermark::At { projected_seq: ev5.server_seq, projected_chain_hash: ev5.chain_hash },
            max_hlc: ev5.envelope.hlc,
        };
        let cursor_1 = TimelineCursor::At { server_seq: seq1, event_id: id1, chain_hash: hash1 };
        let cursor_2 = TimelineCursor::At { server_seq: ev2.server_seq, event_id: ev2.event_id, chain_hash: ev2.chain_hash };
        let cursor_3 = TimelineCursor::At { server_seq: ev3.server_seq, event_id: ev3.event_id, chain_hash: ev3.chain_hash };

        // ① New device (after_seq == 0) with K = 2 > 0 & head_seq = 16 <= lag_threshold = 1_000 -> Path B!
        let p_new_dev = plan_catchup_after_gate2(
            TimelineCursor::Genesis, &[], anchor_k2, &lsm_snap, &cas, &runtime_with_lag(1_000), now,
        ).unwrap();
        match p_new_dev {
            CatchUpPlan::PathBPrefixCheckpoint {
                checkpoint_seq,
                event_id_k,
                chain_hash_k,
                max_hlc_k,
                head_cursor,
                reconciled_commands,
                historical_cas_manifests,
                server_now_ms,
            } => {
                assert_eq!(checkpoint_seq, ev2.server_seq);
                assert_eq!(event_id_k, ev2.event_id);
                assert_eq!(chain_hash_k, ev2.chain_hash);
                assert_eq!(max_hlc_k, ev2.envelope.hlc);
                assert_eq!(head_cursor, head_cursor_16);
                assert!(reconciled_commands.is_empty());
                assert!(historical_cas_manifests.is_empty());
                assert_eq!(server_now_ms, now);
            }
            other => panic!("expected PathBPrefixCheckpoint(K=2), got {other:?}"),
        }

        // ② after_seq == 0 with K == 0 (Genesis) & lag_threshold == 0 -> Path A!
        let p_k0 = plan_catchup_after_gate2(
            TimelineCursor::Genesis, &[], anchor_k0, &lsm_snap, &cas, &runtime_with_lag(0), now,
        ).unwrap();
        assert_eq!(
            p_k0,
            CatchUpPlan::PathAIncremental {
                after_cursor: TimelineCursor::Genesis,
                head_cursor: head_cursor_16,
                server_now_ms: now,
            },
        );

        // ③ K <= after_seq (K = 2, after_seq = 2 and K = 2, after_seq = 3) with huge lag > lag_threshold(1) -> Path A!
        let p_k_eq = plan_catchup_after_gate2(
            cursor_2, &[], anchor_k2, &lsm_snap, &cas, &runtime_with_lag(1), now,
        ).unwrap();
        assert_eq!(
            p_k_eq,
            CatchUpPlan::PathAIncremental {
                after_cursor: cursor_2,
                head_cursor: head_cursor_16,
                server_now_ms: now,
            },
        );
        let p_k_lt = plan_catchup_after_gate2(
            cursor_3, &[], anchor_k2, &lsm_snap, &cas, &runtime_with_lag(1), now,
        ).unwrap();
        assert_eq!(
            p_k_lt,
            CatchUpPlan::PathAIncremental {
                after_cursor: cursor_3,
                head_cursor: head_cursor_16,
                server_now_ms: now,
            },
        );

        // ④ Exact lag threshold equality vs +1 (head_seq = 16, after_seq = 1 -> lag = 15, K = 5 > 1):
        //    lag == 15 (== lag_threshold) -> Path A; lag == 15 > 14 (lag_threshold) -> Path B!
        let p_lag_eq = plan_catchup_after_gate2(
            cursor_1, &[], anchor_k5, &lsm_snap, &cas, &runtime_with_lag(15), now,
        ).unwrap();
        assert_eq!(
            p_lag_eq,
            CatchUpPlan::PathAIncremental {
                after_cursor: cursor_1,
                head_cursor: head_cursor_16,
                server_now_ms: now,
            },
        );
        let p_lag_gt = plan_catchup_after_gate2(
            cursor_1, &[], anchor_k5, &lsm_snap, &cas, &runtime_with_lag(14), now,
        ).unwrap();
        match p_lag_gt {
            CatchUpPlan::PathBPrefixCheckpoint {
                checkpoint_seq,
                event_id_k,
                chain_hash_k,
                max_hlc_k,
                head_cursor,
                reconciled_commands,
                historical_cas_manifests,
                server_now_ms,
            } => {
                assert_eq!(checkpoint_seq, ev5.server_seq);
                assert_eq!(event_id_k, ev5.event_id);
                assert_eq!(chain_hash_k, ev5.chain_hash);
                assert_eq!(max_hlc_k, ev5.envelope.hlc);
                assert_eq!(head_cursor, head_cursor_16);
                assert!(reconciled_commands.is_empty());
                assert!(historical_cas_manifests.is_empty());
                assert_eq!(server_now_ms, now);
            }
            other => panic!("expected PathBPrefixCheckpoint(K=5), got {other:?}"),
        }

        ptx2.finish().await.unwrap();
        drop(lsm_snap);
        lsm.close_and_drain().unwrap();
        drop(rh2);
        drop(rpool2);
        ro_barrier2.wait_zero().await;
    }
}
