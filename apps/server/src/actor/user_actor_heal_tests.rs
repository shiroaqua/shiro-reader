#[cfg(test)]
mod tests {
    use std::{
        io::Cursor,
        net::{IpAddr, Ipv4Addr, SocketAddr},
        num::{NonZeroU32, NonZeroUsize},
        path::{Path, PathBuf},
        sync::Arc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use shiro_book_container::{CasDir, CasLayout, CasRegistryInsert, StagedCasFile};
    use shiro_crypto::{
        Argon2Params, JwtSigningKey, JwtVerifyingKey, compute_chain_step_bytes,
        compute_genesis_chain_hash,
    };
    use shiro_domain::{
        ArchiveState, BookAuthor, BookId, BookLanguage, BookProgression, BookTitle, BookType,
        BookmarkId, BookmarkLabel, BookmarkLocator, ChainHash, CommandId, ContentHash, DeviceId,
        DeviceModel, FileSize, GroupId, GroupName, GroupSnapshot, HighlightAppearance,
        HighlightColor, HighlightLocator, NormalizedRect, PageCount, PdfDestination, PdfPageRects,
        PdfSelectionTarget, SectionKey, ServerId, SessionId, SpanId, SpanQuote, TagColor, TagId,
        TagName, TagValue, TagValueRule, Timestamp, UserId,
    };
    use shiro_error_catalog::ErrorCode;
    use shiro_protocol::{
        AppliedCommandReceipt, BookMetadataFieldPatch, ClientPlatform, CommandEnvelope, Hlc,
        LibraryCommand, NonZeroDuration, NonZeroServerSeq, PauseEpoch, PushBatchId, PushCommandAck,
        RawRuntimeConfig, ServerSeq, ServerWsFrame, SnapshotChunkPayload, TimelineCursor, Tombstone,
    };
    use shiro_sqlite_models::SqliteDriverConfig;
    use shiro_sync_kernel::{
        DomainSliceSnapshot, HlcDelta, SliceMutation, StateTransitionEffect, TombstoneDelta,
    };
    use shiro_telemetry::{
        AuthoritativeEventBatch, BookCatalogSnapshotRecord, ProjectedWatermark, ServerEventRecord,
        ServerLsmStore,
    };
    use tempfile::TempDir;
    use tokio::sync::mpsc;
    use uuid::Uuid;
    use crate::{
        ActorManagerActor, CasRegistry, EpubIngestionLimits, PdfSandboxLimits, ServerLoggingConfig,
        ServerRuntimeConfig, SubscribeSessionInput, UserLibraryActor,
        db::projection_db::{ProjectionReadPool, ProjectionWriteDb},
    };

    fn u(n: u128) -> Uuid { Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0000u128 | n) }

    fn make_cfg(root: PathBuf, hib_ms: u64, drift_ms: u64) -> Arc<ServerRuntimeConfig> {
        let key = [0x33u8; 32];
        let raw = RawRuntimeConfig {
            ui_diff_coalesce_window_ms: 80,
            idle_keepalive_min_ms: 25_000, idle_keepalive_max_ms: 30_000,
            active_reading_pulse_min_ms: 10_000, active_reading_pulse_max_ms: 15_000,
            ws_inbound_idle_timeout_ms: 60_000, cross_device_progress_query_timeout_ms: 1_500,
            progress_sample_debounce_min_ms: 1_500, progress_sample_debounce_max_ms: 2_000,
            sensor_aggregation_window_min_ms: 3_000, sensor_aggregation_window_max_ms: 5_000,
            relational_batch_chunk_size: 200, db_max_bind_params: 32_766,
            max_unacked_ever_sent: 500, checkpoint_lag_threshold: 1_000, max_clock_drift_ms: drift_ms,
            actor_idle_hibernation_timeout_ms: hib_ms, sandbox_task_timeout_ms: 10_000, sandbox_rotation_quota: 50,
        };
        Arc::new(ServerRuntimeConfig {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            data_root: root,
            runtime: ServerRuntimeConfig::validate_runtime_raw(raw).unwrap(),
            sqlite_driver: SqliteDriverConfig {
                busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000)).unwrap(),
                read_pool_max_connections: NonZeroUsize::new(2).unwrap(),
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

    fn make_env(n: u128, dev: DeviceId, wall_ms: u64, command: LibraryCommand) -> CommandEnvelope {
        CommandEnvelope {
            command_id: CommandId::from_uuid(u(0x600 + n)),
            precondition_cmd_ids: vec![],
            occurred_at: Timestamp::from_millis(wall_ms as i64),
            hlc: Hlc::new(wall_ms, 0, dev),
            command,
        }
    }

    fn group_env(n: u128, dev: DeviceId, wall_ms: u64, name: &str, parent_id: Option<GroupId>) -> CommandEnvelope {
        make_env(
            n, dev, wall_ms,
            LibraryCommand::CreateGroup {
                group_id: GroupId::from_uuid(u(0x200 + n)),
                name: GroupName::parse(name.into()).unwrap(),
                parent_id,
            },
        )
    }

    fn register_cas_blob(root: &Path, cas: &CasRegistry, bt: BookType, payload: &[u8]) -> (ContentHash, FileSize) {
        let cas_dir = CasDir::open_or_create(root.join("cas"), CasLayout::Sharded).unwrap();
        let staging = root.join("cas_staging");
        std::fs::create_dir_all(&staging).unwrap();
        let sz = FileSize::try_new(payload.len() as u64).unwrap();
        let mut cur = Cursor::new(payload);
        let tok = StagedCasFile::stage_from_payload(&staging, bt, sz, &mut cur)
            .unwrap()
            .fsync_data()
            .unwrap()
            .promote_noreplace_and_sync_dir(&cas_dir)
            .unwrap();
        cas.register_committed(&tok);
        (tok.content_hash(), sz)
    }

    async fn read_projection_state(proj_path: &Path, cfg: &ServerRuntimeConfig) -> (ProjectedWatermark, Vec<SnapshotChunkPayload>) {
        let ro_barrier = shiro_sqlite_models::ConnectionDrainBarrier::new();
        let rpool = ProjectionReadPool::open(proj_path, &cfg.sqlite_driver, Arc::clone(&ro_barrier)).await.unwrap();
        let mut rh = rpool.checkout();
        let (anchor, mut ptx) = rh.begin_read_tx().await.unwrap().pin_watermark_first().await.unwrap();
        let chunks = ptx.export_snapshot_chunks(&cfg.runtime).await.unwrap();
        ptx.finish().await.unwrap();
        drop((rh, rpool));
        ro_barrier.wait_zero().await;
        (anchor.watermark, chunks)
    }

    #[tokio::test]
    async fn user_actor_two_step_commit_idempotent_push_and_drift_latch_batch_zero_write() {
        let tmp = TempDir::new().unwrap();
        let drift_ms: u64 = 60_000;
        let cfg = make_cfg(tmp.path().to_path_buf(), 60_000, drift_ms);
        let cas = Arc::new(CasRegistry::new());
        let uid = UserId::from_uuid(u(1));
        let did = DeviceId::from_uuid(u(2));
        let sid = SessionId::from_uuid(u(3));

        let (actor, handle) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        let task = tokio::spawn(actor.run());

        handle.register_device(did, DeviceModel::parse("Linux".into()).unwrap(), ClientPlatform::Linux, Timestamp::from_millis(1_700_000_000_000)).await.unwrap();
        let (out_tx, mut out_rx) = mpsc::channel::<ServerWsFrame>(32);
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: out_tx,
        }).await.unwrap();
        let _caught = out_rx.recv().await.unwrap();

        // Step ① + Step ② commit + idempotent replay of same CommandId preserves exact server_seq!
        let env1 = group_env(1, did, 1_700_000_001_000, "Shelf Alpha", None);
        let acks1 = handle.push_batch(sid, did, PushBatchId::from_uuid(u(0xC01)), vec![env1.clone()]).await.unwrap();
        assert_eq!(acks1.len(), 1);
        let seq1 = match &acks1[0] {
            PushCommandAck::Accepted { server_seq, .. } => *server_seq,
            other => panic!("expected Accepted, got {other:?}"),
        };
        assert_eq!(seq1.get(), 1);
        let acks_dup = handle.push_batch(sid, did, PushBatchId::from_uuid(u(0xC02)), vec![env1]).await.unwrap();
        assert_eq!(acks_dup, acks1, "idempotent replay must return identical receipt without bumping seq");

        // Rule D-7(3) mixed batch [healthy, drifted] against real-time SystemTime::now():
        // MUST reject WHOLE batch with ZERO writes (head_seq stays 1) and report live server_now_ms!
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let healthy_mixed = group_env(2, did, now_ms, "Must Not Commit", None);
        let drifted = group_env(3, did, now_ms + drift_ms + 120_000, "Future Group", None);
        let mixed_res = handle.push_batch(sid, did, PushBatchId::from_uuid(u(0xC03)), vec![healthy_mixed, drifted]).await;
        if let Ok(acks) = mixed_res {
            assert!(acks.is_empty(), "mixed drifted batch must commit zero commands");
        }
        let mut paused_info = None;
        while let Ok(frame) = out_rx.try_recv() {
            if let ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms } = frame {
                paused_info = Some((pause_epoch, server_now_ms));
            }
        }
        let (ep1, srv_now1) = paused_info.expect("drifted batch must emit ClockDriftPaused");
        assert_eq!(ep1.as_u64(), 1);
        assert!(
            srv_now1.as_millis() >= now_ms as i64 && srv_now1.as_millis() < (now_ms + drift_ms + 120_000) as i64,
            "ClockDriftPaused server_now_ms must reflect live effective_server_now_ms >= now_ms, got {srv_now1:?}",
        );

        // While drift_paused == true, subsequent healthy Push MUST be dropped with ZERO writes & NO extra pause_epoch!
        let healthy_while_paused = group_env(4, did, now_ms, "Dropped While Paused", None);
        let paused_res = handle.push_batch(sid, did, PushBatchId::from_uuid(u(0xC04)), vec![healthy_while_paused]).await;
        if let Ok(acks) = paused_res {
            assert!(acks.is_empty(), "Push while drift_paused == true must commit zero commands");
        }
        while let Ok(frame) = out_rx.try_recv() {
            assert!(
                !matches!(frame, ServerWsFrame::ClockDriftPaused { .. }),
                "drift_paused session must silently drop Push without bumping pause_epoch",
            );
        }

        // Stale PauseEpoch fails resume_push; exact ep1 unlocks session and next healthy push (at live now_ms) gets server_seq == 2!
        assert!(!handle.resume_push(sid, did, PauseEpoch::ZERO).await.unwrap());
        assert!(handle.resume_push(sid, did, ep1).await.unwrap());

        let after_resume = group_env(5, did, now_ms, "Post Resume Group", None);
        let acks_post = handle.push_batch(sid, did, PushBatchId::from_uuid(u(0xC05)), vec![after_resume]).await.unwrap();
        assert_eq!(acks_post.len(), 1);
        match &acks_post[0] {
            PushCommandAck::Accepted { server_seq, .. } => {
                assert_eq!(server_seq.get(), 2, "proves mixed drifted batch & paused push performed ZERO writes");
            }
            other => panic!("expected Accepted(seq=2), got {other:?}"),
        }

        // Second forward drift MUST increment pause_epoch to 2 with monotonic live server_now_ms >= now_ms.
        let drifted2 = group_env(6, did, now_ms + drift_ms + 240_000, "Second Future Drift", None);
        let _ = handle.push_batch(sid, did, PushBatchId::from_uuid(u(0xC06)), vec![drifted2]).await;
        let mut paused_info2 = None;
        while let Ok(frame) = out_rx.try_recv() {
            if let ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms } = frame {
                paused_info2 = Some((pause_epoch, server_now_ms));
            }
        }
        let (ep2, srv_now2) = paused_info2.expect("second forward drift must emit ClockDriftPaused");
        assert_eq!(ep2.as_u64(), 2);
        assert!(
            srv_now2.as_millis() >= now_ms as i64 && srv_now2.as_millis() >= srv_now1.as_millis(),
            "second ClockDriftPaused server_now_ms must be monotonic and >= now_ms, got {srv_now2:?}",
        );
        assert!(
            srv_now2.as_millis() < (now_ms + drift_ms + 240_000) as i64,
            "second ClockDriftPaused server_now_ms must not echo client drifted clock, got {srv_now2:?}",
        );
        assert!(handle.resume_push(sid, did, ep2).await.unwrap());

        assert_eq!(handle.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = task.await;
    }

    #[tokio::test]
    async fn rule_d9_add_book_cas_gate_authoritative_catalog_snapshots_and_peer_delta_broadcast() {
        let tmp = TempDir::new().unwrap();
        let cfg = make_cfg(tmp.path().to_path_buf(), 60_000, 300_000);
        let cas = Arc::new(CasRegistry::new());
        let uid = UserId::from_uuid(u(20));
        let did1 = DeviceId::from_uuid(u(21));
        let did2 = DeviceId::from_uuid(u(22));
        let sid1 = SessionId::from_uuid(u(23));
        let sid2 = SessionId::from_uuid(u(24));

        let (actor, handle) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        let task = tokio::spawn(actor.run());

        let (tx1, mut rx1) = mpsc::channel::<ServerWsFrame>(64);
        let (tx2, mut rx2) = mpsc::channel::<ServerWsFrame>(64);
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid1, device_id: did1, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx1,
        }).await.unwrap();
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid2, device_id: did2, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx2,
        }).await.unwrap();
        assert!(matches!(rx1.recv().await.unwrap(), ServerWsFrame::CaughtUp { .. }));
        assert!(matches!(rx2.recv().await.unwrap(), ServerWsFrame::CaughtUp { .. }));

        // 1) AddBook rejected with AssetNotInCas when absent OR when (book_type, file_size) mismatches; head_seq stays 0!
        let missing_hash = ContentHash::from_bytes([0x44; 32]);
        let (h1, sz1) = register_cas_blob(tmp.path(), &cas, BookType::Pdf, b"%PDF-1.4 book-one-cas-bytes");
        let (h2, sz2) = register_cas_blob(tmp.path(), &cas, BookType::Pdf, b"%PDF-1.4 book-two-cas-bytes-extended");
        let bad_missing = make_env(101, did1, 1_700_000_001_000, LibraryCommand::AddBook {
            book_id: BookId::from_uuid(u(0x101)), file_hash: missing_hash, book_type: BookType::Pdf,
            file_size: FileSize::try_new(100).unwrap(), page_count: PageCount::new(10),
            title: BookTitle::parse("Ghost".into()).unwrap(), group_id: None,
        });
        let bad_size = make_env(102, did1, 1_700_000_001_100, LibraryCommand::AddBook {
            book_id: BookId::from_uuid(u(0x102)), file_hash: h1, book_type: BookType::Pdf,
            file_size: FileSize::try_new(sz1.as_u64() + 1).unwrap(), page_count: PageCount::new(10),
            title: BookTitle::parse("Wrong Size".into()).unwrap(), group_id: None,
        });
        let bad_type = make_env(103, did1, 1_700_000_001_200, LibraryCommand::AddBook {
            book_id: BookId::from_uuid(u(0x103)), file_hash: h1, book_type: BookType::Epub,
            file_size: sz1, page_count: PageCount::new(10),
            title: BookTitle::parse("Wrong Type".into()).unwrap(), group_id: None,
        });
        let rej_acks = handle.push_batch(sid1, did1, PushBatchId::from_uuid(u(0xC20)), vec![bad_missing, bad_size, bad_type]).await.unwrap();
        assert_eq!(rej_acks.len(), 3);
        for ack in &rej_acks {
            assert!(matches!(ack, PushCommandAck::Rejected { code: ErrorCode::AssetNotInCas, .. }), "expected AssetNotInCas, got {ack:?}");
        }

        // 2) Add two same-title books in same root group -> Rule G-7 disambiguates b2 to "Dune (1)"!
        let b1 = BookId::from_uuid(u(0x111));
        let b2 = BookId::from_uuid(u(0x112));
        let add_b1 = make_env(104, did1, 1_700_000_002_000, LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Pdf, file_size: sz1,
            page_count: PageCount::new(100), title: BookTitle::parse("Dune".into()).unwrap(), group_id: None,
        });
        let ack_b1 = handle.push_batch(sid1, did1, PushBatchId::from_uuid(u(0xC21)), vec![add_b1]).await.unwrap();
        match &ack_b1[0] {
            PushCommandAck::Accepted { server_seq, .. } => assert_eq!(server_seq.get(), 1, "rejected AddBooks must not bump head_seq"),
            other => panic!("expected Accepted(seq=1), got {other:?}"),
        }
        // Peer device did2 MUST receive realtime ServerDelta for seq=1!
        let peer_delta = tokio::time::timeout(Duration::from_secs(2), rx2.recv()).await.unwrap().unwrap();
        assert!(matches!(peer_delta, ServerWsFrame::ServerDelta { server_seq, .. } if server_seq.get() == 1));

        // Add b2 (same title -> "Dune (1)"), update metadata (authors + language), send stale SetBookTitle (absorbed), then DeleteBook(b2).
        let add_b2 = make_env(105, did1, 1_700_000_003_000, LibraryCommand::AddBook {
            book_id: b2, file_hash: h2, book_type: BookType::Pdf, file_size: sz2,
            page_count: PageCount::new(200), title: BookTitle::parse("Dune".into()).unwrap(), group_id: None,
        });
        let set_authors = make_env(106, did1, 1_700_000_004_000, LibraryCommand::SetBookMetadata {
            book_id: b2, patch: BookMetadataFieldPatch::Authors(vec![BookAuthor::parse("Frank Herbert".into()).unwrap()]),
        });
        let set_lang = make_env(107, did1, 1_700_000_004_500, LibraryCommand::SetBookMetadata {
            book_id: b2, patch: BookMetadataFieldPatch::Language(Some(BookLanguage::parse("en".into()).unwrap())),
        });
        let stale_title = make_env(108, did1, 1_700_000_001_500, LibraryCommand::SetBookTitle {
            book_id: b2, title: BookTitle::parse("Stale Must Be Absorbed".into()).unwrap(),
        });
        let del_b2 = make_env(109, did1, 1_700_000_005_000, LibraryCommand::DeleteBook { book_id: b2 });
        let batch_acks = handle.push_batch(
            sid1, did1, PushBatchId::from_uuid(u(0xC22)),
            vec![add_b2, set_authors, set_lang, stale_title, del_b2],
        ).await.unwrap();
        assert_eq!(batch_acks.len(), 5);
        for ack in &batch_acks {
            assert!(matches!(ack, PushCommandAck::Accepted { .. }), "expected Accepted, got {ack:?}");
        }

        // Post-DeleteBook higher-HLC mutations on deleted b2 (State ② DeleteWinsAbsorbed) MUST neither
        // remove nor overwrite/pollute b2's preserved ks_book_catalog_snapshots entry.
        let post_del_title = make_env(110, did1, 1_700_000_006_000, LibraryCommand::SetBookTitle {
            book_id: b2, title: BookTitle::parse("PostDeleteMustNotPollute".into()).unwrap(),
        });
        let post_del_authors = make_env(111, did1, 1_700_000_006_500, LibraryCommand::SetBookMetadata {
            book_id: b2,
            patch: BookMetadataFieldPatch::Authors(vec![BookAuthor::parse("Polluted Author".into()).unwrap()]),
        });
        let post_del_acks = handle.push_batch(
            sid1, did1, PushBatchId::from_uuid(u(0xC23)),
            vec![post_del_title, post_del_authors],
        ).await.unwrap();
        assert_eq!(post_del_acks.len(), 2);
        for ack in &post_del_acks {
            assert!(matches!(ack, PushCommandAck::Accepted { .. }), "expected Accepted(DeleteWinsAbsorbed), got {ack:?}");
        }

        // Non-AddBook command (`MoveBook`, carrying no title field) triggering Rule G-7 same-group collision:
        // (a) mover yields to "Orbit (1)"; (b) preemptor bumps existing bystander to "Nova (1)".
        // Both MUST refresh ks_book_catalog_snapshots strictly from post-adjudication authoritative live rows!
        let g_move = GroupId::from_uuid(u(0x220));
        let g_pre = GroupId::from_uuid(u(0x221));
        let b_occ = BookId::from_uuid(u(0x113));
        let b_move = BookId::from_uuid(u(0x114));
        let b_pre = BookId::from_uuid(u(0x115));
        let b_by = BookId::from_uuid(u(0x116));
        let move_acks = handle.push_batch(
            sid1, did1, PushBatchId::from_uuid(u(0xC24)),
            vec![
                make_env(112, did1, 1_700_000_007_000, LibraryCommand::CreateGroup {
                    group_id: g_move, name: GroupName::parse("OrbitShelf".into()).unwrap(), parent_id: None,
                }),
                make_env(113, did1, 1_700_000_007_100, LibraryCommand::CreateGroup {
                    group_id: g_pre, name: GroupName::parse("NovaShelf".into()).unwrap(), parent_id: None,
                }),
                make_env(114, did1, 1_700_000_007_200, LibraryCommand::AddBook {
                    book_id: b_pre, file_hash: h1, book_type: BookType::Pdf, file_size: sz1,
                    page_count: PageCount::new(50), title: BookTitle::parse("Nova".into()).unwrap(), group_id: None,
                }),
                make_env(115, did1, 1_700_000_007_500, LibraryCommand::AddBook {
                    book_id: b_occ, file_hash: h1, book_type: BookType::Pdf, file_size: sz1,
                    page_count: PageCount::new(60), title: BookTitle::parse("Orbit".into()).unwrap(), group_id: Some(g_move),
                }),
                make_env(116, did1, 1_700_000_007_600, LibraryCommand::AddBook {
                    book_id: b_by, file_hash: h2, book_type: BookType::Pdf, file_size: sz2,
                    page_count: PageCount::new(70), title: BookTitle::parse("Nova".into()).unwrap(), group_id: Some(g_pre),
                }),
                make_env(117, did1, 1_700_000_008_000, LibraryCommand::AddBook {
                    book_id: b_move, file_hash: h2, book_type: BookType::Pdf, file_size: sz2,
                    page_count: PageCount::new(80), title: BookTitle::parse("Orbit".into()).unwrap(), group_id: None,
                }),
                make_env(118, did1, 1_700_000_008_500, LibraryCommand::MoveBook {
                    book_id: b_move, group_id: Some(g_move),
                }),
                make_env(119, did1, 1_700_000_009_000, LibraryCommand::MoveBook {
                    book_id: b_pre, group_id: Some(g_pre),
                }),
            ],
        ).await.unwrap();
        assert_eq!(move_acks.len(), 8);
        for ack in &move_acks {
            assert!(matches!(ack, PushCommandAck::Accepted { .. }), "expected Accepted, got {ack:?}");
        }

        assert_eq!(handle.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = task.await;

        // Inspect ServerLsmStore ks_book_catalog_snapshots: MUST reflect post-adjudication authoritative state & survive DeleteBook!
        let lsm = ServerLsmStore::open(&cfg.user_lsm_dir(uid), uid).unwrap();
        let snap = lsm.snapshot();
        let cat_b1 = snap.get_book_catalog_snapshot(b1).unwrap().expect("b1 catalog snapshot must exist");
        assert_eq!(cat_b1.title_snapshot.as_str(), "Dune");
        assert_eq!(cat_b1.file_hash, h1);
        assert_eq!(cat_b1.book_type, BookType::Pdf);

        let cat_b2 = snap.get_book_catalog_snapshot(b2).unwrap().expect("deleted b2 catalog snapshot MUST persist permanently");
        assert_eq!(cat_b2.title_snapshot.as_str(), "Dune (1)", "snapshot must reflect Rule G-7 disambiguated title and ignore stale & post-delete SetBookTitle");
        assert_eq!(cat_b2.authors_snapshot, vec![BookAuthor::parse("Frank Herbert".into()).unwrap()], "post-delete SetBookMetadata must not pollute deleted snapshot");
        assert_eq!(cat_b2.language, Some(BookLanguage::parse("en".into()).unwrap()));
        assert_eq!(cat_b2.file_hash, h2);

        let cat_b_occ = snap.get_book_catalog_snapshot(b_occ).unwrap().expect("b_occ catalog snapshot must exist");
        assert_eq!(cat_b_occ.title_snapshot.as_str(), "Orbit");
        let cat_b_move = snap.get_book_catalog_snapshot(b_move).unwrap().expect("b_move catalog snapshot must exist");
        assert_eq!(
            cat_b_move.title_snapshot.as_str(),
            "Orbit (1)",
            "MoveBook Rule G-7 collision must refresh ks_book_catalog_snapshots from authoritative post-adjudication row"
        );
        let cat_b_pre = snap.get_book_catalog_snapshot(b_pre).unwrap().expect("b_pre catalog snapshot must exist");
        assert_eq!(cat_b_pre.title_snapshot.as_str(), "Nova");
        let cat_b_by = snap.get_book_catalog_snapshot(b_by).unwrap().expect("b_by catalog snapshot must exist");
        assert_eq!(
            cat_b_by.title_snapshot.as_str(),
            "Nova (1)",
            "MoveBook bystander cascade must refresh bystander ks_book_catalog_snapshots from authoritative row"
        );
        drop(snap);
        lsm.close_and_drain().unwrap();
    }

    #[tokio::test]
    async fn rule_d9_fault_injected_wake_skew_heals_catchup_and_full_rebuild_across_all_nine_tables() {
        let tmp = TempDir::new().unwrap();
        let cfg = make_cfg(tmp.path().to_path_buf(), 60_000, 300_000);
        let cas = Arc::new(CasRegistry::new());
        let uid = UserId::from_uuid(u(10));
        let did = DeviceId::from_uuid(u(11));
        let sid = SessionId::from_uuid(u(12));
        let (h_pdf, sz_pdf) = register_cas_blob(tmp.path(), &cas, BookType::Pdf, b"%PDF-1.4 nine-table-rebuild-body");

        // Commit seq = 1 (parent group G1) cleanly across both LSM & Projection DB.
        let (actor, handle) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        let task = tokio::spawn(actor.run());
        let (out_tx, _out_rx) = mpsc::channel(32);
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: out_tx,
        }).await.unwrap();
        let g1_id = GroupId::from_uuid(u(0x200 + 10));
        let g2_id = GroupId::from_uuid(u(0x200 + 11));
        let env1 = group_env(10, did, 1_700_000_010_000, "G1", None);
        let ack1 = handle.push_batch(sid, did, PushBatchId::from_uuid(u(0xC10)), vec![env1]).await.unwrap();
        let chain1 = match &ack1[0] {
            PushCommandAck::Accepted { chain_hash, .. } => *chain_hash,
            other => panic!("expected Accepted, got {other:?}"),
        };
        assert_eq!(handle.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = task.await;

        // Fault Injection A: commit child group G2 (parent = G1) as seq = 2 to LSM ONLY -> heals via CatchUpReplay.
        let env2 = group_env(11, did, 1_700_000_011_000, "G2 Skewed", Some(g1_id));
        let nz2 = NonZeroServerSeq::try_new(2).unwrap();
        let chain2 = compute_chain_step_bytes(chain1, nz2.to_be_bytes(), env2.command_id, &env2.canonical_bytes().unwrap());
        {
            let mut lsm = ServerLsmStore::open(&cfg.user_lsm_dir(uid), uid).unwrap();
            lsm.commit_authoritative_batch(&AuthoritativeEventBatch {
                appended_events: vec![ServerEventRecord {
                    server_seq: nz2, event_id: env2.command_id, chain_hash: chain2, envelope: env2.clone(),
                }],
                applied_receipts: vec![AppliedCommandReceipt::Accepted { command_id: env2.command_id, server_seq: nz2 }],
                catalog_snapshot_upserts: vec![BookCatalogSnapshotRecord {
                    book_id: BookId::from_uuid(u(900)), file_hash: ContentHash::from_bytes([0x55; 32]),
                    title_snapshot: BookTitle::parse("Meta".into()).unwrap(), authors_snapshot: vec![],
                    book_type: BookType::Epub, language: None,
                }],
                server_clock_floor_ms: Timestamp::from_millis(1_700_000_011_000),
            }).unwrap();
            lsm.close_and_drain().unwrap();
        }

        // Wake & populate ALL 9 projection tables: parent/child groups, parent/child tags, live + deleted books,
        // book_metadata, book_tags, book_bookmarks, book_spans + book_span_sections (2 pages), attr_hlc, tombstones!
        let (mut actor2, handle2) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        actor2.wake_and_reconcile().await.unwrap();
        let t2 = tokio::spawn(actor2.run());
        let (tx2, _rx2) = mpsc::channel(32);
        let sid2 = SessionId::from_uuid(u(13));
        handle2.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid2, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx2,
        }).await.unwrap();

        let t1_id = TagId::from_uuid(u(0x301));
        let t2_id = TagId::from_uuid(u(0x302));
        let b1_id = BookId::from_uuid(u(0x401));
        let b_del_id = BookId::from_uuid(u(0x402));
        let bm1_id = BookmarkId::from_uuid(u(0x501));
        let sp1_id = SpanId::from_uuid(u(0x502));
        let rect = NormalizedRect::try_new(0.1, 0.1, 0.5, 0.2).unwrap();

        let rich_cmds = vec![
            make_env(20, did, 1_700_000_020_000, LibraryCommand::CreateTag {
                tag_id: t1_id, name: TagName::parse("Topic".into()).unwrap(), parent_id: None,
                color: TagColor::parse("#112233".into()).unwrap(), value_rule: TagValueRule::FlagOnly,
            }),
            make_env(21, did, 1_700_000_021_000, LibraryCommand::CreateTag {
                tag_id: t2_id, name: TagName::parse("SciFi".into()).unwrap(), parent_id: Some(t1_id),
                color: TagColor::parse("#445566".into()).unwrap(), value_rule: TagValueRule::FreeText,
            }),
            make_env(22, did, 1_700_000_022_000, LibraryCommand::AddBook {
                book_id: b1_id, file_hash: h_pdf, book_type: BookType::Pdf, file_size: sz_pdf,
                page_count: PageCount::new(50), title: BookTitle::parse("Foundation".into()).unwrap(), group_id: Some(g2_id),
            }),
            make_env(23, did, 1_700_000_023_000, LibraryCommand::SetBookMetadata {
                book_id: b1_id, patch: BookMetadataFieldPatch::Authors(vec![BookAuthor::parse("Isaac Asimov".into()).unwrap()]),
            }),
            make_env(24, did, 1_700_000_024_000, LibraryCommand::AttachBookTag {
                book_id: b1_id, tag_id: t2_id, value: Some(TagValue::parse("classic".into()).unwrap()),
            }),
            make_env(25, did, 1_700_000_025_000, LibraryCommand::AddBookmark {
                bookmark_id: bm1_id, book_id: b1_id,
                locator: BookmarkLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 2 } },
                progression: Some(BookProgression::try_new(0.25).unwrap()),
                label: Some(BookmarkLabel::parse("Ch2".into()).unwrap()),
            }),
            make_env(26, did, 1_700_000_026_000, LibraryCommand::AddBookSpan {
                span_id: sp1_id, book_id: b1_id,
                locator: HighlightLocator::Pdf {
                    selection: PdfSelectionTarget {
                        pages: vec![
                            PdfPageRects { page_index: 1, rects: vec![rect] },
                            PdfPageRects { page_index: 2, rects: vec![rect] },
                        ],
                    },
                },
                progression: Some(BookProgression::try_new(0.3).unwrap()),
                quote: SpanQuote::parse("Violence is the last refuge".into()).unwrap(),
                appearance: HighlightAppearance::Highlight { color: HighlightColor::parse("#FFEE0080".into()).unwrap() },
            }),
            make_env(27, did, 1_700_000_027_000, LibraryCommand::AddBook {
                book_id: b_del_id, file_hash: h_pdf, book_type: BookType::Pdf, file_size: sz_pdf,
                page_count: PageCount::new(10), title: BookTitle::parse("Temp Purged".into()).unwrap(), group_id: Some(g1_id),
            }),
            make_env(28, did, 1_700_000_028_000, LibraryCommand::DeleteBook { book_id: b_del_id }),
        ];
        let rich_acks = handle2.push_batch(sid2, did, PushBatchId::from_uuid(u(0xC11)), rich_cmds).await.unwrap();
        let (head_seq, head_chain) = match rich_acks.last().unwrap() {
            PushCommandAck::Accepted { server_seq, chain_hash, .. } => (*server_seq, *chain_hash),
            other => panic!("expected Accepted, got {other:?}"),
        };
        assert_eq!(head_seq.get(), 11);
        assert_eq!(handle2.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = t2.await;

        // Fault Injection B: inject SQLite-only orphan group row AND tamper projected_seq = 99 > head_seq
        // -> forces FullRebuildRequired across all 9 FK-constrained tables in strict child-to-parent leaf-to-root order!
        let proj_path = cfg.user_projection_db_path(uid);
        let g_orphan = GroupId::from_uuid(u(0x2FF));
        let mut pw = ProjectionWriteDb::open(&proj_path, &cfg.sqlite_driver).await.unwrap();
        {
            let mut tx = pw.begin_projection_tx().await.unwrap();
            let meta = tx.load_projection_meta().await.unwrap();
            assert_eq!(meta.watermark, ProjectedWatermark::At { projected_seq: head_seq, projected_chain_hash: head_chain });
            let orphan_effect = StateTransitionEffect {
                slice_delta: Some(SliceMutation {
                    upsert_groups: vec![GroupSnapshot {
                        id: g_orphan, parent_id: None, name: GroupName::parse("SQLite Orphan".into()).unwrap(),
                        archive_state: ArchiveState::Active,
                        created_at: Timestamp::from_millis(1_700_000_099_000),
                        updated_at: Timestamp::from_millis(1_700_000_099_000),
                    }],
                    ..SliceMutation::default()
                }),
                hlc_delta: HlcDelta::default(),
                tombstone_delta: TombstoneDelta::default(),
            };
            tx.apply_transition_four_phase(&DomainSliceSnapshot::default(), &orphan_effect, &cfg.runtime).await.unwrap();
            tx.update_projection_meta(NonZeroServerSeq::try_new(99).unwrap(), head_chain, meta.max_hlc).await.unwrap();
            tx.commit().await.unwrap();
        }
        let (_, wb) = pw.into_drain_barrier();
        wb.wait_zero().await;

        let (mut actor3, handle3) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        actor3.wake_and_reconcile().await.unwrap();
        let t3 = tokio::spawn(actor3.run());
        assert_eq!(handle3.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = t3.await;

        let (wm, chunks) = read_projection_state(&proj_path, &cfg).await;
        assert_eq!(wm, ProjectedWatermark::At { projected_seq: head_seq, projected_chain_hash: head_chain });
        let (mut groups, mut tags, mut books, mut metas, mut btags, mut bms, mut spans, mut hlcs, mut tombs) =
            (vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
        for c in chunks {
            match c {
                SnapshotChunkPayload::Groups(xs) => groups.extend(xs),
                SnapshotChunkPayload::Tags(xs) => tags.extend(xs),
                SnapshotChunkPayload::Books(xs) => books.extend(xs),
                SnapshotChunkPayload::BookMetadata(xs) => metas.extend(xs),
                SnapshotChunkPayload::BookTags(xs) => btags.extend(xs),
                SnapshotChunkPayload::Bookmarks(xs) => bms.extend(xs),
                SnapshotChunkPayload::BookSpans(xs) => spans.extend(xs),
                SnapshotChunkPayload::AttrHlcs(xs) => hlcs.extend(xs),
                SnapshotChunkPayload::Tombstones(xs) => tombs.extend(xs),
            }
        }
        assert!(!groups.iter().any(|g| g.id == g_orphan), "FullRebuild MUST purge SQLite-only orphan rows");
        assert_eq!(groups.len(), 2);
        assert!(groups.iter().any(|g| g.id == g1_id && g.parent_id.is_none()));
        assert!(groups.iter().any(|g| g.id == g2_id && g.parent_id == Some(g1_id)));
        assert_eq!(tags.len(), 2);
        assert!(tags.iter().any(|t| t.id == t2_id && t.parent_id == Some(t1_id)));
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].id, b1_id);
        assert_eq!(metas.len(), 1);
        assert_eq!(btags.len(), 1);
        assert_eq!(bms.len(), 1);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].section_keys, vec![SectionKey::Pdf(1), SectionKey::Pdf(2)]);
        assert!(!hlcs.is_empty());
        assert!(tombs.iter().any(|t| matches!(t, Tombstone::Book { book_id, .. } if *book_id == b_del_id)));

        // Fault Injection C: corrupt projection_meta chain_hash at projected_seq == head_seq -> also heals via FullRebuildRequired.
        let mut pw2 = ProjectionWriteDb::open(&proj_path, &cfg.sqlite_driver).await.unwrap();
        {
            let mut tx = pw2.begin_projection_tx().await.unwrap();
            let meta = tx.load_projection_meta().await.unwrap();
            tx.update_projection_meta(head_seq, ChainHash::from_bytes([0xEE; 32]), meta.max_hlc).await.unwrap();
            tx.commit().await.unwrap();
        }
        let (_, wb2) = pw2.into_drain_barrier();
        wb2.wait_zero().await;
        let (mut actor4, handle4) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        actor4.wake_and_reconcile().await.unwrap();
        let t4 = tokio::spawn(actor4.run());
        assert_eq!(handle4.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = t4.await;
        let (wm4, _) = read_projection_state(&proj_path, &cfg).await;
        assert_eq!(wm4, ProjectedWatermark::At { projected_seq: head_seq, projected_chain_hash: head_chain });
    }

    #[tokio::test]
    async fn actor_manager_guards_active_connections_hibernates_idle_and_preserves_state_across_rewake() {
        let tmp = TempDir::new().unwrap();
        let cfg = make_cfg(tmp.path().to_path_buf(), 100, 300_000);
        let cas = Arc::new(CasRegistry::new());
        let uid = UserId::from_uuid(u(50));
        let did = DeviceId::from_uuid(u(51));
        let sid1 = SessionId::from_uuid(u(52));
        let (mgr, mgr_h) = ActorManagerActor::new(Arc::clone(&cfg), cas);
        let mgr_task = tokio::spawn(mgr.run());

        // Acquire actor (active_connections = 1), subscribe & write seq = 1.
        let uh1 = mgr_h.acquire_user_actor(uid).await.unwrap();
        assert_eq!(uh1.user_id(), uid);
        let (tx1, _rx1) = mpsc::channel(16);
        uh1.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid1, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx1,
        }).await.unwrap();
        let ack1 = uh1.push_batch(sid1, did, PushBatchId::from_uuid(u(0xC50)), vec![group_env(50, did, 1_700_000_050_000, "Before Sweep", None)]).await.unwrap();
        assert!(matches!(ack1[0], PushCommandAck::Accepted { server_seq, .. } if server_seq.get() == 1));

        // Sleep past hibernation timeout WITHOUT notifying connection closed -> MUST NOT hibernate active actor!
        tokio::time::sleep(Duration::from_millis(140)).await;
        mgr_h.sweep_idle_hibernation().await.unwrap();
        let ack2 = uh1.push_batch(sid1, did, PushBatchId::from_uuid(u(0xC51)), vec![group_env(51, did, 1_700_000_051_000, "Still Active", None)]).await.unwrap();
        assert!(matches!(ack2[0], PushCommandAck::Accepted { server_seq, .. } if server_seq.get() == 2));

        // Now close connection, wait past timeout, and sweep -> actor hibernates cleanly.
        uh1.disconnect_session(did, sid1).await.unwrap();
        mgr_h.notify_connection_closed(uid).await.unwrap();
        tokio::time::sleep(Duration::from_millis(140)).await;
        mgr_h.sweep_idle_hibernation().await.unwrap();

        // Re-acquire wakes hibernated actor from disk with both events (seq = 1..=2) intact!
        let uh2 = mgr_h.acquire_user_actor(uid).await.unwrap();
        assert_eq!(uh2.user_id(), uid);
        let (tx2, mut rx2) = mpsc::channel(32);
        let sid2 = SessionId::from_uuid(u(53));
        uh2.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid2, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx2,
        }).await.unwrap();
        let mut caught_seq = None;
        while let Some(frame) = rx2.recv().await {
            if let ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::At { server_seq, .. }, .. } = frame {
                caught_seq = Some(server_seq.get());
                break;
            }
        }
        assert_eq!(caught_seq, Some(2), "rewaked actor must preserve seq=2 across hibernation");

        mgr_h.shutdown_all().await.unwrap();
        let _ = mgr_task.await;
    }

    #[tokio::test]
    async fn rule_d9_step2_projection_failure_aborts_online_writes_to_loading_and_heals_on_rewake() {
        let tmp = TempDir::new().unwrap();
        let mut cfg_val = (*make_cfg(tmp.path().to_path_buf(), 60_000, 300_000)).clone();
        cfg_val.sqlite_driver.busy_timeout = NonZeroDuration::try_new(Duration::from_millis(50)).unwrap();
        let cfg = Arc::new(cfg_val);
        let cas = Arc::new(CasRegistry::new());
        let uid = UserId::from_uuid(u(60));
        let did1 = DeviceId::from_uuid(u(61));
        let did2 = DeviceId::from_uuid(u(62));
        let sid1 = SessionId::from_uuid(u(63));
        let sid2 = SessionId::from_uuid(u(64));
        let (h1, sz1) = register_cas_blob(tmp.path(), &cas, BookType::Pdf, b"%PDF-1.4 step2-fail-heal-body");

        let (actor, handle) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        let task = tokio::spawn(actor.run());

        let (tx1, mut rx1) = mpsc::channel::<ServerWsFrame>(32);
        let (tx2, mut rx2) = mpsc::channel::<ServerWsFrame>(32);
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid1, device_id: did1, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx1,
        }).await.unwrap();
        handle.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid2, device_id: did2, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx2,
        }).await.unwrap();
        assert!(matches!(rx1.recv().await.unwrap(), ServerWsFrame::CaughtUp { .. }));
        assert!(matches!(rx2.recv().await.unwrap(), ServerWsFrame::CaughtUp { .. }));

        // Inject step ② failure cleanly via strongly-typed competing ProjectionWriteDb Immediate transaction (zero raw SQL).
        let proj_path = cfg.user_projection_db_path(uid);
        let mut competing_db = ProjectionWriteDb::open(&proj_path, &cfg.sqlite_driver).await.unwrap();
        let competing_tx = competing_db.begin_projection_tx().await.unwrap();

        let b1 = BookId::from_uuid(u(0x611));
        let b2 = BookId::from_uuid(u(0x612));
        let add_b1 = make_env(601, did1, 1_700_000_001_000, LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Pdf, file_size: sz1,
            page_count: PageCount::new(40), title: BookTitle::parse("Step1Committed".into()).unwrap(), group_id: None,
        });
        let step2_res = handle.push_batch(sid1, did1, PushBatchId::from_uuid(u(0xF301)), vec![add_b1]).await;
        assert!(step2_res.is_err(), "step 2 ProjectionWriteDb timeout MUST fail push_batch");

        // Must NOT broadcast unprojected ServerDelta to peer subscriber rx2.
        if let Ok(Some(frame)) = tokio::time::timeout(Duration::from_millis(120), rx2.recv()).await {
            panic!("must not broadcast unprojected ServerDelta on step 2 failure, got {frame:?}");
        }

        // Release competing write lock BEFORE testing subsequent push_batch so rejection proves
        // the actor reverted to Loading and halted online writes (not merely another busy timeout).
        drop(competing_tx);
        let (_, comp_barrier) = competing_db.into_drain_barrier();
        comp_barrier.wait_zero().await;

        let add_b2 = make_env(602, did1, 1_700_000_002_000, LibraryCommand::AddBook {
            book_id: b2, file_hash: h1, book_type: BookType::Pdf, file_size: sz1,
            page_count: PageCount::new(50), title: BookTitle::parse("MustRejectInLoading".into()).unwrap(), group_id: None,
        });
        let post_fail_res = handle.push_batch(sid1, did1, PushBatchId::from_uuid(u(0xF302)), vec![add_b2]).await;
        assert!(
            post_fail_res.is_err(),
            "actor must halt online write service in Loading after step 2 failure and reject subsequent push_batch"
        );

        let _ = handle.hibernate_and_drain().await;
        let _ = task.await;

        // Confirm skew: LSM durably holds seq = 1 (b1 only), while Server Projection DB is still at Genesis.
        let lsm = ServerLsmStore::open(&cfg.user_lsm_dir(uid), uid).unwrap();
        let head = lsm.snapshot().read_head_state().unwrap();
        let (head_seq, head_chain) = match head.head_cursor {
            TimelineCursor::At { server_seq, chain_hash, .. } => (server_seq, chain_hash),
            TimelineCursor::Genesis => panic!("step 1 must have durably committed seq = 1 to ServerLsmStore"),
        };
        assert_eq!(head_seq.get(), 1, "only seq=1 may exist in LSM; post-failure push_batch must not commit");
        lsm.close_and_drain().unwrap();

        let (wm_before_heal, _) = read_projection_state(&proj_path, &cfg).await;
        assert_eq!(wm_before_heal, ProjectedWatermark::Genesis, "projection DB must not advance when step 2 fails");

        // Re-wake and reconcile via Rule D-9(2): seq = 1 self-heals from LSM to Projection DB!
        let (mut actor2, handle2) = UserLibraryActor::open_and_wake(uid, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        actor2.wake_and_reconcile().await.unwrap();
        let task2 = tokio::spawn(actor2.run());
        assert_eq!(handle2.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = task2.await;

        let (wm_after_heal, chunks) = read_projection_state(&proj_path, &cfg).await;
        assert_eq!(
            wm_after_heal,
            ProjectedWatermark::At { projected_seq: head_seq, projected_chain_hash: head_chain }
        );
        let books: Vec<_> = chunks
            .into_iter()
            .filter_map(|c| match c {
                SnapshotChunkPayload::Books(xs) => Some(xs),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].id, b1);
    }

    #[tokio::test]
    async fn rule_d7_3_effective_server_now_uses_max_of_system_time_and_persisted_clock_floor() {
        let tmp = TempDir::new().unwrap();
        let drift_ms: u64 = 60_000;
        let cfg = make_cfg(tmp.path().to_path_buf(), 60_000, drift_ms);
        let cas = Arc::new(CasRegistry::new());
        let did = DeviceId::from_uuid(u(0x702));
        let srv_id = ServerId::from_uuid(u(0x700));
        let nz1 = NonZeroServerSeq::try_new(1).unwrap();

        // Branch 1: persisted server_clock_floor_ms is old (1_700_000_001_000 < SystemTime::now()).
        // A healthy command with hlc.wall_ms == now_ms (> old_floor + drift_ms, <= SystemTime::now() + drift_ms)
        // MUST be Accepted without falsely triggering ClockDriftPaused.
        let uid_old = UserId::from_uuid(u(0x710));
        let sid_old = SessionId::from_uuid(u(0x711));
        {
            let old_floor_ms = 1_700_000_001_000u64;
            let seed_env = group_env(701, did, old_floor_ms, "Old Floor Seed", None);
            let chain1 = compute_chain_step_bytes(
                compute_genesis_chain_hash(srv_id, uid_old),
                nz1.to_be_bytes(),
                seed_env.command_id,
                &seed_env.canonical_bytes().unwrap(),
            );
            let mut lsm = ServerLsmStore::open(&cfg.user_lsm_dir(uid_old), uid_old).unwrap();
            lsm.commit_authoritative_batch(&AuthoritativeEventBatch {
                appended_events: vec![ServerEventRecord {
                    server_seq: nz1,
                    event_id: seed_env.command_id,
                    chain_hash: chain1,
                    envelope: seed_env.clone(),
                }],
                applied_receipts: vec![AppliedCommandReceipt::Accepted {
                    command_id: seed_env.command_id,
                    server_seq: nz1,
                }],
                catalog_snapshot_upserts: vec![],
                server_clock_floor_ms: Timestamp::from_millis(old_floor_ms as i64),
            }).unwrap();
            lsm.close_and_drain().unwrap();
        }
        let (mut actor_old, handle_old) = UserLibraryActor::open_and_wake(uid_old, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        actor_old.wake_and_reconcile().await.unwrap();
        let task_old = tokio::spawn(actor_old.run());
        let (tx_old, mut rx_old) = mpsc::channel::<ServerWsFrame>(64);
        handle_old.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid_old, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx_old,
        }).await.unwrap();
        loop {
            match rx_old.recv().await.expect("old-floor subscribe must reach CaughtUp") {
                ServerWsFrame::CaughtUp { .. } => break,
                ServerWsFrame::SnapshotBegin { .. }
                | ServerWsFrame::SnapshotChunk { .. }
                | ServerWsFrame::SnapshotEnd { .. }
                | ServerWsFrame::ServerDelta { .. } => continue,
                other => panic!("unexpected frame during old-floor subscribe: {other:?}"),
            }
        }
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        assert!(now_ms > 1_700_000_001_000 + drift_ms, "host SystemTime::now() must be newer than 2023 seed");
        let current_ok = group_env(702, did, now_ms, "Healthy Live Clock", None);
        let acks_old = handle_old.push_batch(sid_old, did, PushBatchId::from_uuid(u(0xC702)), vec![current_ok]).await.unwrap();
        assert_eq!(acks_old.len(), 1);
        assert!(
            matches!(&acks_old[0], PushCommandAck::Accepted { server_seq, .. } if server_seq.get() == 2),
            "current SystemTime::now() command MUST be Accepted even when persisted floor is 2023, got {acks_old:?}",
        );
        while let Ok(frame) = rx_old.try_recv() {
            assert!(
                !matches!(frame, ServerWsFrame::ClockDriftPaused { .. }),
                "healthy live-clock command must not trigger ClockDriftPaused",
            );
        }
        assert_eq!(handle_old.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = task_old.await;

        // Branch 2: persisted server_clock_floor_ms > SystemTime::now() (simulating server system clock rollback).
        // effective_server_now_ms MUST hold at future_floor_ms:
        //   - hlc.wall_ms == future_floor_ms + drift_ms     -> Accepted (seq = 2)
        //   - hlc.wall_ms == future_floor_ms + drift_ms + 1 -> ClockDriftPaused { pause_epoch: 1, server_now_ms: future_floor_ms }
        let uid_future = UserId::from_uuid(u(0x720));
        let sid_future = SessionId::from_uuid(u(0x721));
        let now_ms2 = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let future_floor_ms = now_ms2 + 10_000_000;
        let future_floor_ts = Timestamp::from_millis(future_floor_ms as i64);
        {
            let seed_env = group_env(711, did, future_floor_ms, "Future Floor Seed", None);
            let chain1 = compute_chain_step_bytes(
                compute_genesis_chain_hash(srv_id, uid_future),
                nz1.to_be_bytes(),
                seed_env.command_id,
                &seed_env.canonical_bytes().unwrap(),
            );
            let mut lsm = ServerLsmStore::open(&cfg.user_lsm_dir(uid_future), uid_future).unwrap();
            lsm.commit_authoritative_batch(&AuthoritativeEventBatch {
                appended_events: vec![ServerEventRecord {
                    server_seq: nz1,
                    event_id: seed_env.command_id,
                    chain_hash: chain1,
                    envelope: seed_env.clone(),
                }],
                applied_receipts: vec![AppliedCommandReceipt::Accepted {
                    command_id: seed_env.command_id,
                    server_seq: nz1,
                }],
                catalog_snapshot_upserts: vec![],
                server_clock_floor_ms: future_floor_ts,
            }).unwrap();
            lsm.close_and_drain().unwrap();
        }
        let (mut actor_fut, handle_fut) = UserLibraryActor::open_and_wake(uid_future, Arc::clone(&cfg), Arc::clone(&cas)).await.unwrap();
        actor_fut.wake_and_reconcile().await.unwrap();
        let task_fut = tokio::spawn(actor_fut.run());
        let (tx_fut, mut rx_fut) = mpsc::channel::<ServerWsFrame>(64);
        handle_fut.subscribe_catch_up(SubscribeSessionInput {
            session_id: sid_future, device_id: did, after_seq: ServerSeq::ZERO,
            after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![], outbound_tx: tx_fut,
        }).await.unwrap();
        loop {
            match rx_fut.recv().await.expect("future-floor subscribe must reach CaughtUp") {
                ServerWsFrame::CaughtUp { .. } => break,
                ServerWsFrame::SnapshotBegin { .. }
                | ServerWsFrame::SnapshotChunk { .. }
                | ServerWsFrame::SnapshotEnd { .. }
                | ServerWsFrame::ServerDelta { .. } => continue,
                other => panic!("unexpected frame during future-floor subscribe: {other:?}"),
            }
        }

        // Exact boundary: future_floor_ms + drift_ms MUST be Accepted!
        let at_bound = group_env(712, did, future_floor_ms + drift_ms, "At Persisted Floor Plus Drift", None);
        let acks_bound = handle_fut.push_batch(sid_future, did, PushBatchId::from_uuid(u(0xC712)), vec![at_bound]).await.unwrap();
        assert_eq!(acks_bound.len(), 1);
        assert!(
            matches!(&acks_bound[0], PushCommandAck::Accepted { server_seq, .. } if server_seq.get() == 2),
            "hlc.wall_ms == future_floor_ms + drift_ms MUST be Accepted, got {acks_bound:?}",
        );
        while let Ok(frame) = rx_fut.try_recv() {
            assert!(
                !matches!(frame, ServerWsFrame::ClockDriftPaused { .. }),
                "boundary command at future_floor_ms + drift_ms must not pause session",
            );
        }

        // +1 ms beyond future_floor_ms + drift_ms MUST trigger ClockDriftPaused with exact server_now_ms == future_floor_ts!
        let over_bound = group_env(713, did, future_floor_ms + drift_ms + 1, "Over Persisted Floor By 1ms", None);
        let over_res = handle_fut.push_batch(sid_future, did, PushBatchId::from_uuid(u(0xC713)), vec![over_bound]).await;
        if let Ok(acks) = over_res {
            assert!(acks.is_empty(), "over-bound push beyond persisted clock floor must commit zero commands");
        }
        let mut rollback_pause = None;
        while let Ok(frame) = rx_fut.try_recv() {
            if let ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms } = frame {
                rollback_pause = Some((pause_epoch, server_now_ms));
            }
        }
        let (ep_rb, srv_now_rb) = rollback_pause.expect("future_floor_ms + drift_ms + 1 must emit ClockDriftPaused");
        assert_eq!(ep_rb.as_u64(), 1);
        assert_eq!(
            srv_now_rb, future_floor_ts,
            "when SystemTime::now() < server_clock_floor_ms, ClockDriftPaused must report exact persisted floor",
        );

        // Resume and confirm over_bound performed zero writes (next healthy push gets seq = 3).
        assert!(handle_fut.resume_push(sid_future, did, ep_rb).await.unwrap());
        let post_rb = group_env(714, did, future_floor_ms, "Post Rollback Resume", None);
        let acks_post_rb = handle_fut.push_batch(sid_future, did, PushBatchId::from_uuid(u(0xC714)), vec![post_rb]).await.unwrap();
        assert!(
            matches!(acks_post_rb.as_slice(), [PushCommandAck::Accepted { server_seq, .. }] if server_seq.get() == 3),
            "post-resume push must receive seq = 3 (proving +1ms over-floor batch committed zero writes), got {acks_post_rb:?}",
        );

        assert_eq!(handle_fut.hibernate_and_drain().await.unwrap().busy, 0);
        let _ = task_fut.await;
    }
}
