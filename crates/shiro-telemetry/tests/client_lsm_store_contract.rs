#![cfg(test)]
use std::num::NonZeroUsize;
use shiro_domain::{
    BookId, BookProgression, DeviceId, NavigationLocator, PdfDestination, RecordId, SessionId,
    Timestamp, UserId,
};
use shiro_protocol::{
    BookLatestPosition, InteractionEventKind, LocalSeq, LocalTelemetryEvent, LocalTelemetryHeader,
    LocationFixTrigger, MonotonicMillis, PageTurnDirection, ProtocolError, ReaderRenderMode,
    TelemetryPayload, TelemetryStreamKind, TzOffsetMinutes,
};
use shiro_telemetry::ClientLsmStore;
use tempfile::tempdir;
use uuid::Uuid;

fn uuid_n(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n)
}
fn book_id(n: u128) -> BookId { BookId::from_uuid(uuid_n(n)) }
fn user_id(n: u128) -> UserId { UserId::from_uuid(uuid_n(0x100 + n)) }
fn device_id(n: u128) -> DeviceId { DeviceId::from_uuid(uuid_n(0x200 + n)) }
fn session_id(n: u128) -> SessionId { SessionId::from_uuid(uuid_n(0x300 + n)) }
fn record_id(n: u128) -> RecordId { RecordId::from_uuid(uuid_n(0x400 + n)) }

fn pdf_nav(page: u32) -> NavigationLocator {
    NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } }
}

fn header(rec: u128, book: BookId, wall_ms: i64, mono_ms: u64) -> LocalTelemetryHeader {
    LocalTelemetryHeader {
        record_id: record_id(rec),
        device_id: device_id(1),
        session_id: session_id(1),
        book_id: book,
        wall_time_ms: Timestamp::from_millis(wall_ms),
        tz_offset_min: TzOffsetMinutes::try_new(480).unwrap(),
        monotonic_ms: MonotonicMillis::new(mono_ms),
    }
}

fn progress_payload(page: u32, prog: f64, is_closing_flush: bool) -> TelemetryPayload {
    TelemetryPayload::ProgressSample {
        locator: pdf_nav(page),
        chapter_index: Some(page),
        progression: BookProgression::try_new(prog).unwrap(),
        visible_start_offset: None,
        visible_end_offset: None,
        render_mode: ReaderRenderMode::FixedPage,
        is_closing_flush,
    }
}

fn sensor_payload() -> TelemetryPayload {
    TelemetryPayload::SensorWindow {
        window_duration_ms: 4_000,
        accel_mean_mps2: [0.0, 0.0, 9.8],
        accel_variance_mps2: [0.01; 3],
        step_cadence_spm: None,
        gravity_tilt_deg: [0.0, 45.0],
        ambient_lux: Some(120.0),
        screen_orientation_deg: 0,
        screen_brightness_norm: Some(0.5),
        battery_level_pct: Some(85),
        battery_charging: Some(false),
    }
}

#[test]
fn local_book_latest_supports_local_lookup_and_strict_monotonic_updates() {
    let dir = tempdir().unwrap();
    let mut store = ClientLsmStore::open(dir.path()).unwrap();
    let b1 = book_id(1);
    assert_eq!(store.get_local_book_latest(b1).unwrap(), None);

    let p200 = BookLatestPosition {
        book_id: b1, updated_at: Timestamp::from_millis(2_000),
        locator: pdf_nav(10), progression: BookProgression::try_new(0.25).unwrap(),
    };
    assert!(store.upsert_local_book_latest_monotonic(&p200).unwrap());
    assert_eq!(store.get_local_book_latest(b1).unwrap(), Some(p200.clone()));

    // Older timestamp MUST be ignored (monotonic anti-regression).
    let p100 = BookLatestPosition {
        book_id: b1, updated_at: Timestamp::from_millis(1_000),
        locator: pdf_nav(3), progression: BookProgression::try_new(0.05).unwrap(),
    };
    assert!(!store.upsert_local_book_latest_monotonic(&p100).unwrap());
    assert_eq!(store.get_local_book_latest(b1).unwrap(), Some(p200));

    // Newer timestamp overwrites and persists across flush_sync + close_and_drain + reopen.
    let p300 = BookLatestPosition {
        book_id: b1, updated_at: Timestamp::from_millis(3_000),
        locator: pdf_nav(22), progression: BookProgression::try_new(0.60).unwrap(),
    };
    assert!(store.upsert_local_book_latest_monotonic(&p300).unwrap());
    store.flush_sync().unwrap();
    store.close_and_drain().unwrap();

    let reopened = ClientLsmStore::open(dir.path()).unwrap();
    assert_eq!(reopened.get_local_book_latest(b1).unwrap(), Some(p300));
    reopened.close_and_drain().unwrap();
}

#[test]
fn raw_streams_batch_monotonic_latest_cursor_filtering_and_limit_truncation() {
    let dir = tempdir().unwrap();
    let mut store = ClientLsmStore::open(dir.path()).unwrap();
    let b1 = book_id(2);
    let b2 = book_id(3);

    // 1) Seed two distinct books via single appends to verify cross-book isolation.
    let r1 = store.append_raw_event(LocalTelemetryEvent::new_unbound(
        header(1, b1, 10_000, 100), progress_payload(5, 0.20, false),
    )).unwrap();
    let r2 = store.append_raw_event(LocalTelemetryEvent::new_unbound(
        header(2, b2, 15_000, 150), progress_payload(30, 0.70, false),
    )).unwrap();
    assert_eq!((r1.local_seq, r2.local_seq), (LocalSeq::new(1), LocalSeq::new(2)));
    assert_eq!(r1.recorded_user_id, None);
    let expected_b2 = BookLatestPosition {
        book_id: b2, updated_at: Timestamp::from_millis(15_000),
        locator: pdf_nav(30), progression: BookProgression::try_new(0.70).unwrap(),
    };
    assert_eq!(store.get_local_book_latest(b2).unwrap(), Some(expected_b2.clone()));

    // 2) Atomic sync_all batch spanning all 4 streams:
    //    - newer ProgressSample (11_000) advances b1 latest
    //    - older (9_000) and equal-ts (11_000) ProgressSamples still get raw LocalSeqs without regressing latest
    //    - non-progress events with larger wall_time_ms (19_000..=19_200) MUST NOT overwrite latest
    let batch = vec![
        LocalTelemetryEvent::new_unbound(header(3, b1, 11_000, 200), progress_payload(8, 0.35, true)),
        LocalTelemetryEvent::new_unbound(header(4, b1, 9_000, 210), progress_payload(2, 0.05, false)),
        LocalTelemetryEvent::new_unbound(header(5, b1, 11_000, 220), progress_payload(1, 0.01, false)),
        LocalTelemetryEvent::new_unbound(header(6, b1, 19_000, 250), TelemetryPayload::InteractionEvent {
            kind: InteractionEventKind::PageTurn { direction: PageTurnDirection::Forward, page_delta: 3 },
        }),
        LocalTelemetryEvent::new_unbound(header(7, b1, 19_100, 300), sensor_payload()),
        LocalTelemetryEvent::new_unbound(header(8, b1, 19_150, 350), sensor_payload()),
        LocalTelemetryEvent::new_unbound(header(9, b1, 19_200, 400), TelemetryPayload::LocationFix {
            latitude_deg: 35.68, longitude_deg: 139.76, accuracy_m: 15.0,
            altitude_m: None, trigger: LocationFixTrigger::SessionStart,
        }),
    ];
    let persisted = store.append_raw_batch(batch, true).unwrap();
    assert_eq!(persisted.len(), 7);
    assert_eq!(persisted[0].local_seq, LocalSeq::new(3));
    assert_eq!(persisted[1].local_seq, LocalSeq::new(4));
    assert_eq!(persisted[2].local_seq, LocalSeq::new(5));
    assert_eq!(persisted[3].local_seq, LocalSeq::new(1));
    assert_eq!(persisted[4].local_seq, LocalSeq::new(1));
    assert_eq!(persisted[5].local_seq, LocalSeq::new(2));
    assert_eq!(persisted[6].local_seq, LocalSeq::new(1));

    let expected_b1 = BookLatestPosition {
        book_id: b1, updated_at: Timestamp::from_millis(11_000),
        locator: pdf_nav(8), progression: BookProgression::try_new(0.35).unwrap(),
    };
    assert_eq!(store.get_local_book_latest(b1).unwrap(), Some(expected_b1));
    assert_eq!(store.get_local_book_latest(b2).unwrap(), Some(expected_b2));

    // 3) Advance cursors monotonically, flush_sync, check all 4 cursors, & verify pending filtering + limit.
    assert_eq!(store.read_pending_upload_batch(NonZeroUsize::new(20).unwrap()).unwrap().len(), 9);
    store.advance_upload_cursors(&[
        (TelemetryStreamKind::Progress, LocalSeq::new(2)),
        (TelemetryStreamKind::Sensor, LocalSeq::new(1)),
    ]).unwrap();
    store.advance_upload_cursors(&[(TelemetryStreamKind::Progress, LocalSeq::new(1))]).unwrap();
    store.flush_sync().unwrap();

    assert_eq!(store.get_upload_cursor(TelemetryStreamKind::Progress).unwrap(), LocalSeq::new(2));
    assert_eq!(store.get_upload_cursor(TelemetryStreamKind::Interaction).unwrap(), LocalSeq::ZERO);
    assert_eq!(store.get_upload_cursor(TelemetryStreamKind::Sensor).unwrap(), LocalSeq::new(1));
    assert_eq!(store.get_upload_cursor(TelemetryStreamKind::Location).unwrap(), LocalSeq::ZERO);

    let all_cursors = store.get_all_upload_cursors().unwrap();
    assert_eq!(all_cursors, [
        (TelemetryStreamKind::Progress, LocalSeq::new(2)),
        (TelemetryStreamKind::Interaction, LocalSeq::ZERO),
        (TelemetryStreamKind::Sensor, LocalSeq::new(1)),
        (TelemetryStreamKind::Location, LocalSeq::ZERO),
    ]);

    let pending_after = store.read_pending_upload_batch(NonZeroUsize::new(20).unwrap()).unwrap();
    assert_eq!(pending_after.len(), 6, "only strictly unacked records (> cursor) may be returned");
    for rec in &pending_after {
        match rec.payload.stream_kind() {
            TelemetryStreamKind::Progress => assert!(rec.local_seq > LocalSeq::new(2)),
            TelemetryStreamKind::Sensor => assert!(rec.local_seq > LocalSeq::new(1)),
            TelemetryStreamKind::Interaction | TelemetryStreamKind::Location => {
                assert!(rec.local_seq > LocalSeq::ZERO);
            }
        }
    }
    let capped = store.read_pending_upload_batch(NonZeroUsize::new(2).unwrap()).unwrap();
    assert_eq!(capped.len(), 2, "read_pending_upload_batch MUST enforce max_total_records cap");
    for rec in &capped {
        assert!(rec.local_seq > store.get_upload_cursor(rec.payload.stream_kind()).unwrap());
    }

    // 4) Close and reopen: cursors & next monotonic LocalSeq survive restart.
    store.close_and_drain().unwrap();
    let mut reopened = ClientLsmStore::open(dir.path()).unwrap();
    let r_after = reopened.append_raw_event(LocalTelemetryEvent::new_unbound(
        header(10, b1, 12_000, 500), progress_payload(9, 0.40, false),
    )).unwrap();
    assert_eq!(r_after.local_seq, LocalSeq::new(6));
    assert_eq!(reopened.get_all_upload_cursors().unwrap(), all_cursors);
    reopened.close_and_drain().unwrap();
}

#[test]
fn raw_streams_local_seq_be_orders_strictly_across_10_and_256_boundaries_and_reopen() {
    let dir = tempdir().unwrap();
    let mut store = ClientLsmStore::open(dir.path()).unwrap();
    let b1 = book_id(4);

    // Append 260 events in Progress stream to cross both "9"->"10" decimal & 255->256 LE byte boundaries.
    let batch: Vec<LocalTelemetryEvent> = (1u64..=260)
        .map(|i| {
            LocalTelemetryEvent::new_unbound(
                header(1_000 + u128::from(i), b1, 10_000 + (i as i64) * 10, i * 10),
                progress_payload(i as u32, (i as f64) / 300.0, false),
            )
        })
        .collect();
    let written = store.append_raw_batch(batch, true).unwrap();
    assert_eq!(written.len(), 260);
    assert_eq!(written.last().unwrap().local_seq, LocalSeq::new(260));
    store.flush_sync().unwrap();

    let all = store
        .read_stream_after(TelemetryStreamKind::Progress, LocalSeq::ZERO, NonZeroUsize::new(300).unwrap())
        .unwrap();
    let expected_all: Vec<LocalSeq> = (1u64..=260).map(LocalSeq::new).collect();
    let actual_all: Vec<LocalSeq> = all.iter().map(|r| r.local_seq).collect();
    assert_eq!(actual_all, expected_all, "ks_raw_streams MUST order keys by big-endian local_seq_be");

    let window = store
        .read_stream_after(TelemetryStreamKind::Progress, LocalSeq::new(253), NonZeroUsize::new(5).unwrap())
        .unwrap();
    let window_seqs: Vec<LocalSeq> = window.iter().map(|r| r.local_seq).collect();
    assert_eq!(window_seqs, [254, 255, 256, 257, 258].map(LocalSeq::new));

    store.close_and_drain().unwrap();
    let mut reopened = ClientLsmStore::open(dir.path()).unwrap();
    let next = reopened.append_raw_event(LocalTelemetryEvent::new_unbound(
        header(2_000, b1, 99_000, 99_000), progress_payload(261, 0.99, true),
    )).unwrap();
    assert_eq!(next.local_seq, LocalSeq::new(261), "reopen MUST recover max local_seq via big-endian key order");
    reopened.close_and_drain().unwrap();
}

#[test]
fn unbound_telemetry_binds_on_wire_and_cross_account_record_is_rejected() {
    let dir = tempdir().unwrap();
    let mut store = ClientLsmStore::open(dir.path()).unwrap();
    let b1 = book_id(5);
    let user_a = user_id(1);
    let user_b = user_id(2);

    let unbound = store.append_raw_event(LocalTelemetryEvent::new_unbound(
        header(3_000, b1, 20_000, 1_000),
        TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionOpen },
    )).unwrap();
    assert_eq!(unbound.recorded_user_id, None);
    assert_eq!(unbound.into_wire_record(user_a).unwrap().header.user_id, user_a);

    let bound_a = store.append_raw_event(LocalTelemetryEvent::new_bound(
        user_a, header(3_001, b1, 21_000, 2_000),
        TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionClose },
    )).unwrap();
    assert_eq!(bound_a.recorded_user_id, Some(user_a));
    assert_eq!(bound_a.clone().into_wire_record(user_a).unwrap().header.user_id, user_a);

    let mismatch = bound_a.into_wire_record(user_b);
    assert!(matches!(
        mismatch,
        Err(ProtocolError::TelemetryUserMismatch { recorded, bound }) if recorded == user_a && bound == user_b
    ));
    store.close_and_drain().unwrap();
}
