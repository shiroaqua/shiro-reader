#![cfg(test)]

mod common;

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use common::{
    TestServerHandle, batch_id, book_id, cmd_id, default_raw_cfg, dev_model, device_id, gname,
    group_id, hlc, query_id, record_id, server_id, session_id, sign_user_jwt, test_server_config,
    ts, user_id,
};
use futures_util::{SinkExt, StreamExt};
use shiro_crypto::{AccessTokenClaims, sign_access_jwt};
use shiro_domain::{BookProgression, ChainHash, NavigationLocator, PdfDestination};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, ClientWsFrame, CommandEnvelope, InteractionEventKind,
    LibraryCommand, LocalSeq, LocationFixTrigger, MonotonicMillis, PageTurnDirection,
    PushCommandAck, ReaderRenderMode, ServerSeq, ServerWsFrame, TelemetryCommonHeader,
    TelemetryPayload, TelemetryRecord, TelemetryStreamKind, TimelineCursor, TzOffsetMinutes,
};
use tempfile::TempDir;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message};

type WsStream = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

async fn send_frame(ws: &mut WsStream, frame: &ClientWsFrame) {
    let json = serde_json::to_string(frame).unwrap();
    ws.send(Message::Text(json.into())).await.unwrap();
}

async fn recv_frame(ws: &mut WsStream) -> Option<ServerWsFrame> {
    while let Some(msg) = ws.next().await {
        match msg.ok()? {
            Message::Text(txt) => return Some(serde_json::from_str(&txt).unwrap()),
            Message::Close(_) => return None,
            _ => continue,
        }
    }
    None
}

async fn auth_and_subscribe(
    ws: &mut WsStream,
    jwt: String,
    srv_id: shiro_domain::ServerId,
    dev_n: u128,
    model: &str,
    platform: ClientPlatform,
) {
    send_frame(ws, &ClientWsFrame::Authenticate {
        access_token: jwt,
        device_id: device_id(dev_n),
        device_model: dev_model(model),
        platform,
    }).await;
    assert!(matches!(recv_frame(ws).await, Some(ServerWsFrame::AuthOk { .. })));
    send_frame(ws, &ClientWsFrame::Subscribe {
        server_id: srv_id,
        after_seq: ServerSeq::ZERO,
        after_event_id: None,
        after_chain_hash: None,
        ever_sent_cmd_ids: vec![],
    }).await;
    assert!(matches!(recv_frame(ws).await, Some(ServerWsFrame::CaughtUp { .. })));
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1_700_000_000_000, |d| i64::try_from(d.as_millis()).unwrap_or(1_700_000_000_000))
}

#[tokio::test]
async fn ws_inbound_idle_timeout_disconnects_silent_while_ping_and_reading_pulse_keep_alive() {
    let tmp = TempDir::new().unwrap();
    let mut raw = default_raw_cfg();
    raw.ws_inbound_idle_timeout_ms = 350;
    raw.idle_keepalive_min_ms = 100;
    raw.idle_keepalive_max_ms = 150;
    raw.active_reading_pulse_min_ms = 50;
    raw.active_reading_pulse_max_ms = 80;
    let cfg = test_server_config(tmp.path().to_path_buf(), raw);
    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;

    // Socket 1: Silent beyond WS_INBOUND_IDLE_TIMEOUT (350ms) -> server MUST drop connection!
    let jwt1 = sign_user_jwt(&cfg, srv.server_id, user_id(1), device_id(1), session_id(1), 1_700_000_000_000);
    let (mut ws_silent, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe(&mut ws_silent, jwt1, srv.server_id, 1, "SilentPC", ClientPlatform::Linux).await;
    let closed = timeout(Duration::from_millis(1_500), recv_frame(&mut ws_silent)).await.unwrap();
    assert!(closed.is_none(), "silent socket must be disconnected after WS_INBOUND_IDLE_TIMEOUT");

    // Socket 2: Periodic Ping < 350ms -> receives Pong with valid monotonic server_now_ms!
    let jwt2 = sign_user_jwt(&cfg, srv.server_id, user_id(1), device_id(2), session_id(2), 1_700_000_000_000);
    let (mut ws_ping, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe(&mut ws_ping, jwt2, srv.server_id, 2, "IdlePC", ClientPlatform::Linux).await;
    let mut prev_pong_ms = 0i64;
    for i in 0..4i64 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        send_frame(&mut ws_ping, &ClientWsFrame::Ping { client_wall_ms: ts(1_700_000_000_000 + i * 120) }).await;
        match timeout(Duration::from_secs(1), recv_frame(&mut ws_ping)).await.unwrap() {
            Some(ServerWsFrame::Pong { server_now_ms }) => {
                assert!(server_now_ms.as_millis() > 1_000_000_000_000, "Pong server_now_ms must be valid epoch ms");
                assert!(server_now_ms.as_millis() >= prev_pong_ms, "Pong server_now_ms must be monotonic");
                prev_pong_ms = server_now_ms.as_millis();
            }
            other => panic!("expected Pong, got {other:?}"),
        }
    }

    // Socket 3: Active Reading Mode — ZERO Ping, ONLY periodic ReadingPulse spanning > 2 * WS_INBOUND_IDLE_TIMEOUT (840ms > 700ms)!
    let jwt3 = sign_user_jwt(&cfg, srv.server_id, user_id(1), device_id(3), session_id(3), 1_700_000_000_000);
    let (mut ws_pulse, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe(&mut ws_pulse, jwt3, srv.server_id, 3, "ReaderTab", ClientPlatform::Linux).await;
    let mut prev_pulse_ms = 0i64;
    for i in 0..7i64 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        send_frame(&mut ws_pulse, &ClientWsFrame::ReadingPulse {
            client_wall_ms: ts(1_700_000_010_000 + i * 120),
            latest_positions: vec![],
            telemetry_batch: vec![],
        }).await;
        match timeout(Duration::from_secs(1), recv_frame(&mut ws_pulse)).await.unwrap() {
            Some(ServerWsFrame::ReadingPulseAck { server_now_ms, .. }) => {
                assert!(server_now_ms.as_millis() > 1_000_000_000_000, "ReadingPulseAck server_now_ms must be valid");
                assert!(server_now_ms.as_millis() >= prev_pulse_ms, "ReadingPulseAck server_now_ms must be monotonic");
                prev_pulse_ms = server_now_ms.as_millis();
            }
            other => panic!("expected ReadingPulseAck keeping socket alive at tick {i}, got {other:?}"),
        }
    }

    srv.shutdown().await;
}

#[tokio::test]
async fn ws_desktop_2stream_android_4stream_standalone_telemetry_batch_and_query_book_progress() {
    let tmp = TempDir::new().unwrap();
    let cfg = test_server_config(tmp.path().to_path_buf(), default_raw_cfg());
    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;
    let uid = user_id(10);
    let bid = book_id(1);

    let jwt_desk = sign_user_jwt(&cfg, srv.server_id, uid, device_id(1), session_id(1), 1_700_000_000_000);
    let jwt_and = sign_user_jwt(&cfg, srv.server_id, uid, device_id(2), session_id(2), 1_700_000_000_000);
    let (mut ws_desk, _) = connect_async(&srv.ws_url).await.unwrap();
    let (mut ws_and, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe(&mut ws_desk, jwt_desk, srv.server_id, 1, "Workstation", ClientPlatform::Linux).await;
    auth_and_subscribe(&mut ws_and, jwt_and, srv.server_id, 2, "Pixel 9", ClientPlatform::Android).await;

    let loc_desk = NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 5 } };
    let loc_and = NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 22 } };
    let prog_desk = BookProgression::try_new(0.25).unwrap();
    let prog_and = BookProgression::try_new(0.72).unwrap();

    let hdr = |r: u128, dev_n: u128, sess_n: u128, wall: i64, mono: u64| TelemetryCommonHeader {
        record_id: record_id(r), user_id: uid, device_id: device_id(dev_n),
        session_id: session_id(sess_n), book_id: bid, wall_time_ms: ts(wall),
        tz_offset_min: TzOffsetMinutes::try_new(0).unwrap(), monotonic_ms: MonotonicMillis::new(mono),
    };

    // Desktop sends ReadingPulse with 2 streams (Progress + Interaction) + latest position.
    send_frame(&mut ws_desk, &ClientWsFrame::ReadingPulse {
        client_wall_ms: ts(1_700_000_010_000),
        latest_positions: vec![BookLatestPosition {
            book_id: bid, updated_at: ts(1_700_000_010_000), locator: loc_desk.clone(), progression: prog_desk,
        }],
        telemetry_batch: vec![
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: hdr(1, 1, 1, 1_700_000_009_000, 1000),
                payload: TelemetryPayload::ProgressSample {
                    locator: loc_desk.clone(), chapter_index: Some(1), progression: prog_desk,
                    visible_start_offset: None, visible_end_offset: None,
                    render_mode: ReaderRenderMode::FixedPage, is_closing_flush: false,
                },
            },
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: hdr(2, 1, 1, 1_700_000_009_500, 1500),
                payload: TelemetryPayload::InteractionEvent {
                    kind: InteractionEventKind::PageTurn { direction: PageTurnDirection::Forward, page_delta: 1 },
                },
            },
        ],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_desk)).await.unwrap() {
        Some(ServerWsFrame::ReadingPulseAck { acked_cursors, server_now_ms }) => {
            assert!(server_now_ms.as_millis() > 1_000_000_000_000);
            assert!(acked_cursors.contains(&(TelemetryStreamKind::Progress, LocalSeq::new(1))));
            assert!(acked_cursors.contains(&(TelemetryStreamKind::Interaction, LocalSeq::new(1))));
        }
        other => panic!("expected ReadingPulseAck for desktop, got {other:?}"),
    }

    // Standalone ClientWsFrame::TelemetryBatch (post-reconnect backfill path) MUST ack advancing LocalSeq(2)!
    send_frame(&mut ws_desk, &ClientWsFrame::TelemetryBatch {
        client_wall_ms: ts(1_700_000_012_000),
        records: vec![
            TelemetryRecord {
                local_seq: LocalSeq::new(2), header: hdr(7, 1, 1, 1_700_000_011_000, 1700),
                payload: TelemetryPayload::ProgressSample {
                    locator: loc_desk, chapter_index: Some(1), progression: prog_desk,
                    visible_start_offset: None, visible_end_offset: None,
                    render_mode: ReaderRenderMode::FixedPage, is_closing_flush: true,
                },
            },
            TelemetryRecord {
                local_seq: LocalSeq::new(2), header: hdr(8, 1, 1, 1_700_000_011_500, 1800),
                payload: TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionClose },
            },
        ],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_desk)).await.unwrap() {
        Some(ServerWsFrame::ReadingPulseAck { acked_cursors, server_now_ms }) => {
            assert!(server_now_ms.as_millis() > 1_000_000_000_000);
            assert!(acked_cursors.contains(&(TelemetryStreamKind::Progress, LocalSeq::new(2))));
            assert!(acked_cursors.contains(&(TelemetryStreamKind::Interaction, LocalSeq::new(2))));
        }
        other => panic!("expected ReadingPulseAck for standalone TelemetryBatch, got {other:?}"),
    }

    // Android sends all 4 streams (Progress + Interaction + Sensor + Location) + newer reading position.
    send_frame(&mut ws_and, &ClientWsFrame::ReadingPulse {
        client_wall_ms: ts(1_700_000_020_000),
        latest_positions: vec![BookLatestPosition {
            book_id: bid, updated_at: ts(1_700_000_020_000), locator: loc_and.clone(), progression: prog_and,
        }],
        telemetry_batch: vec![
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: hdr(3, 2, 2, 1_700_000_018_000, 2000),
                payload: TelemetryPayload::ProgressSample {
                    locator: loc_and, chapter_index: Some(4), progression: prog_and,
                    visible_start_offset: None, visible_end_offset: None,
                    render_mode: ReaderRenderMode::FixedPage, is_closing_flush: false,
                },
            },
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: hdr(4, 2, 2, 1_700_000_018_500, 2500),
                payload: TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionOpen },
            },
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: hdr(5, 2, 2, 1_700_000_019_000, 3000),
                payload: TelemetryPayload::SensorWindow {
                    window_duration_ms: 4000, accel_mean_mps2: [0.0, 0.0, 9.8], accel_variance_mps2: [0.02, 0.02, 0.02],
                    step_cadence_spm: Some(105.0), gravity_tilt_deg: [15.0, 0.0], ambient_lux: Some(250.0),
                    screen_orientation_deg: 0, screen_brightness_norm: Some(0.6),
                    battery_level_pct: Some(78), battery_charging: Some(false),
                },
            },
            TelemetryRecord {
                local_seq: LocalSeq::new(1), header: hdr(6, 2, 2, 1_700_000_019_500, 3500),
                payload: TelemetryPayload::LocationFix {
                    latitude_deg: 37.77, longitude_deg: -122.41, accuracy_m: 12.0,
                    altitude_m: None, trigger: LocationFixTrigger::SessionStart,
                },
            },
        ],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_and)).await.unwrap() {
        Some(ServerWsFrame::ReadingPulseAck { acked_cursors, .. }) => {
            for k in TelemetryStreamKind::ALL {
                assert!(acked_cursors.contains(&(k, LocalSeq::new(1))), "missing ack for {k:?}");
            }
        }
        other => panic!("expected 4-stream ReadingPulseAck for Android, got {other:?}"),
    }

    // Desktop queries cross-device book progress list -> returns both Desktop (0.25) & Android (0.72)!
    let qid = query_id(1);
    send_frame(&mut ws_desk, &ClientWsFrame::QueryBookProgressList { query_id: qid, book_id: bid }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_desk)).await.unwrap() {
        Some(ServerWsFrame::BookProgressListReply { query_id: rid, book_id: rbid, device_positions }) => {
            assert_eq!((rid, rbid), (qid, bid));
            assert_eq!(device_positions.len(), 2);
            let desktop_dto = device_positions.iter().find(|d| d.device_id == device_id(1)).unwrap();
            assert_eq!(desktop_dto.platform, ClientPlatform::Linux);
            assert_eq!(desktop_dto.progression, prog_desk);
            let android_dto = device_positions.iter().find(|d| d.device_id == device_id(2)).unwrap();
            assert_eq!(android_dto.platform, ClientPlatform::Android);
            assert_eq!(android_dto.progression, prog_and);
        }
        other => panic!("expected BookProgressListReply, got {other:?}"),
    }

    srv.shutdown().await;
}

#[tokio::test]
async fn ws_enforces_jwt_auth_guards_and_four_phase_state_machine_rejections() {
    let tmp = TempDir::new().unwrap();
    let cfg = test_server_config(tmp.path().to_path_buf(), default_raw_cfg());
    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;
    let uid = user_id(20);
    let now_ms = wall_now_ms();

    // 1) Invalid/malformed JWT -> AuthError.
    let (mut ws_bad_jwt, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_bad_jwt, &ClientWsFrame::Authenticate {
        access_token: "not-a-valid-jwt".to_owned(),
        device_id: device_id(1),
        device_model: dev_model("BadClient"),
        platform: ClientPlatform::Linux,
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_bad_jwt)).await.unwrap() {
        Some(ServerWsFrame::AuthError { code }) => assert_ne!(code, ErrorCode::Unknown),
        other => panic!("expected AuthError on malformed JWT, got {other:?}"),
    }
    assert!(
        timeout(Duration::from_secs(2), recv_frame(&mut ws_bad_jwt)).await.unwrap().is_none(),
        "server MUST close WS connection immediately after AuthError (malformed JWT)"
    );

    // 2) Expired JWT -> AuthError + disconnect.
    let expired_jwt = sign_access_jwt(
        &AccessTokenClaims {
            server_id: srv.server_id, user_id: uid, device_id: device_id(1), session_id: session_id(1),
            issued_at: ts(now_ms - 120_000), expires_at: ts(now_ms - 60_000),
        },
        &cfg.jwt_signing_key,
    ).unwrap();
    let (mut ws_exp, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_exp, &ClientWsFrame::Authenticate {
        access_token: expired_jwt,
        device_id: device_id(1),
        device_model: dev_model("ExpiredClient"),
        platform: ClientPlatform::Linux,
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_exp)).await.unwrap() {
        Some(ServerWsFrame::AuthError { code }) => assert_ne!(code, ErrorCode::Unknown),
        other => panic!("expected AuthError on expired JWT, got {other:?}"),
    }
    assert!(
        timeout(Duration::from_secs(2), recv_frame(&mut ws_exp)).await.unwrap().is_none(),
        "server MUST close WS connection immediately after AuthError (expired JWT)"
    );

    // 3) JWT device_id != Authenticate.device_id -> AuthError + disconnect.
    let valid_jwt_dev1 = sign_user_jwt(&cfg, srv.server_id, uid, device_id(1), session_id(2), now_ms);
    let (mut ws_dev_mismatch, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_dev_mismatch, &ClientWsFrame::Authenticate {
        access_token: valid_jwt_dev1.clone(),
        device_id: device_id(99),
        device_model: dev_model("SpoofDev"),
        platform: ClientPlatform::Linux,
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_dev_mismatch)).await.unwrap() {
        Some(ServerWsFrame::AuthError { code }) => assert_ne!(code, ErrorCode::Unknown),
        other => panic!("expected AuthError on JWT device_id mismatch, got {other:?}"),
    }
    assert!(
        timeout(Duration::from_secs(2), recv_frame(&mut ws_dev_mismatch)).await.unwrap().is_none(),
        "server MUST close WS connection immediately after AuthError (device_id mismatch)"
    );

    // 4) Unauthenticated Subscribe BEFORE Authenticate -> fatal ProtocolError or AuthError + disconnect (never CaughtUp!).
    let (mut ws_unauth_sub, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_unauth_sub, &ClientWsFrame::Subscribe {
        server_id: srv.server_id, after_seq: ServerSeq::ZERO,
        after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_unauth_sub)).await.unwrap() {
        Some(ServerWsFrame::ProtocolError { code, fatal }) => {
            assert_ne!(code, ErrorCode::Unknown);
            assert!(fatal, "unauthenticated Subscribe must be fatal");
        }
        Some(ServerWsFrame::AuthError { code }) => {
            assert_ne!(code, ErrorCode::Unknown);
        }
        other => panic!("expected fatal ProtocolError/AuthError on unauthenticated Subscribe, got {other:?}"),
    }
    assert!(
        timeout(Duration::from_secs(2), recv_frame(&mut ws_unauth_sub)).await.unwrap().is_none(),
        "server MUST close WS connection after unauthenticated Subscribe"
    );

    // 4b) Unauthenticated Push BEFORE Authenticate -> fatal ProtocolError or AuthError + disconnect (never PushAck!).
    let (mut ws_unauth_push, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_unauth_push, &ClientWsFrame::Push {
        batch_id: batch_id(76),
        envelopes: vec![CommandEnvelope {
            command_id: cmd_id(76), precondition_cmd_ids: vec![],
            occurred_at: ts(now_ms), hlc: hlc(now_ms as u64, 0, 1),
            command: LibraryCommand::CreateGroup { group_id: group_id(76), name: gname("Unauth"), parent_id: None },
        }],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_unauth_push)).await.unwrap() {
        Some(ServerWsFrame::ProtocolError { code, fatal }) => {
            assert_ne!(code, ErrorCode::Unknown);
            assert!(fatal, "unauthenticated Push must be fatal");
        }
        Some(ServerWsFrame::AuthError { code }) => {
            assert_ne!(code, ErrorCode::Unknown);
        }
        other => panic!("expected fatal ProtocolError/AuthError on unauthenticated Push, got {other:?}"),
    }
    assert!(
        timeout(Duration::from_secs(2), recv_frame(&mut ws_unauth_push)).await.unwrap().is_none(),
        "server MUST close WS connection after unauthenticated Push"
    );

    // 5) Wrong Subscribe.server_id after valid Authenticate -> fatal ProtocolError + disconnect (never CaughtUp!).
    let (mut ws_wrong_sid, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_wrong_sid, &ClientWsFrame::Authenticate {
        access_token: valid_jwt_dev1.clone(),
        device_id: device_id(1),
        device_model: dev_model("WrongServerId"),
        platform: ClientPlatform::Linux,
    }).await;
    assert!(matches!(recv_frame(&mut ws_wrong_sid).await, Some(ServerWsFrame::AuthOk { .. })));
    send_frame(&mut ws_wrong_sid, &ClientWsFrame::Subscribe {
        server_id: server_id(999), after_seq: ServerSeq::ZERO,
        after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_wrong_sid)).await.unwrap() {
        Some(ServerWsFrame::ProtocolError { code, fatal: true }) => assert_ne!(code, ErrorCode::Unknown),
        other => panic!("expected fatal ProtocolError on wrong Subscribe.server_id, got {other:?}"),
    }
    assert!(
        timeout(Duration::from_secs(2), recv_frame(&mut ws_wrong_sid)).await.unwrap().is_none(),
        "server MUST close WS connection after wrong Subscribe.server_id"
    );

    // 6) Push BEFORE Subscribe/CaughtUp (phase violation right after AuthOk) -> ProtocolError (never PushAck!).
    let jwt_dev2 = sign_user_jwt(&cfg, srv.server_id, uid, device_id(2), session_id(3), now_ms);
    let (mut ws_early_push, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_early_push, &ClientWsFrame::Authenticate {
        access_token: jwt_dev2,
        device_id: device_id(2),
        device_model: dev_model("EarlyPush"),
        platform: ClientPlatform::Linux,
    }).await;
    assert!(matches!(recv_frame(&mut ws_early_push).await, Some(ServerWsFrame::AuthOk { .. })));
    let early_env = CommandEnvelope {
        command_id: cmd_id(77), precondition_cmd_ids: vec![],
        occurred_at: ts(now_ms), hlc: hlc(now_ms as u64, 0, 2),
        command: LibraryCommand::CreateGroup {
            group_id: group_id(77), name: gname("Early"), parent_id: None,
        },
    };
    send_frame(&mut ws_early_push, &ClientWsFrame::Push {
        batch_id: batch_id(77), envelopes: vec![early_env],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_early_push)).await.unwrap() {
        Some(ServerWsFrame::ProtocolError { code, fatal }) => {
            assert_ne!(code, ErrorCode::Unknown);
            if fatal {
                assert!(
                    timeout(Duration::from_secs(2), recv_frame(&mut ws_early_push)).await.unwrap().is_none(),
                    "fatal ProtocolError must be followed by WS close"
                );
            }
        }
        other => panic!("expected ProtocolError on Push before CaughtUp, got {other:?}"),
    }

    srv.shutdown().await;
}

#[tokio::test]
async fn ws_subscribe_enforces_rule_d8_budget_disconnect_and_gate3_timeline_diverged_no_checkpoint() {
    let tmp = TempDir::new().unwrap();
    let mut raw = default_raw_cfg();
    raw.max_unacked_ever_sent = 4;
    let cfg = test_server_config(tmp.path().to_path_buf(), raw);
    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;
    let uid = user_id(30);
    let now_ms = wall_now_ms();

    // 1) Rule D-8(1) WS layer: Subscribe with ever_sent_cmd_ids.len() (5) > max_unacked_ever_sent (4)
    //    MUST reject with SubscribeBudgetExceeded (fatal: true) or close immediately and disconnect!
    let jwt_budget = sign_user_jwt(&cfg, srv.server_id, uid, device_id(1), session_id(1), now_ms);
    let (mut ws_budget, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_budget, &ClientWsFrame::Authenticate {
        access_token: jwt_budget,
        device_id: device_id(1),
        device_model: dev_model("OverBudget"),
        platform: ClientPlatform::Linux,
    }).await;
    assert!(matches!(recv_frame(&mut ws_budget).await, Some(ServerWsFrame::AuthOk { .. })));
    send_frame(&mut ws_budget, &ClientWsFrame::Subscribe {
        server_id: srv.server_id,
        after_seq: ServerSeq::ZERO,
        after_event_id: None,
        after_chain_hash: None,
        ever_sent_cmd_ids: (1u128..=5).map(cmd_id).collect(),
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_budget)).await.unwrap() {
        Some(ServerWsFrame::ProtocolError { code: ErrorCode::SubscribeBudgetExceeded, fatal: true }) => {
            assert!(
                timeout(Duration::from_secs(2), recv_frame(&mut ws_budget)).await.unwrap().is_none(),
                "server MUST close WS connection immediately after SubscribeBudgetExceeded"
            );
        }
        None => {}
        other => panic!(
            "expected fatal SubscribeBudgetExceeded or immediate close on over-budget Subscribe, got {other:?}"
        ),
    }

    // Seed K = 1 committed event on the server so we have a real head_seq = 1 anchor (event_id, chain_hash).
    let jwt_seed = sign_user_jwt(&cfg, srv.server_id, uid, device_id(2), session_id(2), now_ms);
    let (mut ws_seed, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe(&mut ws_seed, jwt_seed, srv.server_id, 2, "Seeder", ClientPlatform::Linux).await;
    send_frame(&mut ws_seed, &ClientWsFrame::Push {
        batch_id: batch_id(301),
        envelopes: vec![CommandEnvelope {
            command_id: cmd_id(301),
            precondition_cmd_ids: vec![],
            occurred_at: ts(now_ms),
            hlc: hlc(now_ms as u64, 0, 2),
            command: LibraryCommand::CreateGroup {
                group_id: group_id(301),
                name: gname("SeedGroup"),
                parent_id: None,
            },
        }],
    }).await;
    let ack = timeout(Duration::from_secs(2), recv_frame(&mut ws_seed)).await.unwrap();
    match ack {
        Some(ServerWsFrame::PushAck { results, .. }) => {
            assert!(matches!(
                results.as_slice(),
                [PushCommandAck::Accepted { server_seq, .. }] if server_seq.get() == 1
            ));
        }
        other => panic!("expected PushAck(seq=1), got {other:?}"),
    }

    // Catch up a clean peer to learn the authoritative (event_id, chain_hash) for server_seq == 1.
    let jwt_peer = sign_user_jwt(&cfg, srv.server_id, uid, device_id(3), session_id(3), now_ms);
    let (mut ws_peer, _) = connect_async(&srv.ws_url).await.unwrap();
    send_frame(&mut ws_peer, &ClientWsFrame::Authenticate {
        access_token: jwt_peer,
        device_id: device_id(3),
        device_model: dev_model("AnchorReader"),
        platform: ClientPlatform::Linux,
    }).await;
    assert!(matches!(recv_frame(&mut ws_peer).await, Some(ServerWsFrame::AuthOk { .. })));
    send_frame(&mut ws_peer, &ClientWsFrame::Subscribe {
        server_id: srv.server_id,
        after_seq: ServerSeq::ZERO,
        after_event_id: None,
        after_chain_hash: None,
        ever_sent_cmd_ids: vec![],
    }).await;
    let mut seq1_anchor = None;
    for _ in 0..8 {
        match timeout(Duration::from_secs(2), recv_frame(&mut ws_peer)).await.unwrap() {
            Some(ServerWsFrame::CaughtUp {
                head_cursor: TimelineCursor::At { server_seq, event_id, chain_hash },
                ..
            }) if server_seq.get() == 1 => {
                seq1_anchor = Some((event_id, chain_hash));
                break;
            }
            Some(_) => continue,
            None => break,
        }
    }
    let (ev1_id, real_chain_hash) = seq1_anchor.expect("peer must catch up to seq = 1");
    let mut bad_chain_bytes = *real_chain_hash.as_bytes();
    bad_chain_bytes[0] ^= 0xFF;
    let bad_chain_hash = ChainHash::from_bytes(bad_chain_bytes);
    let bad_event_id = cmd_id(9_999);

    // 2) Rule D-8(2) Gate ③ at WS layer:
    //    (a) after_seq > head_seq,
    //    (b) after_seq == 0 with non-empty after_chain_hash,
    //    (c) 0 < after_seq <= head_seq with mismatched chain_hash,
    //    (d) 0 < after_seq <= head_seq with mismatched event_id.
    //    ALL MUST emit fatal ProtocolError(TimelineDiverged) as the FIRST frame (never SnapshotBegin / CaughtUp) and disconnect!
    let gate3_cases = [
        (10u128, ServerSeq::new(5), Some(ev1_id), Some(real_chain_hash), "after_seq > head_seq"),
        (11u128, ServerSeq::ZERO, None, Some(real_chain_hash), "after_seq == 0 with non-empty chain_hash"),
        (12u128, ServerSeq::new(1), Some(ev1_id), Some(bad_chain_hash), "after_seq == 1 with mismatched chain_hash"),
        (13u128, ServerSeq::new(1), Some(bad_event_id), Some(real_chain_hash), "after_seq == 1 with mismatched event_id"),
    ];
    for (idx, after_seq, after_event_id, after_chain_hash, label) in gate3_cases {
        let jwt_g3 = sign_user_jwt(&cfg, srv.server_id, uid, device_id(idx), session_id(idx), now_ms);
        let (mut ws_g3, _) = connect_async(&srv.ws_url).await.unwrap();
        send_frame(&mut ws_g3, &ClientWsFrame::Authenticate {
            access_token: jwt_g3,
            device_id: device_id(idx),
            device_model: dev_model("Gate3Probe"),
            platform: ClientPlatform::Linux,
        }).await;
        assert!(matches!(recv_frame(&mut ws_g3).await, Some(ServerWsFrame::AuthOk { .. })));
        send_frame(&mut ws_g3, &ClientWsFrame::Subscribe {
            server_id: srv.server_id,
            after_seq,
            after_event_id,
            after_chain_hash,
            ever_sent_cmd_ids: vec![],
        }).await;
        match timeout(Duration::from_secs(2), recv_frame(&mut ws_g3)).await.unwrap() {
            Some(ServerWsFrame::ProtocolError { code: ErrorCode::TimelineDiverged, fatal: true }) => {}
            other => panic!(
                "Gate 3 ({label}) MUST emit fatal TimelineDiverged as first frame without SnapshotBegin/CaughtUp, got {other:?}"
            ),
        }
        assert!(
            timeout(Duration::from_secs(2), recv_frame(&mut ws_g3)).await.unwrap().is_none(),
            "Gate 3 ({label}) MUST close WS connection immediately after TimelineDiverged"
        );
    }

    drop((ws_seed, ws_peer));
    srv.shutdown().await;
}
