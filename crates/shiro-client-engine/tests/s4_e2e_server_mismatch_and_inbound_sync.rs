#![cfg(test)]

mod common;

use std::{io::{Cursor, Read}, num::NonZeroUsize, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Duration};
use common::{book_id, cmd_id, default_cfg, dev_model, device_id, driver_cfg, hlc, server_id, title, ts, user_id};
use futures_util::{SinkExt, StreamExt};
use shiro_book_container::{BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, compute_header_bound_hash};
use shiro_client_engine::{
    BookEvictionHandler, ClientEngineError, ContentPlaneClient, ContentPlaneLimits,
    LibrarySchedulerActor, LocalCasStore, RegionFrame, RegionKind, RegionSnapshotPayload,
    SyncConnectionSnapshot, SyncEngineActor, SyncEngineBootstrap, WorkspaceHandle,
    db::query_bookshelf_cards,
};
use shiro_domain::{BookType, ContentHash, FileSize, PageCount};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{
    ClientPlatform, ClientWsFrame, CommandEnvelope, LibraryCommand, NonZeroDuration,
    NonZeroServerSeq, ProtocolVersion, ServerWsFrame, SystemInfoDto, TimelineCursor,
};
use shiro_sync_kernel::CasLookup;
use tempfile::TempDir;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener, sync::Notify, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};

fn pack_book_container(bt: BookType, payload: &[u8]) -> (ContentHash, FileSize, Vec<u8>) {
    let sz = FileSize::try_new(payload.len() as u64).unwrap();
    let hash = compute_header_bound_hash(bt, sz, &mut Cursor::new(payload)).unwrap();
    let mut full = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
    full.push(BOOK_CONTAINER_VERSION_V1);
    full.push(bt.to_container_byte());
    full.extend_from_slice(hash.as_bytes());
    full.extend_from_slice(&sz.as_u64().to_be_bytes());
    full.extend_from_slice(payload);
    (hash, sz, full)
}

fn limits() -> ContentPlaneLimits {
    ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(3)).unwrap(),
    }
}

#[tokio::test]
async fn e2e_server_id_mismatch_blocks_ws_upgrade_and_sync_connection() {
    let tmp = TempDir::new().unwrap();
    let cfg = default_cfg();
    let (expected_sid, wrong_sid, uid) = (server_id(100), server_id(999), user_id(100));

    let mismatch_err = ClientEngineError::ServerIdMismatch { expected: expected_sid, actual: wrong_sid };
    assert_ne!(mismatch_err.error_code(), ErrorCode::Unknown);

    let (seen_sys_info, ws_upgraded) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (sinfo, sws) = (Arc::clone(&seen_sys_info), Arc::clone(&ws_upgraded));
    let srv = tokio::spawn(async move {
        let wrong_json = serde_json::to_string(&SystemInfoDto { server_id: wrong_sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        while let Ok((mut stream, _)) = listener.accept().await {
            let (sinfo, sws, wj) = (Arc::clone(&sinfo), Arc::clone(&sws), wrong_json.clone());
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    sws.store(true, Ordering::Release);
                    let _ = stream.shutdown().await;
                    return;
                }
                let mut req = [0u8; 2048];
                let rn = stream.read(&mut req).await.unwrap_or(0);
                if String::from_utf8_lossy(&req[..rn]).starts_with("GET /system/info") {
                    sinfo.store(true, Ordering::Release);
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{wj}", wj.len());
                    let _ = stream.write_all(resp.as_bytes()).await;
                }
                let _ = stream.shutdown().await;
            });
        }
    });

    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());
    let ws = WorkspaceHandle::open_bound(&tmp.path().join("workspaces"), expected_sid, uid, &driver_cfg()).await.unwrap();
    let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(ws.read_pool().clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
    let sched_task = tokio::spawn(sched.run());
    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), limits()).unwrap();
    let (engine, sync_h) = SyncEngineActor::new(ws, cas, Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1), device_model: dev_model("Linux"), platform: ClientPlatform::Linux, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    let _ = sync_h.update_bearer_token("jwt-mismatch".into()).await;
    let _ = sync_h.trigger_sync_cycle().await;
    timeout(Duration::from_secs(3), async {
        while !seen_sys_info.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(15)).await; }
    }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;

    assert!(seen_sys_info.load(Ordering::Acquire), "§1.2.2 must probe GET /system/info before WS connect");
    assert!(!ws_upgraded.load(Ordering::Acquire), "§1.2.2 ServerIdMismatch MUST block WS /sync/ws upgrade");
    let snap = sync_h.status_receiver().borrow().clone();
    assert!(!matches!(snap, SyncConnectionSnapshot::OnlineFullDuplex { .. } | SyncConnectionSnapshot::CatchingUp { .. } | SyncConnectionSnapshot::LocalRebasing { .. }));

    if !engine_task.is_finished() { let _ = sync_h.shutdown().await; }
    match engine_task.await.unwrap() {
        Ok(()) => {}
        Err(ClientEngineError::ServerIdMismatch { expected, actual }) => assert_eq!((expected, actual), (expected_sid, wrong_sid)),
        Err(other) => panic!("unexpected engine error on ServerIdMismatch: {other:?}"),
    }
    let _ = sched_h.shutdown().await;
    sched_task.abort();
    srv.abort();
}

#[tokio::test]
async fn e2e_inbound_server_delta_add_book_strong_gates_cas_get_before_work_commit() {
    let tmp = TempDir::new().unwrap();
    let (ws_root, staging_dir, cfg) = (tmp.path().join("workspaces"), tmp.path().join("staging"), default_cfg());
    let (sid, uid, remote_bid) = (server_id(101), user_id(101), book_id(50));

    let remote_payload = b"PK\x03\x04inbound-remote-server-delta-book-payload";
    let (remote_hash, remote_sz, remote_container) = pack_book_container(BookType::Epub, remote_payload);
    let remote_env = CommandEnvelope {
        command_id: cmd_id(50), precondition_cmd_ids: vec![],
        occurred_at: ts(1_700_000_000_400), hlc: hlc(1_700_000_000_400, 0, 2),
        command: LibraryCommand::AddBook {
            book_id: remote_bid, file_hash: remote_hash, book_type: BookType::Epub,
            file_size: remote_sz, page_count: PageCount::new(33), title: title("Remote Inbound Book"), group_id: None,
        },
    };
    let seq1 = NonZeroServerSeq::try_new(1).unwrap();
    let genesis = shiro_crypto::compute_genesis_chain_hash(sid, uid);
    let chain1 = shiro_crypto::compute_chain_step_bytes(genesis, seq1.to_be_bytes(), cmd_id(50), &remote_env.canonical_bytes().unwrap());

    let (delta_trigger, cas_get_started, cas_get_release) = (Arc::new(Notify::new()), Arc::new(AtomicBool::new(false)), Arc::new(Notify::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (dt, cgs, cgr, r_hex) = (Arc::clone(&delta_trigger), Arc::clone(&cas_get_started), Arc::clone(&cas_get_release), remote_hash.to_hex());
    let srv = tokio::spawn(async move {
        let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        while let Ok((mut stream, _)) = listener.accept().await {
            let (dt, cgs, cgr, rh, rb, re, sj) = (
                Arc::clone(&dt), Arc::clone(&cgs), Arc::clone(&cgr), r_hex.clone(), remote_container.clone(), remote_env.clone(), sys_json.clone(),
            );
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws = accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Text(txt))) = ws.next().await {
                        match serde_json::from_str::<ClientWsFrame>(&txt).unwrap() {
                            ClientWsFrame::Authenticate { .. } => {
                                let r = ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(1_700_000_000_000) };
                                let _ = ws.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await;
                            }
                            ClientWsFrame::Subscribe { .. } => {
                                let r = ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(1_700_000_000_000) };
                                let _ = ws.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await;
                                dt.notified().await;
                                let delta = ServerWsFrame::ServerDelta {
                                    server_seq: seq1, event_id: cmd_id(50), chain_hash: chain1,
                                    envelope: re.clone(), server_now_ms: ts(1_700_000_000_500),
                                };
                                let _ = ws.send(Message::Text(serde_json::to_string(&delta).unwrap().into())).await;
                            }
                            ClientWsFrame::Ping { .. } => {
                                let r = ServerWsFrame::Pong { server_now_ms: ts(1_700_000_001_000) };
                                let _ = ws.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await;
                            }
                            _ => {}
                        }
                    }
                } else {
                    let mut req = [0u8; 4096];
                    let rn = stream.read(&mut req).await.unwrap_or(0);
                    let req_s = String::from_utf8_lossy(&req[..rn]);
                    if req_s.starts_with("GET /system/info") {
                        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}", sj.len());
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else if req_s.starts_with(&format!("GET /cas/blobs/{rh}")) {
                        assert!(req_s.to_ascii_lowercase().contains("authorization: bearer jwt-inbound"));
                        cgs.store(true, Ordering::Release);
                        cgr.notified().await;
                        let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rb.len());
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&rb).await;
                    }
                    let _ = stream.shutdown().await;
                }
            });
        }
    });

    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), staging_dir.clone(), tmp.path().join("covers")).unwrap());
    let ws = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    let read_pool = ws.read_pool().clone();
    let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(read_pool.clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
    let sched_task = tokio::spawn(sched.run());
    let mut sub_books = sched_h.subscribe(RegionKind::Bookshelf).await.unwrap();
    assert!(matches!(sub_books.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::Bookshelf(ref v)) if v.is_empty()));

    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), limits()).unwrap();
    let (engine, sync_h) = SyncEngineActor::new(ws, Arc::clone(&cas), Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1), device_model: dev_model("Desktop"), platform: ClientPlatform::Linux, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    sync_h.update_bearer_token("jwt-inbound".into()).await.unwrap();
    sync_h.trigger_sync_cycle().await.unwrap();
    let mut status_rx = sync_h.status_receiver();
    timeout(Duration::from_secs(3), async {
        while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
            if status_rx.changed().await.is_err() { break; }
        }
    }).await.unwrap();

    // Broadcast remote ServerDelta(AddBook) -> client MUST strong-gate GET /cas/blobs BEFORE touching work_*!
    delta_trigger.notify_one();
    timeout(Duration::from_secs(3), async {
        while !cas_get_started.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(15)).await; }
    }).await.unwrap();
    assert_eq!(cas.registry().lookup(remote_hash), None);
    assert!(!cas.container_path(remote_hash).exists());
    assert!(query_bookshelf_cards(&read_pool).await.unwrap().is_empty(), "Rule G-4(1): work_* must NOT update before CAS 4-step fsync");

    cas_get_release.notify_one();
    timeout(Duration::from_secs(3), async {
        loop {
            if !query_bookshelf_cards(&read_pool).await.unwrap().is_empty() { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    assert!(cas.container_path(remote_hash).exists());
    assert_eq!(cas.registry().lookup(remote_hash), Some((BookType::Epub, remote_sz)));
    assert_eq!(std::fs::read_dir(&staging_dir).unwrap().count(), 0);
    let (_, mut reader) = cas.open_payload_reader_lazy(remote_hash).unwrap();
    let mut read_back = Vec::new();
    reader.read_to_end(&mut read_back).unwrap();
    assert_eq!(read_back, remote_payload);

    let cards = query_bookshelf_cards(&read_pool).await.unwrap();
    assert_eq!((cards.len(), cards[0].id, cards[0].file_hash), (1, remote_bid, remote_hash));
    assert_eq!(cards[0].title, "Remote Inbound Book");
    assert!(matches!(timeout(Duration::from_secs(2), sub_books.updates.recv()).await.unwrap().unwrap(), RegionFrame::CoalescedBatchDiff(_)));

    sync_h.shutdown().await.unwrap();
    let _ = sched_h.shutdown().await;
    let _ = engine_task.await;
    sched_task.abort();
    srv.abort();

    let mut reopened = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    {
        let mut tx = reopened.write_db_mut().begin_local_write_tx().await.unwrap();
        assert_eq!(tx.base_read().load_sync_meta().await.unwrap().cursor, TimelineCursor::At { server_seq: seq1, event_id: cmd_id(50), chain_hash: chain1 });
        tx.commit().await.unwrap();
    }
    assert_eq!(reopened.close_and_checkpoint().await.unwrap().busy, 0);
}
