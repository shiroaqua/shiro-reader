#![cfg(test)]

use shiro_domain::{
    BookId, BookProgression, DeviceAlias, DeviceId, DeviceModel, NavigationLocator, PdfDestination,
    RecordId, SessionId, Timestamp, UserId,
};
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, InteractionEventKind, LocalSeq, LocationFixTrigger,
    MonotonicMillis, PageTurnDirection, ReaderRenderMode, TelemetryCommonHeader, TelemetryPayload,
    TelemetryRecord, TelemetryStreamKind, TzOffsetMinutes,
};
use shiro_telemetry::{
    DeviceRegistration, KS_BOOK_DEVICE_LATEST, KS_STREAM_INTERACTION, KS_STREAM_LOCATION,
    KS_STREAM_PROGRESS, KS_STREAM_SENSOR, ServerLsmStore, ServerTelemetryIngestBatch,
    TelemetryStoreError,
};
use tempfile::TempDir;
use uuid::Uuid;

fn u(n: u128) -> Uuid { Uuid::from_u128(0x0194_0000_0000_7000_8000_0000_0000_0000u128 | n) }

fn pdf_nav(page: u32) -> NavigationLocator {
    NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } }
}

fn four_stream_records(
    uid: UserId,
    dev: DeviceId,
    sess: SessionId,
    book: BookId,
    seq_range: std::ops::RangeInclusive<u64>,
    rec_base: u128,
    base_wall: i64,
) -> Vec<TelemetryRecord> {
    let mut out = Vec::new();
    let mut rec_idx = rec_base;
    for seq in seq_range {
        let mk_hdr = |idx: u128, wall: i64| TelemetryCommonHeader {
            record_id: RecordId::from_uuid(u(idx)),
            user_id: uid, device_id: dev, session_id: sess, book_id: book,
            wall_time_ms: Timestamp::from_millis(wall),
            tz_offset_min: TzOffsetMinutes::try_new(480).unwrap(),
            monotonic_ms: MonotonicMillis::new(seq * 1_000),
        };
        let lseq = LocalSeq::new(seq);
        out.push(TelemetryRecord {
            local_seq: lseq, header: mk_hdr(rec_idx, base_wall + (seq as i64) * 10),
            payload: TelemetryPayload::ProgressSample {
                locator: pdf_nav(seq as u32), chapter_index: Some(seq as u32),
                progression: BookProgression::try_new(0.1 * (seq as f64)).unwrap(),
                visible_start_offset: None, visible_end_offset: None,
                render_mode: ReaderRenderMode::FixedPage, is_closing_flush: false,
            },
        });
        rec_idx += 1;
        out.push(TelemetryRecord {
            local_seq: lseq, header: mk_hdr(rec_idx, base_wall + (seq as i64) * 10 + 1),
            payload: TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::PageTurn { direction: PageTurnDirection::Forward, page_delta: 1 },
            },
        });
        rec_idx += 1;
        out.push(TelemetryRecord {
            local_seq: lseq, header: mk_hdr(rec_idx, base_wall + (seq as i64) * 10 + 2),
            payload: TelemetryPayload::SensorWindow {
                window_duration_ms: 4_000, accel_mean_mps2: [0.0, 0.0, 9.8], accel_variance_mps2: [0.01; 3],
                step_cadence_spm: None, gravity_tilt_deg: [12.0, 3.0], ambient_lux: Some(120.0),
                screen_orientation_deg: 0, screen_brightness_norm: Some(0.5),
                battery_level_pct: Some(85), battery_charging: Some(false),
            },
        });
        rec_idx += 1;
        out.push(TelemetryRecord {
            local_seq: lseq, header: mk_hdr(rec_idx, base_wall + (seq as i64) * 10 + 3),
            payload: TelemetryPayload::LocationFix {
                latitude_deg: 35.68, longitude_deg: 139.76, accuracy_m: 15.0,
                altitude_m: Some(40.0), trigger: LocationFixTrigger::SessionStart,
            },
        });
        rec_idx += 1;
    }
    out
}

#[test]
fn server_lsm_telemetry_prefix_isolation_monotonic_latest_alias_preservation_and_ownership() {
    let tmp = TempDir::new().unwrap();
    let uid = UserId::from_uuid(u(100));
    let other_uid = UserId::from_uuid(u(101));
    let dev_1 = DeviceId::from_uuid(u(110));
    let dev_2 = DeviceId::from_uuid(u(111));
    let unknown_dev = DeviceId::from_uuid(u(119));
    let sess = SessionId::from_uuid(u(120));
    let book_a = BookId::from_uuid(u(130));
    let book_b = BookId::from_uuid(u(131));

    let mut store = ServerLsmStore::open(tmp.path(), uid).unwrap();

    // Unknown device alias update returns Ok(None) and snapshot profile lookup returns None.
    let alias_1 = DeviceAlias::parse("Desk Tablet".into()).unwrap();
    assert_eq!(store.set_device_alias(unknown_dev, Some(alias_1.clone())).unwrap(), None);
    assert_eq!(store.snapshot().get_device_profile(unknown_dev).unwrap(), None);

    // Register dev_1, assign alias, then re-upsert profile -> alias MUST be preserved.
    store.upsert_device_profile(&DeviceRegistration {
        device_id: dev_1, device_model: DeviceModel::parse("Pixel Tablet".into()).unwrap(),
        platform: ClientPlatform::Android, active_at: Timestamp::from_millis(100_000),
    }).unwrap();
    assert_eq!(store.set_device_alias(dev_1, Some(alias_1.clone())).unwrap().unwrap().device_alias, Some(alias_1.clone()));
    let refreshed = store.upsert_device_profile(&DeviceRegistration {
        device_id: dev_1, device_model: DeviceModel::parse("Pixel Tablet".into()).unwrap(),
        platform: ClientPlatform::Android, active_at: Timestamp::from_millis(105_000),
    }).unwrap();
    assert_eq!(refreshed.device_alias, Some(alias_1.clone()), "upsert_device_profile MUST preserve existing device_alias");
    assert_eq!(store.snapshot().get_device_profile(dev_1).unwrap().unwrap().device_alias, Some(alias_1.clone()));

    store.upsert_device_profile(&DeviceRegistration {
        device_id: dev_2, device_model: DeviceModel::parse("ThinkPad X1".into()).unwrap(),
        platform: ClientPlatform::Linux, active_at: Timestamp::from_millis(106_000),
    }).unwrap();

    // Ingest 2 books x 2 devices with LocalSeq 1..=3 across all 4 streams + idempotent replay.
    let prog_a1 = BookProgression::try_new(0.40).unwrap();
    let prog_b1 = BookProgression::try_new(0.80).unwrap();
    let prog_a2 = BookProgression::try_new(0.55).unwrap();
    let prog_b2 = BookProgression::try_new(0.90).unwrap();
    let batch_dev1 = ServerTelemetryIngestBatch {
        device_id: dev_1, received_at: Timestamp::from_millis(205_000),
        latest_positions: vec![
            BookLatestPosition { book_id: book_a, updated_at: Timestamp::from_millis(200_000), locator: pdf_nav(20), progression: prog_a1 },
            BookLatestPosition { book_id: book_b, updated_at: Timestamp::from_millis(201_000), locator: pdf_nav(50), progression: prog_b1 },
        ],
        records: four_stream_records(uid, dev_1, sess, book_a, 1..=3, 500, 199_000),
    };
    let ack1 = store.ingest_telemetry_batch(&batch_dev1).unwrap();
    let ack1_replay = store.ingest_telemetry_batch(&batch_dev1).unwrap();
    for kind in TelemetryStreamKind::ALL {
        assert!(ack1.acked_cursors.contains(&(kind, LocalSeq::new(3))));
        assert!(ack1_replay.acked_cursors.contains(&(kind, LocalSeq::new(3))));
    }

    store.ingest_telemetry_batch(&ServerTelemetryIngestBatch {
        device_id: dev_2, received_at: Timestamp::from_millis(206_000),
        latest_positions: vec![
            BookLatestPosition { book_id: book_a, updated_at: Timestamp::from_millis(202_000), locator: pdf_nav(25), progression: prog_a2 },
            BookLatestPosition { book_id: book_b, updated_at: Timestamp::from_millis(203_000), locator: pdf_nav(60), progression: prog_b2 },
        ],
        records: four_stream_records(uid, dev_2, sess, book_b, 1..=2, 700, 201_500),
    }).unwrap();

    // Older out-of-order updated_at MUST NOT regress stored ks_book_device_latest for (book_a, dev_1).
    store.ingest_telemetry_batch(&ServerTelemetryIngestBatch {
        device_id: dev_1, received_at: Timestamp::from_millis(207_000),
        latest_positions: vec![BookLatestPosition {
            book_id: book_a, updated_at: Timestamp::from_millis(150_000),
            locator: pdf_nav(1), progression: BookProgression::try_new(0.02).unwrap(),
        }],
        records: Vec::new(),
    }).unwrap();

    // Ownership guards MUST hard-reject cross-user & cross-device batches with ZERO dirty writes.
    let mut bad_user_recs = four_stream_records(other_uid, dev_1, sess, book_a, 4..=4, 900, 300_000);
    bad_user_recs.truncate(1);
    let user_err = store.ingest_telemetry_batch(&ServerTelemetryIngestBatch {
        device_id: dev_1, received_at: Timestamp::from_millis(900_000),
        latest_positions: vec![BookLatestPosition {
            book_id: book_a, updated_at: Timestamp::from_millis(900_000),
            locator: pdf_nav(99), progression: BookProgression::try_new(0.99).unwrap(),
        }],
        records: bad_user_recs,
    });
    assert!(matches!(user_err, Err(TelemetryStoreError::UserOwnershipMismatch { expected, actual }) if expected == uid && actual == other_uid));

    let mut bad_dev_recs = four_stream_records(uid, dev_2, sess, book_a, 4..=4, 950, 301_000);
    bad_dev_recs.truncate(1);
    let dev_err = store.ingest_telemetry_batch(&ServerTelemetryIngestBatch {
        device_id: dev_1, received_at: Timestamp::from_millis(950_000),
        latest_positions: vec![BookLatestPosition {
            book_id: book_a, updated_at: Timestamp::from_millis(950_000),
            locator: pdf_nav(98), progression: BookProgression::try_new(0.98).unwrap(),
        }],
        records: bad_dev_recs,
    });
    assert!(matches!(dev_err, Err(TelemetryStoreError::DeviceOwnershipMismatch { expected, actual }) if expected == dev_1 && actual == dev_2));

    // Verify prefix scan isolation on BOTH ServerLsmStore and ServerLsmSnapshot, plus no fabricated catalog snapshot.
    let snap = store.snapshot();
    for entries_a in [store.query_book_device_progress(book_a).unwrap(), snap.query_book_device_progress(book_a).unwrap()] {
        assert_eq!(entries_a.len(), 2, "query_book_device_progress(book_a) MUST return only book_a's 2 devices");
        let d1 = entries_a.iter().find(|d| d.device_id == dev_1).unwrap();
        let d2 = entries_a.iter().find(|d| d.device_id == dev_2).unwrap();
        assert_eq!((d1.updated_at, d1.progression, d1.device_alias.clone()), (Timestamp::from_millis(200_000), prog_a1, Some(alias_1.clone())));
        assert_eq!((d2.updated_at, d2.progression, d2.device_alias.clone()), (Timestamp::from_millis(202_000), prog_a2, None));
    }
    for entries_b in [store.query_book_device_progress(book_b).unwrap(), snap.query_book_device_progress(book_b).unwrap()] {
        assert_eq!(entries_b.len(), 2, "query_book_device_progress(book_b) MUST return only book_b's 2 devices");
        assert_eq!(entries_b.iter().find(|d| d.device_id == dev_1).unwrap().progression, prog_b1);
        assert_eq!(entries_b.iter().find(|d| d.device_id == dev_2).unwrap().progression, prog_b2);
    }
    assert_eq!(snap.get_book_catalog_snapshot(book_a).unwrap(), None, "telemetry MUST NOT fabricate catalog snapshots");
    assert_eq!(snap.get_book_catalog_snapshot(book_b).unwrap(), None);

    drop(snap);
    store.close_and_drain().unwrap();

    // Verify physical 4-stream persistence, idempotent replay dedup (dev_1 1..=3 + dev_2 1..=2 == 5),
    // zero rejected dirty writes, and exact 32B `book_id || device_id` prefix keys in ks_book_device_latest.
    let raw_db = fjall::Database::builder(tmp.path()).open().unwrap();
    assert_eq!(raw_db.keyspace_count(), 10);
    for stream_ks in [KS_STREAM_PROGRESS, KS_STREAM_INTERACTION, KS_STREAM_SENSOR, KS_STREAM_LOCATION] {
        assert!(raw_db.keyspace_exists(stream_ks), "missing physical keyspace {stream_ks}");
        let ks = raw_db.keyspace(stream_ks, fjall::KeyspaceCreateOptions::default).unwrap();
        assert_eq!(
            ks.len().unwrap(),
            5,
            "{stream_ks} must hold exact 5 deduplicated records (3 from dev_1 + 2 from dev_2, zero replay dupes or rejected writes)"
        );
    }
    assert!(raw_db.keyspace_exists(KS_BOOK_DEVICE_LATEST));
    let ks_latest = raw_db.keyspace(KS_BOOK_DEVICE_LATEST, fjall::KeyspaceCreateOptions::default).unwrap();
    let mut book_a_keys: Vec<Vec<u8>> = ks_latest
        .prefix(book_a.as_uuid().as_bytes())
        .map(|g| g.into_inner().unwrap().0.to_vec())
        .collect();
    book_a_keys.sort();
    let mut expected_a_keys = vec![
        [book_a.as_uuid().as_bytes().as_slice(), dev_1.as_uuid().as_bytes().as_slice()].concat(),
        [book_a.as_uuid().as_bytes().as_slice(), dev_2.as_uuid().as_bytes().as_slice()].concat(),
    ];
    expected_a_keys.sort();
    assert_eq!(book_a_keys.len(), 2);
    assert!(book_a_keys.iter().all(|k| k.len() == 32));
    assert_eq!(book_a_keys, expected_a_keys);
}
