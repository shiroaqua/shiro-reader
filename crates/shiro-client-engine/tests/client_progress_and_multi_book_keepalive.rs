#![cfg(test)]

mod common;

use std::{num::NonZeroUsize, sync::{Arc, Mutex}, time::{Duration, Instant}};
use common::{book_id, dev_model, device_id, driver_cfg, server_id, tel_header, ts, user_id};
use futures_util::{SinkExt, StreamExt};
use shiro_client_engine::{
    BookEvictionHandler, ContentPlaneClient, ContentPlaneLimits, LibrarySchedulerActor, LocalCasStore,
    SyncConnectionSnapshot, SyncEngineActor, SyncEngineBootstrap, WorkspaceHandle,
    validate_client_runtime_config,
};
use shiro_domain::{BookProgression, NavigationLocator, PdfDestination};
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, ClientWsFrame, DeviceBookProgressDto, LocalSeq,
    NonZeroDuration, ProtocolVersion, RawRuntimeConfig, ReaderRenderMode, ServerWsFrame,
    SystemInfoDto, TelemetryPayload, TelemetryStreamKind, TimelineCursor,
};
use tempfile::TempDir;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};

fn short_keepalive_cfg() -> shiro_protocol::ValidatedRuntimeConfig {
    validate_client_runtime_config(RawRuntimeConfig {
        ui_diff_coalesce_window_ms: 40,
        idle_keepalive_min_ms: 120, idle_keepalive_max_ms: 160,
        active_reading_pulse_min_ms: 60, active_reading_pulse_max_ms: 90,
        ws_inbound_idle_timeout_ms: 500, cross_device_progress_query_timeout_ms: 180,
        progress_sample_debounce_min_ms: 1_500, progress_sample_debounce_max_ms: 2_000,
        sensor_aggregation_window_min_ms: 3_000, sensor_aggregation_window_max_ms: 5_000,
        relational_batch_chunk_size: 200, db_max_bind_params: 32_766,
        max_unacked_ever_sent: 500, checkpoint_lag_threshold: 1_000, max_clock_drift_ms: 300_000,
        actor_idle_hibernation_timeout_ms: 60_000, sandbox_task_timeout_ms: 10_000, sandbox_rotation_quota: 50,
    }).unwrap()
}

fn pdf_loc(page: u32) -> NavigationLocator {
    NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } }
}

fn remote_dto(dev: u128, updated_ms: i64, page: u32, prog: f64) -> DeviceBookProgressDto {
    DeviceBookProgressDto {
        device_id: device_id(dev), device_model: dev_model("Peer Reader"), device_alias: None,
        platform: ClientPlatform::Android, updated_at: ts(updated_ms),
        locator: pdf_loc(page), progression: BookProgression::try_new(prog).unwrap(),
    }
}

#[tokio::test]
async fn rule_d9_cross_device_progress_offline_and_triple_filter_negative_cases() {
    let tmp = TempDir::new().unwrap();
    let cfg = short_keepalive_cfg();
    let (sid, uid, bid, local_ts) = (server_id(81), user_id(81), book_id(81), 1_700_000_050_000i64);
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());

    // 1) OfflineLocalOnly -> silent Ok(None) without blocking!
    {
        let mut offline_ws = WorkspaceHandle::open_local(&tmp.path().join("ws_offline"), &driver_cfg()).await.unwrap();
        offline_ws.lsm_store_mut().upsert_local_book_latest_monotonic(&BookLatestPosition {
            book_id: bid, updated_at: ts(local_ts), locator: pdf_loc(10), progression: BookProgression::try_new(0.25).unwrap(),
        }).unwrap();
        let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
        let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(offline_ws.read_pool().clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
        let sched_task = tokio::spawn(sched.run());
        let (engine, handle) = SyncEngineActor::new(offline_ws, Arc::clone(&cas), None, sched_h.clone(), SyncEngineBootstrap {
            device_id: device_id(1), device_model: dev_model("Offline"), platform: ClientPlatform::Linux, runtime_cfg: cfg.clone(), mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        });
        let engine_task = tokio::spawn(engine.run());
        assert_eq!(*handle.status_receiver().borrow(), SyncConnectionSnapshot::OfflineLocalOnly);
        let started = Instant::now();
        assert!(handle.query_cross_device_progress(bid).await.unwrap().is_none());
        assert!(started.elapsed() < Duration::from_millis(150));
        handle.shutdown().await.unwrap();
        let _ = sched_h.shutdown().await;
        let _ = engine_task.await;
        sched_task.abort();
    }

    // 2) Online WS stub returning configurable BookProgressListReply for all Rule D-9(4) negative cases!
    let reply_devices = Arc::new(Mutex::new(Vec::<DeviceBookProgressDto>::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sdev = Arc::clone(&reply_devices);
    let srv = tokio::spawn(async move {
        let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        while let Ok((mut stream, _)) = listener.accept().await {
            let (sdev, sj) = (Arc::clone(&sdev), sys_json.clone());
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws = accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Text(txt))) = ws.next().await {
                        let reply = match serde_json::from_str::<ClientWsFrame>(&txt).unwrap() {
                            ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(local_ts) }),
                            ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(local_ts) }),
                            ClientWsFrame::Ping { .. } => Some(ServerWsFrame::Pong { server_now_ms: ts(local_ts + 100) }),
                            ClientWsFrame::ReadingPulse { .. } => Some(ServerWsFrame::ReadingPulseAck { acked_cursors: vec![], server_now_ms: ts(local_ts + 100) }),
                            ClientWsFrame::QueryBookProgressList { query_id, book_id } => Some(ServerWsFrame::BookProgressListReply {
                                query_id, book_id, device_positions: sdev.lock().unwrap().clone(),
                            }),
                            _ => None,
                        };
                        if let Some(r) = reply { let _ = ws.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await; }
                    }
                } else {
                    let mut req = [0u8; 2048];
                    let _ = stream.read(&mut req).await;
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}", sj.len());
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });

    let mut ws = WorkspaceHandle::open_bound(&tmp.path().join("ws_online"), sid, uid, &driver_cfg()).await.unwrap();
    ws.lsm_store_mut().upsert_local_book_latest_monotonic(&BookLatestPosition {
        book_id: bid, updated_at: ts(local_ts), locator: pdf_loc(10), progression: BookProgression::try_new(0.25).unwrap(),
    }).unwrap();
    let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(ws.read_pool().clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
    let sched_task = tokio::spawn(sched.run());
    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(2)).unwrap(),
    }).unwrap();
    let (engine, handle) = SyncEngineActor::new(ws, cas, Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1), device_model: dev_model("Desktop"), platform: ClientPlatform::Linux, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    handle.update_bearer_token("jwt-neg".into()).await.unwrap();
    handle.trigger_sync_cycle().await.unwrap();
    let mut status_rx = handle.status_receiver();
    timeout(Duration::from_secs(3), async {
        while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
            if status_rx.changed().await.is_err() { break; }
        }
    }).await.unwrap();

    // Negative A: device_id == local_device_id -> Ok(None)!
    *reply_devices.lock().unwrap() = vec![remote_dto(1, local_ts + 49_000, 88, 0.88)];
    assert!(handle.query_cross_device_progress(bid).await.unwrap().is_none());
    // Negative B: updated_at < local_updated_at -> Ok(None)!
    *reply_devices.lock().unwrap() = vec![remote_dto(99, local_ts - 1, 88, 0.88)];
    assert!(handle.query_cross_device_progress(bid).await.unwrap().is_none());
    // Negative C: updated_at == local_updated_at -> Ok(None)!
    *reply_devices.lock().unwrap() = vec![remote_dto(99, local_ts, 88, 0.88)];
    assert!(handle.query_cross_device_progress(bid).await.unwrap().is_none());
    // Negative D: locator == local_locator -> Ok(None)!
    *reply_devices.lock().unwrap() = vec![remote_dto(99, local_ts + 49_000, 10, 0.25)];
    assert!(handle.query_cross_device_progress(bid).await.unwrap().is_none());
    // Mixed: 4 disqualified + 1 qualifying -> ONLY device_id(77) returned!
    *reply_devices.lock().unwrap() = vec![
        remote_dto(1, local_ts + 49_000, 88, 0.88),
        remote_dto(98, local_ts - 10, 70, 0.70),
        remote_dto(97, local_ts, 71, 0.71),
        remote_dto(96, local_ts + 49_000, 10, 0.25),
        remote_dto(77, local_ts + 30_000, 42, 0.60),
    ];
    let prompt = handle.query_cross_device_progress(bid).await.unwrap().unwrap();
    assert_eq!((prompt.newer_remote_devices.len(), prompt.newer_remote_devices.head().device_id), (1, device_id(77)));

    handle.shutdown().await.unwrap();
    let _ = sched_h.shutdown().await;
    let _ = engine_task.await;
    sched_task.abort();
    srv.abort();
}

#[tokio::test]
async fn rule_d9_multi_book_keepalive_switch_and_reading_pulse_ack_cursor_advance() {
    let tmp = TempDir::new().unwrap();
    let ws_root = tmp.path().join("workspaces");
    let cfg = short_keepalive_cfg();
    let (sid, uid, bid1, bid2) = (server_id(82), user_id(82), book_id(11), book_id(12));

    let frames = Arc::new(Mutex::new(Vec::<String>::new()));
    let acked = Arc::new(Mutex::new(Vec::<(TelemetryStreamKind, LocalSeq)>::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (sf, sa) = (Arc::clone(&frames), Arc::clone(&acked));
    let srv = tokio::spawn(async move {
        let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        while let Ok((mut stream, _)) = listener.accept().await {
            let (sf, sa, sj) = (Arc::clone(&sf), Arc::clone(&sa), sys_json.clone());
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws = accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Text(txt))) = ws.next().await {
                        let reply = match serde_json::from_str::<ClientWsFrame>(&txt).unwrap() {
                            ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Ping { .. } => {
                                sf.lock().unwrap().push("ping".into());
                                Some(ServerWsFrame::Pong { server_now_ms: ts(1_700_000_000_100) })
                            }
                            ClientWsFrame::ReadingPulse { telemetry_batch, .. } => {
                                sf.lock().unwrap().push("pulse".into());
                                let cursors: Vec<_> = telemetry_batch.iter().map(|r| (r.stream_kind(), r.local_seq)).collect();
                                sa.lock().unwrap().extend(cursors.iter().copied());
                                Some(ServerWsFrame::ReadingPulseAck { acked_cursors: cursors, server_now_ms: ts(1_700_000_000_200) })
                            }
                            ClientWsFrame::TelemetryBatch { records, .. } => {
                                let cursors: Vec<_> = records.iter().map(|r| (r.stream_kind(), r.local_seq)).collect();
                                sa.lock().unwrap().extend(cursors.iter().copied());
                                Some(ServerWsFrame::ReadingPulseAck { acked_cursors: cursors, server_now_ms: ts(1_700_000_000_250) })
                            }
                            _ => None,
                        };
                        if let Some(r) = reply { let _ = ws.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await; }
                    }
                } else {
                    let mut req = [0u8; 2048];
                    let _ = stream.read(&mut req).await;
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}", sj.len());
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });

    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());
    let ws = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(ws.read_pool().clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
    let sched_task = tokio::spawn(sched.run());
    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(2)).unwrap(),
    }).unwrap();
    let (engine, handle) = SyncEngineActor::new(ws, cas, Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1), device_model: dev_model("Desktop"), platform: ClientPlatform::Linux, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    handle.update_bearer_token("jwt-multi".into()).await.unwrap();
    handle.trigger_sync_cycle().await.unwrap();
    let mut status_rx = handle.status_receiver();
    timeout(Duration::from_secs(3), async {
        while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
            if status_rx.changed().await.is_err() { break; }
        }
    }).await.unwrap();

    // Open BOTH bid1 and bid2 -> ActiveReading with 2 open books; closing ONLY bid1 keeps ActiveReading!
    let _ = handle.on_book_opened(bid1).await.unwrap();
    let _ = handle.on_book_opened(bid2).await.unwrap();
    let mk_prog = |page, p, closing| TelemetryPayload::ProgressSample {
        locator: pdf_loc(page), chapter_index: Some(1), progression: BookProgression::try_new(p).unwrap(),
        visible_start_offset: None, visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: closing,
    };
    handle.record_telemetry(tel_header(1, bid1, 1_700_000_010_000, 1000), mk_prog(5, 0.15, false)).await.unwrap();
    handle.on_book_closed(bid1, (tel_header(2, bid1, 1_700_000_011_000, 1100), mk_prog(6, 0.20, true)), tel_header(3, bid1, 1_700_000_011_001, 1101)).await.unwrap();
    assert!(matches!(*handle.status_receiver().borrow(), SyncConnectionSnapshot::OnlineFullDuplex { active_reading: true, .. }));
    timeout(Duration::from_secs(2), async {
        while !acked.lock().unwrap().iter().any(|(k, _)| *k == TelemetryStreamKind::Progress) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    frames.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_millis(240)).await;
    {
        let log = frames.lock().unwrap();
        assert!(log.iter().any(|f| f == "pulse"));
        assert!(log.iter().all(|f| f != "ping"));
    }

    // Close LAST book bid2 -> switches to IdleUi: Ping resumes & ReadingPulse stops!
    handle.on_book_closed(bid2, (tel_header(4, bid2, 1_700_000_012_000, 1200), mk_prog(9, 0.35, true)), tel_header(5, bid2, 1_700_000_012_001, 1201)).await.unwrap();
    assert!(matches!(*handle.status_receiver().borrow(), SyncConnectionSnapshot::OnlineFullDuplex { active_reading: false, .. }));
    tokio::time::sleep(Duration::from_millis(60)).await;
    frames.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_millis(340)).await;
    {
        let log = frames.lock().unwrap();
        assert!(log.iter().any(|f| f == "ping"));
        assert!(log.iter().all(|f| f != "pulse"));
    }

    handle.shutdown().await.unwrap();
    let _ = sched_h.shutdown().await;
    let _ = engine_task.await;
    sched_task.abort();
    srv.abort();

    let max_prog = acked.lock().unwrap().iter().filter(|(k, _)| *k == TelemetryStreamKind::Progress).map(|(_, s)| *s).max().unwrap();
    assert!(max_prog > LocalSeq::ZERO);
    let reopened = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    assert!(reopened.lsm_store().get_upload_cursor(TelemetryStreamKind::Progress).unwrap() >= max_prog);
    assert_eq!(reopened.close_and_checkpoint().await.unwrap().busy, 0);
}
