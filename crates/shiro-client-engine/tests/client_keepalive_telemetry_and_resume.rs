#![cfg(test)]

mod common;

use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}},
    time::{Duration, Instant},
};
use common::{book_id, dev_model, device_id, driver_cfg, server_id, tel_header, ts, user_id};
use futures_util::{SinkExt, StreamExt};
use shiro_client_engine::{
    BookEvictionHandler, ContentPlaneClient, ContentPlaneLimits, LibrarySchedulerActor, LocalCasStore,
    SyncConnectionSnapshot, SyncEngineActor, SyncEngineBootstrap, WorkspaceHandle,
    validate_client_runtime_config,
    workspace::{flush_book_close_or_eviction_tail, open_book_instant_resume, record_local_telemetry_event},
};
use shiro_domain::{BookProgression, NavigationLocator, PdfDestination, UserId};
use shiro_protocol::{
    BookLatestPosition, ClientPlatform, ClientWsFrame, DeviceBookProgressDto, InteractionEventKind,
    LocalSeq, LocationFixTrigger, NonZeroDuration, PageTurnDirection, ProtocolVersion,
    RawRuntimeConfig, ReaderRenderMode, ServerWsFrame, SystemInfoDto, TelemetryPayload,
    TelemetryStreamKind, TimelineCursor,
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

#[tokio::test]
async fn open_book_local_resume_4stream_offline_buffer_cursor_resume_and_closing_tail_flush() {
    let tmp = TempDir::new().unwrap();
    let mut ws = WorkspaceHandle::open_local(&tmp.path().join("workspaces"), &driver_cfg()).await.unwrap();
    let bid = book_id(1);
    let loc1 = NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 3 } };
    let loc2 = NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 9 } };
    let (prog1, prog2) = (BookProgression::try_new(0.15).unwrap(), BookProgression::try_new(0.45).unwrap());

    let state = ws.state().clone();
    let r_prog = record_local_telemetry_event(ws.lsm_store_mut(), &state, tel_header(1, bid, 10_000, 1000),
        TelemetryPayload::ProgressSample {
            locator: loc1, chapter_index: Some(1), progression: prog1, visible_start_offset: None,
            visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: false,
        }).unwrap();
    assert_eq!(r_prog.recorded_user_id, None);
    let r_int = record_local_telemetry_event(ws.lsm_store_mut(), &state, tel_header(2, bid, 10_500, 1500),
        TelemetryPayload::InteractionEvent { kind: InteractionEventKind::PageTurn { direction: PageTurnDirection::Forward, page_delta: 1 } }).unwrap();
    let r_sens = record_local_telemetry_event(ws.lsm_store_mut(), &state, tel_header(3, bid, 11_000, 2000),
        TelemetryPayload::SensorWindow {
            window_duration_ms: 4000, accel_mean_mps2: [0.0, 0.0, 9.8], accel_variance_mps2: [0.01, 0.01, 0.01],
            step_cadence_spm: None, gravity_tilt_deg: [10.0, 0.0], ambient_lux: Some(180.0),
            screen_orientation_deg: 0, screen_brightness_norm: Some(0.5), battery_level_pct: Some(90), battery_charging: Some(true),
        }).unwrap();
    let r_loc = record_local_telemetry_event(ws.lsm_store_mut(), &state, tel_header(4, bid, 11_500, 2500),
        TelemetryPayload::LocationFix { latitude_deg: 51.50, longitude_deg: -0.12, accuracy_m: 10.0, altitude_m: None, trigger: LocationFixTrigger::SessionStart }).unwrap();

    assert_eq!(open_book_instant_resume(ws.lsm_store(), bid).unwrap().unwrap().progression, prog1);

    ws.lsm_store_mut().advance_upload_cursors(&[(TelemetryStreamKind::Progress, r_prog.local_seq), (TelemetryStreamKind::Interaction, r_int.local_seq)]).unwrap();
    assert_eq!(ws.lsm_store().get_upload_cursor(TelemetryStreamKind::Progress).unwrap(), r_prog.local_seq);
    assert_eq!(ws.lsm_store().get_upload_cursor(TelemetryStreamKind::Interaction).unwrap(), r_int.local_seq);
    let pending = ws.lsm_store().read_pending_upload_batch(NonZeroUsize::new(32).unwrap()).unwrap();
    assert!(pending.iter().any(|r| r.stream_kind() == TelemetryStreamKind::Sensor && r.local_seq == r_sens.local_seq));
    assert!(pending.iter().any(|r| r.stream_kind() == TelemetryStreamKind::Location && r.local_seq == r_loc.local_seq));
    assert!(!pending.iter().any(|r| r.stream_kind() == TelemetryStreamKind::Progress));

    // Rule D-9(3): Closing/eviction tail flush emits exact [ProgressSample(is_closing_flush=true), InteractionEvent(SessionClose)]!
    let flushed = flush_book_close_or_eviction_tail(
        ws.lsm_store_mut(), &state, tel_header(5, bid, 11_600, 2600),
        TelemetryPayload::ProgressSample {
            locator: loc2.clone(), chapter_index: Some(2), progression: prog2, visible_start_offset: None,
            visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: true,
        },
        tel_header(6, bid, 11_601, 2601),
    ).unwrap();
    assert_eq!(flushed.len(), 2);
    assert_eq!((flushed[0].recorded_user_id, flushed[1].recorded_user_id), (None, None));
    assert!(matches!(&flushed[0].payload, TelemetryPayload::ProgressSample { locator, progression, is_closing_flush: true, .. } if *locator == loc2 && *progression == prog2));
    assert!(matches!(&flushed[1].payload, TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionClose }));
    assert_eq!(open_book_instant_resume(ws.lsm_store(), bid).unwrap().unwrap().progression, prog2);
    assert_eq!(ws.close_and_checkpoint().await.unwrap().busy, 0);
}

#[tokio::test]
async fn dual_mode_keepalive_and_cross_device_progress_prompt_with_timeout_silent_fallback() {
    let tmp = TempDir::new().unwrap();
    let ws_root = tmp.path().join("workspaces");
    let cfg = short_keepalive_cfg();
    let (sid, uid, bid) = (server_id(1), user_id(1), book_id(1));

    let (seen_sys_info, seen_ping, seen_pulse, stall_query) = (
        Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)),
    );
    let received = Arc::new(Mutex::new(Vec::<String>::new()));
    let acked_log = Arc::new(Mutex::new(Vec::<(TelemetryStreamKind, LocalSeq)>::new()));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (sinfo, sp, spulse, sstall, srec, sacked) = (
        Arc::clone(&seen_sys_info), Arc::clone(&seen_ping), Arc::clone(&seen_pulse),
        Arc::clone(&stall_query), Arc::clone(&received), Arc::clone(&acked_log),
    );
    let ws_task = tokio::spawn(async move {
        let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        while let Ok((mut stream, _)) = listener.accept().await {
            let (sinfo, sp, spulse, sstall, srec, sacked, sb) = (
                Arc::clone(&sinfo), Arc::clone(&sp), Arc::clone(&spulse),
                Arc::clone(&sstall), Arc::clone(&srec), Arc::clone(&sacked), sys_json.clone(),
            );
            tokio::spawn(async move {
                let mut peek = [0u8; 1024];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws = accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Text(txt))) = ws.next().await {
                        let frame: ClientWsFrame = serde_json::from_str(&txt).unwrap();
                        let reply = match frame {
                            ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Ping { .. } => {
                                sp.store(true, Ordering::Release);
                                srec.lock().unwrap().push("ping".into());
                                Some(ServerWsFrame::Pong { server_now_ms: ts(1_700_000_000_100) })
                            }
                            ClientWsFrame::ReadingPulse { telemetry_batch, .. } => {
                                spulse.store(true, Ordering::Release);
                                srec.lock().unwrap().push("pulse".into());
                                let acks: Vec<_> = telemetry_batch.iter().map(|r| (r.stream_kind(), r.local_seq)).collect();
                                sacked.lock().unwrap().extend(acks.iter().copied());
                                Some(ServerWsFrame::ReadingPulseAck { acked_cursors: acks, server_now_ms: ts(1_700_000_000_200) })
                            }
                            ClientWsFrame::TelemetryBatch { records, .. } => {
                                let acks: Vec<_> = records.iter().map(|r| (r.stream_kind(), r.local_seq)).collect();
                                sacked.lock().unwrap().extend(acks.iter().copied());
                                Some(ServerWsFrame::ReadingPulseAck { acked_cursors: acks, server_now_ms: ts(1_700_000_000_250) })
                            }
                            ClientWsFrame::QueryBookProgressList { query_id, book_id } => {
                                if sstall.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(600)).await; }
                                Some(ServerWsFrame::BookProgressListReply {
                                    query_id, book_id,
                                    device_positions: vec![DeviceBookProgressDto {
                                        device_id: device_id(99), device_model: dev_model("Remote Tablet"), device_alias: None,
                                        platform: ClientPlatform::Android, updated_at: ts(1_700_000_050_000),
                                        locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 88 } },
                                        progression: BookProgression::try_new(0.88).unwrap(),
                                    }],
                                })
                            }
                            _ => None,
                        };
                        if let Some(r) = reply { let _ = ws.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await; }
                    }
                } else {
                    let mut req = [0u8; 4096];
                    let rn = stream.read(&mut req).await.unwrap_or(0);
                    let resp = if String::from_utf8_lossy(&req[..rn]).starts_with("GET /system/info") {
                        sinfo.store(true, Ordering::Release);
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sb}", sb.len())
                    } else {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                    };
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });

    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());
    let mut ws = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    ws.lsm_store_mut().upsert_local_book_latest_monotonic(&BookLatestPosition {
        book_id: bid, updated_at: ts(1_700_000_010_000),
        locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 10 } },
        progression: BookProgression::try_new(0.20).unwrap(),
    }).unwrap();
    let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _notif_rx) = LibrarySchedulerActor::spawn_channel(ws.read_pool().clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
    let sched_task = tokio::spawn(sched.run());
    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(2)).unwrap(),
    }).unwrap();
    let (engine, handle) = SyncEngineActor::new(ws, cas, Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1), device_model: dev_model("Desktop"), platform: ClientPlatform::Linux, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    handle.update_bearer_token("jwt-valid".into()).await.unwrap();
    handle.trigger_sync_cycle().await.unwrap();
    let mut status_rx = handle.status_receiver();
    timeout(Duration::from_secs(3), async {
        while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
            if status_rx.changed().await.is_err() { break; }
        }
    }).await.unwrap();
    assert!(seen_sys_info.load(Ordering::Acquire));
    tokio::time::sleep(Duration::from_millis(260)).await;
    assert!(seen_ping.load(Ordering::Acquire));

    let local_pos = handle.on_book_opened(bid).await.unwrap().unwrap();
    assert_eq!(local_pos.progression, BookProgression::try_new(0.20).unwrap());
    assert!(matches!(*handle.status_receiver().borrow(), SyncConnectionSnapshot::OnlineFullDuplex { active_reading: true, .. }));
    handle.record_telemetry(tel_header(80, bid, 1_700_000_020_000, 8000), TelemetryPayload::ProgressSample {
        locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 11 } },
        chapter_index: Some(1), progression: BookProgression::try_new(0.22).unwrap(),
        visible_start_offset: None, visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: false,
    }).await.unwrap();
    timeout(Duration::from_secs(2), async {
        while !seen_pulse.load(Ordering::Acquire) || acked_log.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }).await.unwrap();
    received.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_millis(220)).await;
    {
        let active_frames = received.lock().unwrap();
        assert!(active_frames.iter().any(|k| k == "pulse"));
        assert!(active_frames.iter().all(|k| k != "ping"));
    }

    let prompt = handle.query_cross_device_progress(bid).await.unwrap().unwrap();
    assert_eq!((prompt.book_id, prompt.newer_remote_devices.head().device_id), (bid, device_id(99)));
    stall_query.store(true, Ordering::Release);
    let started = Instant::now();
    assert!(handle.query_cross_device_progress(bid).await.unwrap().is_none());
    assert!(started.elapsed() < Duration::from_millis(500));

    let close_prog = TelemetryPayload::ProgressSample {
        locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 12 } },
        chapter_index: Some(1), progression: BookProgression::try_new(0.25).unwrap(),
        visible_start_offset: None, visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: true,
    };
    handle.on_book_closed(bid, (tel_header(90, bid, 1_700_000_060_000, 9000), close_prog), tel_header(91, bid, 1_700_000_060_001, 9001)).await.unwrap();
    assert!(matches!(*handle.status_receiver().borrow(), SyncConnectionSnapshot::OnlineFullDuplex { active_reading: false, .. }));

    handle.shutdown().await.unwrap();
    let _ = sched_h.shutdown().await;
    let _ = engine_task.await;
    sched_task.abort();
    ws_task.abort();

    let acked_prog_max = acked_log.lock().unwrap().iter().filter(|(k, _)| *k == TelemetryStreamKind::Progress).map(|(_, s)| *s).max().unwrap();
    let reopened = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    assert!(reopened.lsm_store().get_upload_cursor(TelemetryStreamKind::Progress).unwrap() >= acked_prog_max);
    assert_eq!(reopened.close_and_checkpoint().await.unwrap().busy, 0);
}

fn telemetry_payload_for(kind: TelemetryStreamKind, step: u64) -> TelemetryPayload {
    match kind {
        TelemetryStreamKind::Progress => TelemetryPayload::ProgressSample {
            locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: (step as u32) * 10 } },
            chapter_index: Some(step as u32),
            progression: BookProgression::try_new(0.2 * (step as f64)).unwrap(),
            visible_start_offset: None,
            visible_end_offset: None,
            render_mode: ReaderRenderMode::FixedPage,
            is_closing_flush: false,
        },
        TelemetryStreamKind::Interaction => TelemetryPayload::InteractionEvent {
            kind: InteractionEventKind::PageTurn { direction: PageTurnDirection::Forward, page_delta: 1 },
        },
        TelemetryStreamKind::Sensor => TelemetryPayload::SensorWindow {
            window_duration_ms: 4_000,
            accel_mean_mps2: [0.0, 0.0, 9.8],
            accel_variance_mps2: [0.01; 3],
            step_cadence_spm: None,
            gravity_tilt_deg: [10.0, 0.0],
            ambient_lux: Some(180.0),
            screen_orientation_deg: 0,
            screen_brightness_norm: Some(0.5),
            battery_level_pct: Some(90),
            battery_charging: Some(true),
        },
        TelemetryStreamKind::Location => TelemetryPayload::LocationFix {
            latitude_deg: 35.68,
            longitude_deg: 139.76,
            accuracy_m: 12.0,
            altitude_m: Some(30.0),
            trigger: LocationFixTrigger::SessionStart,
        },
    }
}

async fn assert_sync_engine_reconnect_resume(
    platform: ClientPlatform,
    device_label: &str,
    expected_streams: &[TelemetryStreamKind],
) {
    let tmp = TempDir::new().unwrap();
    let ws_root = tmp.path().join("workspaces");
    let cfg = short_keepalive_cfg();
    let (sid, uid, bid) = (server_id(42), user_id(42), book_id(42));
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());

    let phase = Arc::new(AtomicUsize::new(1));
    let p1_records = Arc::new(Mutex::new(Vec::<(TelemetryStreamKind, LocalSeq, UserId)>::new()));
    let p2_records = Arc::new(Mutex::new(Vec::<(TelemetryStreamKind, LocalSeq, UserId)>::new()));
    let p1_drained = Arc::new(AtomicBool::new(false));
    let p2_drained = Arc::new(AtomicBool::new(false));
    let expected_vec: Arc<Vec<TelemetryStreamKind>> = Arc::new(expected_streams.to_vec());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (sph, sp1, sp2, sd1, sd2, sexp) = (
        Arc::clone(&phase), Arc::clone(&p1_records), Arc::clone(&p2_records),
        Arc::clone(&p1_drained), Arc::clone(&p2_drained), Arc::clone(&expected_vec),
    );
    let ws_task = tokio::spawn(async move {
        let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        while let Ok((mut stream, _)) = listener.accept().await {
            let (sph, sp1, sp2, sd1, sd2, sexp, sj) = (
                Arc::clone(&sph), Arc::clone(&sp1), Arc::clone(&sp2),
                Arc::clone(&sd1), Arc::clone(&sd2), Arc::clone(&sexp), sys_json.clone(),
            );
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws = accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Text(txt))) = ws.next().await {
                        let frame: ClientWsFrame = serde_json::from_str(&txt).unwrap();
                        let reply = match frame {
                            ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Ping { .. } => Some(ServerWsFrame::Pong { server_now_ms: ts(1_700_000_000_100) }),
                            ClientWsFrame::ReadingPulse { telemetry_batch, .. } => {
                                let cur = sph.load(Ordering::Acquire);
                                if telemetry_batch.is_empty() {
                                    if cur == 1 {
                                        let g = sp1.lock().unwrap();
                                        if sexp.iter().all(|k| g.iter().any(|(sk, s, _)| sk == k && *s == LocalSeq::new(1))) {
                                            sd1.store(true, Ordering::Release);
                                        }
                                    } else {
                                        let g = sp2.lock().unwrap();
                                        if sexp.iter().all(|k| g.iter().any(|(sk, s, _)| sk == k && *s == LocalSeq::new(2))) {
                                            sd2.store(true, Ordering::Release);
                                        }
                                    }
                                    Some(ServerWsFrame::ReadingPulseAck { acked_cursors: vec![], server_now_ms: ts(1_700_000_000_200) })
                                } else {
                                    let target = if cur == 1 { &sp1 } else { &sp2 };
                                    let acks: Vec<_> = telemetry_batch.iter().map(|r| {
                                        target.lock().unwrap().push((r.stream_kind(), r.local_seq, r.header.user_id));
                                        (r.stream_kind(), r.local_seq)
                                    }).collect();
                                    Some(ServerWsFrame::ReadingPulseAck { acked_cursors: acks, server_now_ms: ts(1_700_000_000_200) })
                                }
                            }
                            ClientWsFrame::TelemetryBatch { records, .. } => {
                                let target = if sph.load(Ordering::Acquire) == 1 { &sp1 } else { &sp2 };
                                let acks: Vec<_> = records.iter().map(|r| {
                                    target.lock().unwrap().push((r.stream_kind(), r.local_seq, r.header.user_id));
                                    (r.stream_kind(), r.local_seq)
                                }).collect();
                                Some(ServerWsFrame::ReadingPulseAck { acked_cursors: acks, server_now_ms: ts(1_700_000_000_250) })
                            }
                            _ => None,
                        };
                        if let Some(r) = reply { let _ = ws.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await; }
                    }
                } else {
                    let mut req = [0u8; 4096];
                    let rn = stream.read(&mut req).await.unwrap_or(0);
                    let resp = if String::from_utf8_lossy(&req[..rn]).starts_with("GET /system/info") {
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}", sj.len())
                    } else {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                    };
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });

    // Phase 1: Online upload LocalSeq(1) across all platform streams -> ReadingPulseAck -> clean shutdown.
    {
        let ws1 = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
        let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
        let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(ws1.read_pool().clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
        let sched_task = tokio::spawn(sched.run());
        let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
            max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
            request_timeout: NonZeroDuration::try_new(Duration::from_secs(2)).unwrap(),
        }).unwrap();
        let (engine, handle) = SyncEngineActor::new(ws1, Arc::clone(&cas), Some(content), sched_h.clone(), SyncEngineBootstrap {
            device_id: device_id(1), device_model: dev_model(device_label), platform, runtime_cfg: cfg.clone(), mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        });
        let engine_task = tokio::spawn(engine.run());

        handle.update_bearer_token("jwt-p1".into()).await.unwrap();
        handle.trigger_sync_cycle().await.unwrap();
        let mut status_rx = handle.status_receiver();
        timeout(Duration::from_secs(3), async {
            while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
                if status_rx.changed().await.is_err() { break; }
            }
        }).await.unwrap();
        let _ = handle.on_book_opened(bid).await.unwrap();
        for (idx, &kind) in expected_streams.iter().enumerate() {
            handle.record_telemetry(
                tel_header(100 + idx as u128, bid, 1_700_000_010_000 + (idx as i64) * 10, 1_000 + idx as u64),
                telemetry_payload_for(kind, 1),
            ).await.unwrap();
        }
        timeout(Duration::from_secs(3), async {
            while !p1_drained.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(15)).await; }
        }).await.unwrap();
        handle.shutdown().await.unwrap();
        let _ = sched_h.shutdown().await;
        let _ = engine_task.await;
        sched_task.abort();
    }

    // Offline gap: verify Phase 1 cursors persisted at LocalSeq(1), then append LocalSeq(2) offline per stream.
    {
        let mut offline_ws = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
        let state = offline_ws.state().clone();
        for (idx, &kind) in expected_streams.iter().enumerate() {
            assert_eq!(offline_ws.lsm_store().get_upload_cursor(kind).unwrap(), LocalSeq::new(1));
            let rec = record_local_telemetry_event(
                offline_ws.lsm_store_mut(),
                &state,
                tel_header(200 + idx as u128, bid, 1_700_000_020_000 + (idx as i64) * 10, 2_000 + idx as u64),
                telemetry_payload_for(kind, 2),
            ).unwrap();
            assert_eq!((rec.local_seq, rec.recorded_user_id), (LocalSeq::new(2), Some(uid)));
        }
        assert_eq!(offline_ws.close_and_checkpoint().await.unwrap().busy, 0);
    }

    // Phase 2: Reconnect SyncEngineActor and verify strictly incremental LocalSeq(2) upload (ZERO LocalSeq(1) resend!).
    phase.store(2, Ordering::SeqCst);
    {
        let ws2 = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
        let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
        let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(ws2.read_pool().clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
        let sched_task = tokio::spawn(sched.run());
        let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
            max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
            request_timeout: NonZeroDuration::try_new(Duration::from_secs(2)).unwrap(),
        }).unwrap();
        let (engine, handle) = SyncEngineActor::new(ws2, Arc::clone(&cas), Some(content), sched_h.clone(), SyncEngineBootstrap {
            device_id: device_id(1), device_model: dev_model(device_label), platform, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        });
        let engine_task = tokio::spawn(engine.run());

        handle.update_bearer_token("jwt-p2".into()).await.unwrap();
        handle.trigger_sync_cycle().await.unwrap();
        let mut status_rx = handle.status_receiver();
        timeout(Duration::from_secs(3), async {
            while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
                if status_rx.changed().await.is_err() { break; }
            }
        }).await.unwrap();
        let _ = handle.on_book_opened(bid).await.unwrap();
        timeout(Duration::from_secs(3), async {
            while !p2_drained.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(15)).await; }
        }).await.unwrap();
        handle.shutdown().await.unwrap();
        let _ = sched_h.shutdown().await;
        let _ = engine_task.await;
        sched_task.abort();
    }
    ws_task.abort();

    let p1 = p1_records.lock().unwrap().clone();
    assert!(p1.iter().all(|(_, _, u)| *u == uid));
    for &kind in expected_streams {
        assert!(p1.iter().any(|(k, s, _)| *k == kind && *s == LocalSeq::new(1)));
    }

    let p2 = p2_records.lock().unwrap().clone();
    assert!(!p2.is_empty() && p2.iter().all(|(k, _, u)| *u == uid && expected_streams.contains(k)));
    for &kind in expected_streams {
        let seqs: Vec<LocalSeq> = p2.iter().filter(|(k, _, _)| *k == kind).map(|(_, s, _)| *s).collect();
        assert!(!seqs.is_empty(), "phase 2 missing {kind:?} record");
        assert!(
            seqs.iter().all(|s| *s == LocalSeq::new(2)),
            "phase 2 for {kind:?} MUST send strictly LocalSeq(2) and never resend acked LocalSeq(1), got {seqs:?}"
        );
    }

    let reopened = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    for &kind in expected_streams {
        assert_eq!(reopened.lsm_store().get_upload_cursor(kind).unwrap(), LocalSeq::new(2));
    }
    for &unused in &TelemetryStreamKind::ALL {
        if !expected_streams.contains(&unused) {
            assert_eq!(reopened.lsm_store().get_upload_cursor(unused).unwrap(), LocalSeq::ZERO);
        }
    }
    assert!(reopened.lsm_store().read_pending_upload_batch(NonZeroUsize::new(32).unwrap()).unwrap().is_empty());
    assert_eq!(reopened.close_and_checkpoint().await.unwrap().busy, 0);
}

#[tokio::test]
async fn sync_engine_desktop_2stream_and_android_4stream_disconnect_reconnect_cursor_resume() {
    assert_sync_engine_reconnect_resume(
        ClientPlatform::Linux,
        "Linux Desktop",
        &[TelemetryStreamKind::Progress, TelemetryStreamKind::Interaction],
    )
    .await;
    assert_sync_engine_reconnect_resume(
        ClientPlatform::Android,
        "Android Phone",
        &TelemetryStreamKind::ALL,
    )
    .await;
}
