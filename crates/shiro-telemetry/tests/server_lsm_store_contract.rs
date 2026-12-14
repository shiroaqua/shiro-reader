#![cfg(test)]

use std::{collections::BTreeSet, num::NonZeroUsize};
use shiro_crypto::{compute_chain_step_bytes, compute_genesis_chain_hash};
use shiro_domain::{
    BookAuthor, BookId, BookLanguage, BookProgression, BookTitle, BookType, CommandId,
    ContentHash, DeviceAlias, DeviceId, DeviceModel, FileSize, NavigationLocator, PageCount,
    PdfDestination, RecordId, ServerId, SessionId, Timestamp, UserId,
};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    AppliedCommandReceipt, BookLatestPosition, ClientPlatform, CommandEnvelope, Hlc,
    InteractionEventKind, LibraryCommand, LocalSeq, LocationFixTrigger, MonotonicMillis,
    NonZeroServerSeq, PageTurnDirection, ReaderRenderMode, ServerSeq, TelemetryCommonHeader,
    TelemetryPayload, TelemetryRecord, TelemetryStreamKind, TimelineCursor, TzOffsetMinutes,
};
use shiro_telemetry::{
    AuthoritativeEventBatch, BookCatalogSnapshotRecord, DeviceRegistration,
    KEY_SERVER_CLOCK_FLOOR_MS, KS_ACTOR_META, KS_APPLIED_COMMANDS, KS_BOOK_CATALOG_SNAPSHOTS,
    KS_BOOK_DEVICE_LATEST, KS_DEVICES, KS_EVENT_LOG, KS_STREAM_INTERACTION, KS_STREAM_LOCATION,
    KS_STREAM_PROGRESS, KS_STREAM_SENSOR, ProjectedWatermark, ProjectionWakeReconcilePlan,
    ServerEventRecord, ServerLsmHeadState, ServerLsmSnapshot, ServerLsmStore,
    ServerTelemetryIngestBatch,
};
use tempfile::TempDir;
use uuid::Uuid;

fn u(n: u128) -> Uuid { Uuid::from_u128(0x0191_0000_0000_7000_8000_0000_0000_0000u128 | n) }
fn assert_static<T: 'static>(_: &T) {}

fn make_event(
    seq: u64,
    prev_hash: shiro_domain::ChainHash,
    cmd_num: u128,
    dev: DeviceId,
    occ_ms: i64,
    cmd: LibraryCommand,
) -> ServerEventRecord {
    let cid = CommandId::from_uuid(u(0x600 + cmd_num));
    let nz = NonZeroServerSeq::try_new(seq).unwrap();
    let env = CommandEnvelope {
        command_id: cid,
        precondition_cmd_ids: vec![],
        occurred_at: Timestamp::from_millis(occ_ms),
        hlc: Hlc::new(occ_ms as u64, 0, dev),
        command: cmd,
    };
    let chain_hash = compute_chain_step_bytes(prev_hash, nz.to_be_bytes(), cid, &env.canonical_bytes().unwrap());
    ServerEventRecord { server_seq: nz, event_id: cid, chain_hash, envelope: env }
}

#[test]
fn server_lsm_ten_keyspaces_snapshot_isolation_bystander_catalog_and_reconciled_filter() {
    assert_eq!(KS_EVENT_LOG, "ks_event_log");
    assert_eq!(KS_APPLIED_COMMANDS, "ks_applied_commands");
    assert_eq!(KS_BOOK_CATALOG_SNAPSHOTS, "ks_book_catalog_snapshots");
    assert_eq!(KS_ACTOR_META, "ks_actor_meta");
    assert_eq!(KS_DEVICES, "ks_devices");
    assert_eq!(KS_BOOK_DEVICE_LATEST, "ks_book_device_latest");
    assert_eq!(KS_STREAM_PROGRESS, "ks_stream_progress");
    assert_eq!(KS_STREAM_INTERACTION, "ks_stream_interaction");
    assert_eq!(KS_STREAM_SENSOR, "ks_stream_sensor");
    assert_eq!(KS_STREAM_LOCATION, "ks_stream_location");
    assert_eq!(KEY_SERVER_CLOCK_FLOOR_MS, b"server_clock_floor_ms");
    let distinct_ks: BTreeSet<&str> = [
        KS_EVENT_LOG, KS_APPLIED_COMMANDS, KS_BOOK_CATALOG_SNAPSHOTS, KS_ACTOR_META, KS_DEVICES,
        KS_BOOK_DEVICE_LATEST, KS_STREAM_PROGRESS, KS_STREAM_INTERACTION, KS_STREAM_SENSOR,
        KS_STREAM_LOCATION,
    ]
    .into_iter()
    .collect();
    assert_eq!(distinct_ks.len(), 10);

    let tmp = TempDir::new().unwrap();
    let sid = ServerId::from_uuid(u(1));
    let uid = UserId::from_uuid(u(2));
    let dev = DeviceId::from_uuid(u(3));
    let b1 = BookId::from_uuid(u(10));
    let b2 = BookId::from_uuid(u(11));
    let b_missing = BookId::from_uuid(u(99));
    let h1 = ContentHash::from_bytes([0x11; 32]);
    let h2 = ContentHash::from_bytes([0x22; 32]);

    let mut store = ServerLsmStore::open(tmp.path(), uid).unwrap();
    let g_hash = compute_genesis_chain_hash(sid, uid);

    // Empty genesis store invariants before first authoritative commit.
    let empty_snap = store.snapshot();
    assert_eq!(empty_snap.head_seq().unwrap(), ServerSeq::ZERO);
    assert_eq!(
        empty_snap.read_head_state().unwrap(),
        ServerLsmHeadState { head_cursor: TimelineCursor::Genesis, server_clock_floor_ms: None }
    );
    assert_eq!(
        empty_snap.plan_projection_wake_reconcile(ProjectedWatermark::Genesis).unwrap(),
        ProjectionWakeReconcilePlan::UpToDate { head_cursor: TimelineCursor::Genesis }
    );
    drop(empty_snap);

    // Batch 1: seq 1 (AddBook B1), seq 2 (AddBook B2), plus terminal Rejected receipt for cmd 99.
    let ev1 = make_event(1, g_hash, 1, dev, 10_000, LibraryCommand::AddBook {
        book_id: b1, file_hash: h1, book_type: BookType::Epub,
        file_size: FileSize::try_new(1024).unwrap(), page_count: PageCount::new(50),
        title: BookTitle::parse("Initial B1".into()).unwrap(), group_id: None,
    });
    let ev2 = make_event(2, ev1.chain_hash, 2, dev, 11_000, LibraryCommand::AddBook {
        book_id: b2, file_hash: h2, book_type: BookType::Pdf,
        file_size: FileSize::try_new(2048).unwrap(), page_count: PageCount::new(80),
        title: BookTitle::parse("Initial B2".into()).unwrap(), group_id: None,
    });
    let cmd_rej = CommandId::from_uuid(u(0x699));
    store.commit_authoritative_batch(&AuthoritativeEventBatch {
        appended_events: vec![ev1.clone(), ev2.clone()],
        applied_receipts: vec![
            AppliedCommandReceipt::Accepted { command_id: ev1.event_id, server_seq: ev1.server_seq },
            AppliedCommandReceipt::Accepted { command_id: ev2.event_id, server_seq: ev2.server_seq },
            AppliedCommandReceipt::Rejected { command_id: cmd_rej, code: ErrorCode::EntityNotFound },
        ],
        catalog_snapshot_upserts: vec![
            BookCatalogSnapshotRecord {
                book_id: b1, file_hash: h1, title_snapshot: BookTitle::parse("Initial B1".into()).unwrap(),
                authors_snapshot: vec![BookAuthor::parse("Author A".into()).unwrap()],
                book_type: BookType::Epub, language: Some(BookLanguage::parse("en".into()).unwrap()),
            },
            BookCatalogSnapshotRecord {
                book_id: b2, file_hash: h2, title_snapshot: BookTitle::parse("Initial B2".into()).unwrap(),
                authors_snapshot: vec![], book_type: BookType::Pdf, language: None,
            },
        ],
        server_clock_floor_ms: Timestamp::from_millis(50_000),
    }).unwrap();

    // Capture `'static` MVCC snapshot BEFORE committing Batch 2.
    let snap1: ServerLsmSnapshot = store.snapshot();
    assert_static(&snap1);

    // Batch 2: seq 3 updates live B1 title (bystander catalog snapshot sync) + bumps clock floor.
    let ev3 = make_event(3, ev2.chain_hash, 3, dev, 12_000, LibraryCommand::SetBookTitle {
        book_id: b1, title: BookTitle::parse("Renamed Live B1".into()).unwrap(),
    });
    store.commit_authoritative_batch(&AuthoritativeEventBatch {
        appended_events: vec![ev3.clone()],
        applied_receipts: vec![
            AppliedCommandReceipt::Accepted { command_id: ev3.event_id, server_seq: ev3.server_seq },
        ],
        catalog_snapshot_upserts: vec![BookCatalogSnapshotRecord {
            book_id: b1, file_hash: h1, title_snapshot: BookTitle::parse("Renamed Live B1".into()).unwrap(),
            authors_snapshot: vec![BookAuthor::parse("Author A".into()).unwrap()],
            book_type: BookType::Epub, language: Some(BookLanguage::parse("en".into()).unwrap()),
        }],
        server_clock_floor_ms: Timestamp::from_millis(60_000),
    }).unwrap();

    // snap1 MUST remain isolated at seq = 2 with original title & clock floor.
    assert_eq!(snap1.head_seq().unwrap(), ServerSeq::new(2));
    assert_eq!(snap1.server_clock_floor().unwrap(), Some(Timestamp::from_millis(50_000)));
    assert!(snap1.get_event(ev3.server_seq).unwrap().is_none());
    assert_eq!(snap1.get_book_catalog_snapshot(b1).unwrap().unwrap().title_snapshot.as_str(), "Initial B1");

    // snap2 observes seq = 3, updated live bystander title, and strict checkpoint reconciled filter (Rule D-8(3)).
    let snap2 = store.snapshot();
    assert_eq!(snap2.head_seq().unwrap(), ServerSeq::new(3));
    assert_eq!(snap2.server_clock_floor().unwrap(), Some(Timestamp::from_millis(60_000)));
    assert_eq!(snap2.get_book_catalog_snapshot(b1).unwrap().unwrap().title_snapshot.as_str(), "Renamed Live B1");
    let tail = snap2.scan_events_range(ServerSeq::new(1), ServerSeq::new(3), NonZeroUsize::new(10).unwrap()).unwrap();
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0].server_seq, ev2.server_seq);
    assert_eq!(tail[1].server_seq, ev3.server_seq);

    // At checkpoint K = 2, reconciled_commands MUST include Accepted(1), Accepted(2), Rejected(cmd_rej)
    // and MUST EXCLUDE Accepted(3) so seq > K is delivered in Tail Replay without premature confirmation!
    let reconciled = snap2
        .collect_reconciled_commands_at_checkpoint(
            &[ev1.event_id, ev2.event_id, ev3.event_id, cmd_rej],
            ev2.server_seq,
        )
        .unwrap();
    assert!(reconciled.contains(&AppliedCommandReceipt::Accepted { command_id: ev1.event_id, server_seq: ev1.server_seq }));
    assert!(reconciled.contains(&AppliedCommandReceipt::Accepted { command_id: ev2.event_id, server_seq: ev2.server_seq }));
    assert!(reconciled.contains(&AppliedCommandReceipt::Rejected { command_id: cmd_rej, code: ErrorCode::EntityNotFound }));
    assert!(!reconciled.iter().any(|r| matches!(r, AppliedCommandReceipt::Accepted { command_id, .. } if *command_id == ev3.event_id)));

    assert_eq!(
        snap2.get_applied_command(ev1.event_id).unwrap(),
        Some(AppliedCommandReceipt::Accepted { command_id: ev1.event_id, server_seq: ev1.server_seq })
    );
    assert_eq!(
        snap2.get_applied_command(cmd_rej).unwrap(),
        Some(AppliedCommandReceipt::Rejected { command_id: cmd_rej, code: ErrorCode::EntityNotFound })
    );
    assert_eq!(snap2.get_applied_command(CommandId::from_uuid(u(0x9999))).unwrap(), None);

    // Exact dom(ks_book_catalog_snapshots) batch intersection ignores unknown BookId.
    let batch_cats = snap2.get_book_catalog_snapshots_batch(&[b1, b2, b_missing]).unwrap();
    assert_eq!(batch_cats.len(), 2);

    // Rule D-9(2) wake reconcile planner matrix: Genesis / lagging / up-to-date / corrupt chain -> FullRebuild.
    assert_eq!(
        snap2.plan_projection_wake_reconcile(ProjectedWatermark::Genesis).unwrap(),
        ProjectionWakeReconcilePlan::CatchUpReplay { from_after_seq: ServerSeq::ZERO, target_head_seq: ev3.server_seq }
    );
    assert_eq!(
        snap2.plan_projection_wake_reconcile(ProjectedWatermark::At { projected_seq: ev2.server_seq, projected_chain_hash: ev2.chain_hash }).unwrap(),
        ProjectionWakeReconcilePlan::CatchUpReplay { from_after_seq: ServerSeq::new(2), target_head_seq: ev3.server_seq }
    );
    assert_eq!(
        snap2.plan_projection_wake_reconcile(ProjectedWatermark::At { projected_seq: ev3.server_seq, projected_chain_hash: ev3.chain_hash }).unwrap(),
        ProjectionWakeReconcilePlan::UpToDate {
            head_cursor: TimelineCursor::At { server_seq: ev3.server_seq, event_id: ev3.event_id, chain_hash: ev3.chain_hash }
        }
    );
    let bad_hash = shiro_domain::ChainHash::from_bytes([0xFE; 32]);
    assert_eq!(
        snap2.plan_projection_wake_reconcile(ProjectedWatermark::At { projected_seq: ev2.server_seq, projected_chain_hash: bad_hash }).unwrap(),
        ProjectionWakeReconcilePlan::FullRebuildRequired { target_head_seq: ServerSeq::new(3) }
    );

    drop(snap1);
    drop(snap2);
    store.close_and_drain().unwrap();

    // Verify all 10 physical fjall keyspaces exist on disk and exact binary key encodings are used.
    let raw_db = fjall::Database::builder(tmp.path()).open().unwrap();
    assert_eq!(raw_db.keyspace_count(), 10);
    for ks_name in &distinct_ks {
        assert!(raw_db.keyspace_exists(ks_name), "missing physical keyspace {ks_name}");
    }
    let ks_events = raw_db.keyspace(KS_EVENT_LOG, fjall::KeyspaceCreateOptions::default).unwrap();
    assert_eq!(ks_events.len().unwrap(), 3);
    for seq in 1u64..=3 {
        assert!(ks_events.contains_key(seq.to_be_bytes()).unwrap(), "missing big-endian server_seq {seq}");
    }
    let ks_applied = raw_db.keyspace(KS_APPLIED_COMMANDS, fjall::KeyspaceCreateOptions::default).unwrap();
    for cid in [ev1.event_id, ev2.event_id, ev3.event_id, cmd_rej] {
        assert!(ks_applied.contains_key(cid.as_uuid().as_bytes()).unwrap());
    }
    let ks_catalog = raw_db.keyspace(KS_BOOK_CATALOG_SNAPSHOTS, fjall::KeyspaceCreateOptions::default).unwrap();
    for bid in [b1, b2] {
        assert!(ks_catalog.contains_key(bid.as_uuid().as_bytes()).unwrap());
    }
    let ks_meta = raw_db.keyspace(KS_ACTOR_META, fjall::KeyspaceCreateOptions::default).unwrap();
    assert!(ks_meta.contains_key(KEY_SERVER_CLOCK_FLOOR_MS).unwrap());
}

#[test]
fn server_lsm_ingests_four_lz4_telemetry_streams_joins_device_alias_and_survives_reopen() {
    let tmp = TempDir::new().unwrap();
    let uid = UserId::from_uuid(u(20));
    let dev = DeviceId::from_uuid(u(21));
    let sess = SessionId::from_uuid(u(22));
    let book = BookId::from_uuid(u(23));

    let mut store = ServerLsmStore::open(tmp.path(), uid).unwrap();
    store.upsert_device_profile(&DeviceRegistration {
        device_id: dev,
        device_model: DeviceModel::parse("Pixel 9 Pro".into()).unwrap(),
        platform: ClientPlatform::Android,
        active_at: Timestamp::from_millis(100_000),
    }).unwrap();
    let alias = DeviceAlias::parse("Bedside Phone".into()).unwrap();
    let prof = store.set_device_alias(dev, Some(alias.clone())).unwrap().unwrap();
    assert_eq!(prof.device_alias, Some(alias.clone()));

    let mk_hdr = |n: u128, wall: i64, mono: u64| TelemetryCommonHeader {
        record_id: RecordId::from_uuid(u(500 + n)),
        user_id: uid, device_id: dev, session_id: sess, book_id: book,
        wall_time_ms: Timestamp::from_millis(wall),
        tz_offset_min: TzOffsetMinutes::try_new(480).unwrap(),
        monotonic_ms: MonotonicMillis::new(mono),
    };
    let loc = NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 14 } };
    let prog = BookProgression::try_new(0.42).unwrap();

    let ack = store.ingest_telemetry_batch(&ServerTelemetryIngestBatch {
        device_id: dev,
        received_at: Timestamp::from_millis(105_000),
        latest_positions: vec![BookLatestPosition {
            book_id: book, updated_at: Timestamp::from_millis(104_000), locator: loc.clone(), progression: prog,
        }],
        records: vec![
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: mk_hdr(1, 101_000, 1000),
                payload: TelemetryPayload::ProgressSample {
                    locator: loc.clone(), chapter_index: Some(2), progression: prog,
                    visible_start_offset: None, visible_end_offset: None,
                    render_mode: ReaderRenderMode::FixedPage, is_closing_flush: false,
                },
            },
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: mk_hdr(2, 102_000, 2000),
                payload: TelemetryPayload::InteractionEvent {
                    kind: InteractionEventKind::PageTurn { direction: PageTurnDirection::Forward, page_delta: 1 },
                },
            },
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: mk_hdr(3, 103_000, 3000),
                payload: TelemetryPayload::SensorWindow {
                    window_duration_ms: 4000, accel_mean_mps2: [0.0, 0.0, 9.8], accel_variance_mps2: [0.01, 0.01, 0.02],
                    step_cadence_spm: None, gravity_tilt_deg: [12.0, 3.0], ambient_lux: Some(120.0),
                    screen_orientation_deg: 0, screen_brightness_norm: Some(0.5),
                    battery_level_pct: Some(85), battery_charging: Some(false),
                },
            },
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: mk_hdr(4, 104_000, 4000),
                payload: TelemetryPayload::LocationFix {
                    latitude_deg: 35.68, longitude_deg: 139.76, accuracy_m: 15.0,
                    altitude_m: Some(40.0), trigger: LocationFixTrigger::SessionStart,
                },
            },
        ],
    }).unwrap();

    for kind in TelemetryStreamKind::ALL {
        assert!(ack.acked_cursors.contains(&(kind, LocalSeq::new(1))), "missing ack for {kind:?}");
    }
    store.flush_sync().unwrap();
    store.close_and_drain().unwrap();

    // Reopen and verify ks_book_device_latest joined with ks_devices alias persists across restart.
    let reopened = ServerLsmStore::open(tmp.path(), uid).unwrap();
    let dtos = reopened.query_book_device_progress(book).unwrap();
    assert_eq!(dtos.len(), 1);
    assert_eq!(dtos[0].device_id, dev);
    assert_eq!(dtos[0].device_alias, Some(alias));
    assert_eq!(dtos[0].progression, prog);
    reopened.close_and_drain().unwrap();

    // Verify physical fjall persistence: 10 keyspaces, ks_devices (16B), ks_book_device_latest (32B),
    // and exact 1 non-empty physical record per each of the 4 ks_stream_* keyspaces.
    let raw_db = fjall::Database::builder(tmp.path()).open().unwrap();
    assert_eq!(raw_db.keyspace_count(), 10);
    for ks_name in [
        KS_EVENT_LOG, KS_APPLIED_COMMANDS, KS_BOOK_CATALOG_SNAPSHOTS, KS_ACTOR_META, KS_DEVICES,
        KS_BOOK_DEVICE_LATEST, KS_STREAM_PROGRESS, KS_STREAM_INTERACTION, KS_STREAM_SENSOR,
        KS_STREAM_LOCATION,
    ] {
        assert!(raw_db.keyspace_exists(ks_name), "missing physical keyspace {ks_name}");
    }
    let ks_devs = raw_db.keyspace(KS_DEVICES, fjall::KeyspaceCreateOptions::default).unwrap();
    assert!(ks_devs.get(dev.as_uuid().as_bytes()).unwrap().is_some_and(|v| !v.is_empty()));
    let ks_latest = raw_db.keyspace(KS_BOOK_DEVICE_LATEST, fjall::KeyspaceCreateOptions::default).unwrap();
    let composite_key = [book.as_uuid().as_bytes().as_slice(), dev.as_uuid().as_bytes().as_slice()].concat();
    assert_eq!(composite_key.len(), 32);
    assert!(ks_latest.get(&composite_key).unwrap().is_some_and(|v| !v.is_empty()));

    for stream_ks in [KS_STREAM_PROGRESS, KS_STREAM_INTERACTION, KS_STREAM_SENSOR, KS_STREAM_LOCATION] {
        let ks = raw_db.keyspace(stream_ks, fjall::KeyspaceCreateOptions::default).unwrap();
        assert_eq!(ks.len().unwrap(), 1, "{stream_ks} must contain exactly 1 physical record");
        let (k, v) = ks.iter().next().unwrap().into_inner().unwrap();
        assert!(!k.is_empty() && !v.is_empty(), "{stream_ks} physical record must be non-empty");
    }
}
