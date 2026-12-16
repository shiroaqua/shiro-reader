#![cfg(test)]

mod common;

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use common::{
    TestServerHandle, batch_id, book_id, cmd_id, default_raw_cfg, dev_model, device_id, gname,
    group_id, hlc, query_id, record_id, session_id, sign_user_jwt, test_server_config, ts, user_id,
};
use futures_util::{SinkExt, StreamExt};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    ClientPlatform, ClientWsFrame, CommandEnvelope, InteractionEventKind, LibraryCommand, LocalSeq,
    MonotonicMillis, PauseEpoch, PushCommandAck, ServerSeq, ServerWsFrame, TelemetryCommonHeader,
    TelemetryPayload, TelemetryRecord, TelemetryStreamKind, TzOffsetMinutes,
};
use shiro_server::ws::{WsConnectionIdleTracker, dispatch_client_ws_frame};
use tempfile::TempDir;
use tokio::time::{Instant, timeout};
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

fn wall_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn group_envelope(n: u128, dev_n: u128, wall_ms: u64, name: &str) -> CommandEnvelope {
    CommandEnvelope {
        command_id: cmd_id(n),
        precondition_cmd_ids: vec![],
        occurred_at: ts(wall_ms as i64),
        hlc: hlc(wall_ms, 0, dev_n),
        command: LibraryCommand::CreateGroup {
            group_id: group_id(n),
            name: gname(name),
            parent_id: None,
        },
    }
}

async fn auth_and_subscribe_genesis(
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
    assert!(matches!(
        timeout(Duration::from_secs(2), recv_frame(ws)).await.unwrap(),
        Some(ServerWsFrame::AuthOk { .. }),
    ));
    send_frame(ws, &ClientWsFrame::Subscribe {
        server_id: srv_id,
        after_seq: ServerSeq::ZERO,
        after_event_id: None,
        after_chain_hash: None,
        ever_sent_cmd_ids: vec![],
    }).await;
    assert!(matches!(
        timeout(Duration::from_secs(2), recv_frame(ws)).await.unwrap(),
        Some(ServerWsFrame::CaughtUp { .. }),
    ));
}

#[tokio::test]
async fn ws_gate1_device_fencing_disconnects_old_resets_drift_latch_and_preserves_peer() {
    let tmp = TempDir::new().unwrap();
    let drift_ms: u64 = 60_000;
    let mut raw = default_raw_cfg();
    raw.max_clock_drift_ms = drift_ms;
    let cfg = test_server_config(tmp.path().to_path_buf(), raw);
    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;

    let uid = user_id(40);
    let now_i64 = wall_now_ms() as i64;

    // 1) Establish ws_old for (uid, device 1) and peer ws_peer for (uid, device 2).
    let jwt_old = sign_user_jwt(&cfg, srv.server_id, uid, device_id(1), session_id(1), now_i64);
    let (mut ws_old, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe_genesis(&mut ws_old, jwt_old, srv.server_id, 1, "DeskOld", ClientPlatform::Linux).await;

    let jwt_peer = sign_user_jwt(&cfg, srv.server_id, uid, device_id(2), session_id(2), now_i64);
    let (mut ws_peer, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe_genesis(&mut ws_peer, jwt_peer, srv.server_id, 2, "PeerPhone", ClientPlatform::Android).await;

    // 2) Put ws_old into ClockDriftPaused using live SystemTime::now() + drift_ms + 120_000.
    let drift_base_ms = wall_now_ms();
    send_frame(&mut ws_old, &ClientWsFrame::Push {
        batch_id: batch_id(401),
        envelopes: vec![group_envelope(401, 1, drift_base_ms + drift_ms + 120_000, "FutureDrifted")],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_old)).await.unwrap() {
        Some(ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms }) => {
            assert_eq!(pause_epoch.as_u64(), 1);
            assert!(
                server_now_ms.as_millis() >= drift_base_ms as i64
                    && server_now_ms.as_millis() < (drift_base_ms + drift_ms + 120_000) as i64,
                "ClockDriftPaused server_now_ms must reflect live server clock >= drift_base_ms, got {server_now_ms:?}",
            );
        }
        other => panic!("expected ClockDriftPaused(epoch=1) on ws_old, got {other:?}"),
    }

    // 3) Gate ①: Establish ws_new on the SAME (uid, device 1) and Subscribe.
    let jwt_new = sign_user_jwt(&cfg, srv.server_id, uid, device_id(1), session_id(3), wall_now_ms() as i64);
    let (mut ws_new, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe_genesis(&mut ws_new, jwt_new, srv.server_id, 1, "DeskNew", ClientPlatform::Linux).await;

    // 4) ws_old MUST immediately receive fatal DeviceFenced (or direct Close) and disconnect!
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_old)).await.unwrap() {
        Some(ServerWsFrame::ProtocolError { code: ErrorCode::DeviceFenced, fatal: true }) => {
            assert!(
                timeout(Duration::from_secs(2), recv_frame(&mut ws_old)).await.unwrap().is_none(),
                "server MUST immediately close fenced ws_old after DeviceFenced",
            );
        }
        None => {}
        other => panic!("expected fatal DeviceFenced or immediate WS close on ws_old, got {other:?}"),
    }
    drop(ws_old);
    // Allow old WS disconnect cleanup to finish so a buggy session_id-unaware teardown would be exposed.
    tokio::time::sleep(Duration::from_millis(50)).await;

    // 5) ws_new MUST push directly WITHOUT ResumePush (drift latch reset & session preserved after ws_old teardown)!
    let push_now_ms = wall_now_ms();
    send_frame(&mut ws_new, &ClientWsFrame::Push {
        batch_id: batch_id(402),
        envelopes: vec![group_envelope(402, 1, push_now_ms, "PostFenceHealthy")],
    }).await;
    let (seq1, cid1, chain1) = match timeout(Duration::from_secs(2), recv_frame(&mut ws_new)).await.unwrap() {
        Some(ServerWsFrame::PushAck { batch_id: bid, results, server_now_ms }) => {
            assert_eq!(bid, batch_id(402));
            assert!(server_now_ms.as_millis() >= push_now_ms as i64);
            match results.as_slice() {
                [PushCommandAck::Accepted { server_seq, command_id, chain_hash, .. }] => {
                    assert_eq!(server_seq.get(), 1);
                    assert_eq!(*command_id, cmd_id(402));
                    (*server_seq, *command_id, *chain_hash)
                }
                other => panic!("expected single Accepted(seq=1) on ws_new, got {other:?}"),
            }
        }
        other => panic!("expected PushAck on ws_new without ResumePush, got {other:?}"),
    };

    // 6) Peer device ws_peer MUST remain unaffected: receives ServerDelta(seq=1) and can push seq=2!
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_peer)).await.unwrap() {
        Some(ServerWsFrame::ServerDelta { server_seq, event_id, chain_hash, .. }) => {
            assert_eq!((server_seq, event_id, chain_hash), (seq1, cid1, chain1));
        }
        other => panic!("expected live ServerDelta(seq=1) on unaffected ws_peer, got {other:?}"),
    }
    let peer_now_ms = wall_now_ms();
    send_frame(&mut ws_peer, &ClientWsFrame::Push {
        batch_id: batch_id(403),
        envelopes: vec![group_envelope(403, 2, peer_now_ms, "PeerStillAlive")],
    }).await;
    match timeout(Duration::from_secs(2), recv_frame(&mut ws_peer)).await.unwrap() {
        Some(ServerWsFrame::PushAck { batch_id: bid, results, .. }) => {
            assert_eq!(bid, batch_id(403));
            assert!(matches!(
                results.as_slice(),
                [PushCommandAck::Accepted { server_seq, command_id, .. }]
                if server_seq.get() == 2 && *command_id == cmd_id(403),
            ));
        }
        other => panic!("expected PushAck(seq=2) on ws_peer, got {other:?}"),
    }

    drop((ws_new, ws_peer));
    srv.shutdown().await;
}

#[tokio::test]
async fn ws_keepalive_push_drift_resume_push_and_telemetry_batch_span_idle_timeout() {
    let tmp = TempDir::new().unwrap();
    let drift_ms: u64 = 60_000;
    let mut raw = default_raw_cfg();
    raw.ws_inbound_idle_timeout_ms = 350;
    raw.idle_keepalive_min_ms = 100;
    raw.idle_keepalive_max_ms = 150;
    raw.active_reading_pulse_min_ms = 50;
    raw.active_reading_pulse_max_ms = 80;
    raw.max_clock_drift_ms = drift_ms;
    let cfg = test_server_config(tmp.path().to_path_buf(), raw);
    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;

    // Socket 1: Periodic Push ONLY (ZERO Ping / ReadingPulse) spanning 800ms > 2 * 350ms!
    let uid_push = user_id(41);
    let jwt_push = sign_user_jwt(&cfg, srv.server_id, uid_push, device_id(1), session_id(11), wall_now_ms() as i64);
    let (mut ws_push, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe_genesis(&mut ws_push, jwt_push, srv.server_id, 1, "PushKeepalive", ClientPlatform::Linux).await;
    for i in 1u64..=8 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let idx = 410 + u128::from(i);
        send_frame(&mut ws_push, &ClientWsFrame::Push {
            batch_id: batch_id(idx),
            envelopes: vec![group_envelope(idx, 1, wall_now_ms(), &format!("KeepAlivePush-{i}"))],
        }).await;
        match timeout(Duration::from_secs(1), recv_frame(&mut ws_push)).await.unwrap() {
            Some(ServerWsFrame::PushAck { batch_id: bid, results, server_now_ms }) => {
                assert_eq!(bid, batch_id(idx));
                assert!(server_now_ms.as_millis() > 1_000_000_000_000);
                assert!(matches!(
                    results.as_slice(),
                    [PushCommandAck::Accepted { server_seq, command_id, .. }]
                    if server_seq.get() == i && *command_id == cmd_id(idx),
                ));
            }
            other => panic!("Push-only keepalive failed at tick {i}: expected PushAck, got {other:?}"),
        }
    }
    drop(ws_push);

    // Socket 2: ClockDriftPaused -> wrong-epoch ResumePush ONLY keepalive (> 2 * 350ms) stays latched ->
    //           matching-epoch ResumePush unlocks -> subsequent healthy Push gets Accepted(seq = 2)!
    let uid_drift = user_id(42);
    let jwt_drift = sign_user_jwt(&cfg, srv.server_id, uid_drift, device_id(1), session_id(12), wall_now_ms() as i64);
    let (mut ws_drift, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe_genesis(&mut ws_drift, jwt_drift, srv.server_id, 1, "DriftResume", ClientPlatform::Linux).await;

    // Seed healthy seq = 1.
    send_frame(&mut ws_drift, &ClientWsFrame::Push {
        batch_id: batch_id(420),
        envelopes: vec![group_envelope(420, 1, wall_now_ms(), "BaselineSeq1")],
    }).await;
    match timeout(Duration::from_secs(1), recv_frame(&mut ws_drift)).await.unwrap() {
        Some(ServerWsFrame::PushAck { results, .. }) => {
            assert!(matches!(results.as_slice(), [PushCommandAck::Accepted { server_seq, .. }] if server_seq.get() == 1));
        }
        other => panic!("expected baseline PushAck(seq=1), got {other:?}"),
    }

    // Trigger ClockDriftPaused(epoch = 1) using live SystemTime::now().
    let drift1_base = wall_now_ms();
    send_frame(&mut ws_drift, &ClientWsFrame::Push {
        batch_id: batch_id(421),
        envelopes: vec![group_envelope(421, 1, drift1_base + drift_ms + 120_000, "OverDrift1")],
    }).await;
    let (ep1, srv_now1) = match timeout(Duration::from_secs(1), recv_frame(&mut ws_drift)).await.unwrap() {
        Some(ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms }) => (pause_epoch, server_now_ms),
        other => panic!("expected ClockDriftPaused(epoch=1), got {other:?}"),
    };
    assert_eq!(ep1.as_u64(), 1);
    assert!(
        srv_now1.as_millis() >= drift1_base as i64
            && srv_now1.as_millis() < (drift1_base + drift_ms + 120_000) as i64,
        "ClockDriftPaused server_now_ms must reflect live server clock >= drift1_base, got {srv_now1:?}",
    );

    // While drift_paused == true, healthy Push MUST be zero-write dropped (neither PushAck nor close).
    send_frame(&mut ws_drift, &ClientWsFrame::Push {
        batch_id: batch_id(422),
        envelopes: vec![group_envelope(422, 1, wall_now_ms(), "DroppedWhileLatched1")],
    }).await;
    if let Ok(frame) = timeout(Duration::from_millis(100), recv_frame(&mut ws_drift)).await {
        panic!("Push while drift_paused == true must be silently dropped without frame or disconnect, got {frame:?}");
    }

    // Keep connection alive for 800ms (> 2 * 350ms) sending ONLY wrong-epoch ResumePush (ZERO Ping/ReadingPulse/Push)!
    for i in 0..8u64 {
        let wrong_ep = if i % 2 == 0 { PauseEpoch::ZERO } else { PauseEpoch::new(99) };
        send_frame(&mut ws_drift, &ClientWsFrame::ResumePush { pause_epoch: wrong_ep }).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Wrong-epoch ResumePush MUST NOT unlock drift_paused AND connection MUST still be open (timeout Err, not Ok(None))!
    send_frame(&mut ws_drift, &ClientWsFrame::Push {
        batch_id: batch_id(423),
        envelopes: vec![group_envelope(423, 1, wall_now_ms(), "StillLatchedAfterWrongResume")],
    }).await;
    if let Ok(frame) = timeout(Duration::from_millis(100), recv_frame(&mut ws_drift)).await {
        panic!(
            "wrong-epoch ResumePush must keep socket alive AND keep drift_paused latched (no PushAck/close), got {frame:?}"
        );
    }

    // Matching-epoch ResumePush(ep1) unlocks drift_paused -> next healthy Push MUST succeed with seq = 2!
    send_frame(&mut ws_drift, &ClientWsFrame::ResumePush { pause_epoch: ep1 }).await;
    send_frame(&mut ws_drift, &ClientWsFrame::Push {
        batch_id: batch_id(424),
        envelopes: vec![group_envelope(424, 1, wall_now_ms(), "UnlockedAfterValidResume")],
    }).await;
    match timeout(Duration::from_secs(1), recv_frame(&mut ws_drift)).await.unwrap() {
        Some(ServerWsFrame::PushAck { batch_id: bid, results, .. }) => {
            assert_eq!(bid, batch_id(424));
            assert!(matches!(
                results.as_slice(),
                [PushCommandAck::Accepted { server_seq, command_id, .. }]
                if server_seq.get() == 2 && *command_id == cmd_id(424),
            ));
        }
        other => panic!("expected PushAck(seq=2) after matching ResumePush(ep1), got {other:?}"),
    }

    // Second over-drift increments pause_epoch to 2 and ResumePush(ep2) unlocks for seq = 3.
    let drift2_base = wall_now_ms();
    send_frame(&mut ws_drift, &ClientWsFrame::Push {
        batch_id: batch_id(425),
        envelopes: vec![group_envelope(425, 1, drift2_base + drift_ms + 240_000, "OverDrift2")],
    }).await;
    let ep2 = match timeout(Duration::from_secs(1), recv_frame(&mut ws_drift)).await.unwrap() {
        Some(ServerWsFrame::ClockDriftPaused { pause_epoch, server_now_ms }) => {
            assert_eq!(pause_epoch.as_u64(), 2);
            assert!(server_now_ms.as_millis() >= drift2_base as i64 && server_now_ms.as_millis() >= srv_now1.as_millis());
            pause_epoch
        }
        other => panic!("expected second ClockDriftPaused(epoch=2), got {other:?}"),
    };
    send_frame(&mut ws_drift, &ClientWsFrame::ResumePush { pause_epoch: ep2 }).await;
    send_frame(&mut ws_drift, &ClientWsFrame::Push {
        batch_id: batch_id(426),
        envelopes: vec![group_envelope(426, 1, wall_now_ms(), "UnlockedEpoch2")],
    }).await;
    match timeout(Duration::from_secs(1), recv_frame(&mut ws_drift)).await.unwrap() {
        Some(ServerWsFrame::PushAck { results, .. }) => {
            assert!(matches!(results.as_slice(), [PushCommandAck::Accepted { server_seq, .. }] if server_seq.get() == 3));
        }
        other => panic!("expected PushAck(seq=3) after ResumePush(ep2), got {other:?}"),
    }
    drop(ws_drift);

    // Socket 3: Standalone TelemetryBatch ONLY (ZERO Ping / ReadingPulse / Push / ResumePush) spanning 800ms > 2 * 350ms!
    let uid_tel = user_id(43);
    let sess_tel = session_id(13);
    let jwt_tel = sign_user_jwt(&cfg, srv.server_id, uid_tel, device_id(1), sess_tel, wall_now_ms() as i64);
    let (mut ws_tel, _) = connect_async(&srv.ws_url).await.unwrap();
    auth_and_subscribe_genesis(&mut ws_tel, jwt_tel, srv.server_id, 1, "TelemetryOnly", ClientPlatform::Linux).await;
    let mut prev_tel_srv_ms = 0i64;
    for i in 1u64..=8 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let now_i64 = wall_now_ms() as i64;
        send_frame(&mut ws_tel, &ClientWsFrame::TelemetryBatch {
            client_wall_ms: ts(now_i64),
            records: vec![TelemetryRecord {
                local_seq: LocalSeq::new(i),
                header: TelemetryCommonHeader {
                    record_id: record_id(430 + u128::from(i)),
                    user_id: uid_tel,
                    device_id: device_id(1),
                    session_id: sess_tel,
                    book_id: book_id(43),
                    wall_time_ms: ts(now_i64),
                    tz_offset_min: TzOffsetMinutes::try_new(0).unwrap(),
                    monotonic_ms: MonotonicMillis::new(i * 100),
                },
                payload: TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionOpen },
            }],
        }).await;
        match timeout(Duration::from_secs(1), recv_frame(&mut ws_tel)).await.unwrap() {
            Some(ServerWsFrame::ReadingPulseAck { acked_cursors, server_now_ms }) => {
                assert!(server_now_ms.as_millis() > 1_000_000_000_000);
                assert!(server_now_ms.as_millis() >= prev_tel_srv_ms);
                prev_tel_srv_ms = server_now_ms.as_millis();
                assert!(
                    acked_cursors.contains(&(TelemetryStreamKind::Interaction, LocalSeq::new(i))),
                    "TelemetryBatch keepalive tick {i} must ack Interaction LocalSeq({i}), got {acked_cursors:?}",
                );
            }
            other => panic!("TelemetryBatch-only keepalive failed at tick {i}: expected ReadingPulseAck, got {other:?}"),
        }
    }
    drop(ws_tel);

    srv.shutdown().await;
}

#[tokio::test]
async fn ws_idle_tracker_and_dispatch_refresh_all_five_rule_d9_activity_frames() {
    let tmp = TempDir::new().unwrap();
    let cfg = test_server_config(tmp.path().to_path_buf(), default_raw_cfg());
    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;

    let t0 = Instant::now();
    let t1 = t0 + Duration::from_secs(1);
    let t2 = t0 + Duration::from_secs(2);
    let t3 = t0 + Duration::from_secs(3);
    let t4 = t0 + Duration::from_secs(4);
    let t5 = t0 + Duration::from_secs(5);
    let t6 = t0 + Duration::from_secs(6);

    let mut direct_tracker = WsConnectionIdleTracker::new(t0);
    assert_eq!(direct_tracker.last_inbound_at(), t0);
    direct_tracker.mark_inbound(t1);
    assert_eq!(direct_tracker.last_inbound_at(), t1);

    let mut idle = WsConnectionIdleTracker::new(t0);
    let now_ts = ts(wall_now_ms() as i64);

    // 1) Ping refreshes last_inbound_at
    let _ = dispatch_client_ws_frame(&srv.state, &mut idle, ClientWsFrame::Ping { client_wall_ms: now_ts }, t1).await;
    assert_eq!(idle.last_inbound_at(), t1, "Ping must refresh last_inbound_at");

    // 2) Push refreshes last_inbound_at
    let _ = dispatch_client_ws_frame(
        &srv.state,
        &mut idle,
        ClientWsFrame::Push { batch_id: batch_id(440), envelopes: vec![] },
        t2,
    ).await;
    assert_eq!(idle.last_inbound_at(), t2, "Push must refresh last_inbound_at");

    // 3) ResumePush refreshes last_inbound_at
    let _ = dispatch_client_ws_frame(
        &srv.state,
        &mut idle,
        ClientWsFrame::ResumePush { pause_epoch: PauseEpoch::new(1) },
        t3,
    ).await;
    assert_eq!(idle.last_inbound_at(), t3, "ResumePush must refresh last_inbound_at");

    // 4) ReadingPulse refreshes last_inbound_at
    let _ = dispatch_client_ws_frame(
        &srv.state,
        &mut idle,
        ClientWsFrame::ReadingPulse {
            client_wall_ms: now_ts,
            latest_positions: vec![],
            telemetry_batch: vec![],
        },
        t4,
    ).await;
    assert_eq!(idle.last_inbound_at(), t4, "ReadingPulse must refresh last_inbound_at");

    // 5) TelemetryBatch refreshes last_inbound_at
    let _ = dispatch_client_ws_frame(
        &srv.state,
        &mut idle,
        ClientWsFrame::TelemetryBatch { client_wall_ms: now_ts, records: vec![] },
        t5,
    ).await;
    assert_eq!(idle.last_inbound_at(), t5, "TelemetryBatch must refresh last_inbound_at");

    // Non-keepalive QueryBookProgressList is NOT listed in Rule D-9(3) and must not advance last_inbound_at.
    let _ = dispatch_client_ws_frame(
        &srv.state,
        &mut idle,
        ClientWsFrame::QueryBookProgressList { query_id: query_id(440), book_id: book_id(440) },
        t6,
    ).await;
    assert_eq!(idle.last_inbound_at(), t5, "QueryBookProgressList must not refresh last_inbound_at");

    srv.shutdown().await;
}
