#![cfg(test)]

mod common;

use std::{
    io::{Cursor, Read},
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use common::{
    book_id, cmd_id, default_cfg, dev_model, device_id, driver_cfg, hlc, server_id, title, ts,
    user_id,
};
use futures_util::{SinkExt, StreamExt};
use shiro_book_container::{
    BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, compute_header_bound_hash,
};
use shiro_client_engine::{
    BookEvictionHandler, ContentPlaneClient, ContentPlaneLimits, LibrarySchedulerActor,
    LocalCasStore, RegionFrame, RegionKind, RegionSnapshotPayload, SyncConnectionSnapshot,
    SyncEngineActor, SyncEngineBootstrap, WorkspaceHandle,
    db::{query_bookshelf_cards, query_pending_historical_cas},
};
use shiro_domain::{
    ArchiveState, BookSnapshot, BookType, ChainHash, ContentHash, FileSize, PageCount,
};
use shiro_protocol::{
    AttrKey, ChunkIndex, ClientPlatform, ClientWsFrame, HEADER_SHIRO_BOOK_TYPE,
    HEADER_SHIRO_PAYLOAD_SIZE, HistoricalCasManifestEntry, NonZeroDuration, NonZeroServerSeq,
    ProtocolVersion, ServerWsFrame, SnapshotChunkPayload, SystemInfoDto, TimelineCursor, Tombstone,
};
use shiro_sync_kernel::CasLookup;
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
    time::timeout,
};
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
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(5)).unwrap(),
    }
}

#[tokio::test]
async fn e2e_path_b_snapshot_strong_gates_live_book_and_nonblocking_backfills_historical_cas() {
    let tmp = TempDir::new().unwrap();
    let (ws_root, staging_dir, cfg) = (tmp.path().join("workspaces"), tmp.path().join("staging"), default_cfg());
    let (sid, uid) = (server_id(201), user_id(201));
    let (live_bid, hist_bid) = (book_id(201), book_id(202));

    let live_payload = b"PK\x03\x04path-b-live-book-strong-gate-payload";
    let hist_payload = b"%PDF-1.4 path-b-historical-tombstone-idle-backfill-payload";
    let (live_hash, live_sz, live_bytes) = pack_book_container(BookType::Epub, live_payload);
    let (hist_hash, hist_sz, hist_bytes) = pack_book_container(BookType::Pdf, hist_payload);

    let seq_k = NonZeroServerSeq::try_new(10).unwrap();
    let ev_k = cmd_id(500);
    let chain_k = ChainHash::from_bytes([0x5Au8; 32]);
    let hlc_live = hlc(1_700_000_000_300, 0, 2);
    let hlc_k = hlc(1_700_000_000_500, 0, 2);

    let live_book = BookSnapshot {
        id: live_bid,
        group_id: None,
        file_hash: live_hash,
        book_type: BookType::Epub,
        file_size: live_sz,
        page_count: PageCount::new(42),
        title: title("Path B Live Book"),
        archive_state: ArchiveState::Active,
        created_at: ts(1_700_000_000_300),
        updated_at: ts(1_700_000_000_300),
    };
    let hist_entry = HistoricalCasManifestEntry {
        book_id: hist_bid,
        file_hash: hist_hash,
        book_type: BookType::Pdf,
        file_size: hist_sz,
    };

    let live_get_started = Arc::new(AtomicBool::new(false));
    let live_get_released = Arc::new(AtomicBool::new(false));
    let live_get_notify = Arc::new(Notify::new());
    let hist_get_released = Arc::new(AtomicBool::new(false));
    let hist_get_notify = Arc::new(Notify::new());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sys_json = serde_json::to_string(&SystemInfoDto {
        server_id: sid,
        protocol_version: ProtocolVersion::CURRENT,
    }).unwrap();

    let (lgs, lgr, lgn) = (Arc::clone(&live_get_started), Arc::clone(&live_get_released), Arc::clone(&live_get_notify));
    let (hgr, hgn) = (Arc::clone(&hist_get_released), Arc::clone(&hist_get_notify));
    let (live_hex, hist_hex) = (live_hash.to_hex(), hist_hash.to_hex());
    let (live_book_srv, hist_entry_srv) = (live_book.clone(), hist_entry.clone());

    let srv = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (lgs, lgr, lgn) = (Arc::clone(&lgs), Arc::clone(&lgr), Arc::clone(&lgn));
            let (hgr, hgn) = (Arc::clone(&hgr), Arc::clone(&hgn));
            let (lhex, hhex) = (live_hex.clone(), hist_hex.clone());
            let (lbytes, hbytes) = (live_bytes.clone(), hist_bytes.clone());
            let (sj, lb, he) = (sys_json.clone(), live_book_srv.clone(), hist_entry_srv.clone());
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws_s = accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Text(txt))) = ws_s.next().await {
                        let frame: ClientWsFrame = serde_json::from_str(&txt).unwrap();
                        match frame {
                            ClientWsFrame::Authenticate { .. } => {
                                let r = ServerWsFrame::AuthOk {
                                    server_id: sid,
                                    user_id: uid,
                                    server_now_ms: ts(1_700_000_000_500),
                                };
                                let _ = ws_s.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await;
                            }
                            ClientWsFrame::Subscribe { .. } => {
                                let frames = vec![
                                    ServerWsFrame::SnapshotBegin {
                                        checkpoint_seq: seq_k,
                                        event_id_k: ev_k,
                                        chain_hash_k: chain_k,
                                        max_hlc_k: hlc_k,
                                        reconciled_commands: vec![],
                                        historical_cas_manifests: vec![he.clone()],
                                        server_now_ms: ts(1_700_000_000_500),
                                    },
                                    ServerWsFrame::SnapshotChunk {
                                        chunk_index: ChunkIndex::new(0),
                                        payload: SnapshotChunkPayload::Books(vec![lb.clone()]),
                                    },
                                    ServerWsFrame::SnapshotChunk {
                                        chunk_index: ChunkIndex::new(1),
                                        payload: SnapshotChunkPayload::AttrHlcs(vec![
                                            (AttrKey::BookCreate(live_bid), hlc_live),
                                            (AttrKey::BookTitle(live_bid), hlc_live),
                                            (AttrKey::BookGroup(live_bid), hlc_live),
                                        ]),
                                    },
                                    ServerWsFrame::SnapshotChunk {
                                        chunk_index: ChunkIndex::new(2),
                                        payload: SnapshotChunkPayload::Tombstones(vec![Tombstone::Book {
                                            book_id: hist_bid,
                                            deleted_hlc: hlc(1_700_000_000_450, 0, 2),
                                        }]),
                                    },
                                    ServerWsFrame::SnapshotEnd {
                                        checkpoint_seq: seq_k,
                                        event_id_k: ev_k,
                                        chain_hash_k: chain_k,
                                    },
                                    ServerWsFrame::CaughtUp {
                                        head_cursor: TimelineCursor::At {
                                            server_seq: seq_k,
                                            event_id: ev_k,
                                            chain_hash: chain_k,
                                        },
                                        server_now_ms: ts(1_700_000_000_500),
                                    },
                                ];
                                for f in frames {
                                    let _ = ws_s.send(Message::Text(serde_json::to_string(&f).unwrap().into())).await;
                                }
                            }
                            ClientWsFrame::Ping { .. } => {
                                let r = ServerWsFrame::Pong { server_now_ms: ts(1_700_000_000_600) };
                                let _ = ws_s.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await;
                            }
                            _ => {}
                        }
                    }
                } else {
                    let mut buf = vec![0u8; 4096];
                    let rn = stream.read(&mut buf).await.unwrap_or(0);
                    let req_s = String::from_utf8_lossy(&buf[..rn]);
                    if req_s.starts_with("GET /system/info") {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}",
                            sj.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else if req_s.starts_with(&format!("GET /cas/blobs/{lhex}")) {
                        assert!(req_s.to_ascii_lowercase().contains("authorization: bearer jwt-path-b"));
                        lgs.store(true, Ordering::Release);
                        while !lgr.load(Ordering::Acquire) {
                            lgn.notified().await;
                        }
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\nConnection: close\r\n\r\n",
                            lbytes.len(),
                            live_sz.as_u64()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&lbytes).await;
                    } else if req_s.starts_with(&format!("GET /cas/blobs/{hhex}")) {
                        assert!(req_s.to_ascii_lowercase().contains("authorization: bearer jwt-path-b"));
                        while !hgr.load(Ordering::Acquire) {
                            hgn.notified().await;
                        }
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{HEADER_SHIRO_BOOK_TYPE}: PDF\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\nConnection: close\r\n\r\n",
                            hbytes.len(),
                            hist_sz.as_u64()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&hbytes).await;
                    } else {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    }
                    let _ = stream.shutdown().await;
                }
            });
        }
    });

    let cas = Arc::new(LocalCasStore::open_or_create(
        tmp.path().join("cas"),
        staging_dir.clone(),
        tmp.path().join("covers"),
    ).unwrap());
    let ws = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    let read_pool = ws.read_pool().clone();
    let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(
        read_pool.clone(),
        cfg.clone(),
        ev_tx,
        NonZeroUsize::new(16).unwrap(),
        NonZeroUsize::new(16).unwrap(),
    );
    let sched_task = tokio::spawn(sched.run());
    let mut sub_books = sched_h.subscribe(RegionKind::Bookshelf).await.unwrap();
    assert!(matches!(
        sub_books.initial_snapshot,
        RegionFrame::InitialSnapshot(RegionSnapshotPayload::Bookshelf(ref v)) if v.is_empty()
    ));

    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), limits()).unwrap();
    let (engine, sync_h) = SyncEngineActor::new(ws, Arc::clone(&cas), Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1),
        device_model: dev_model("PathBClient"),
        platform: ClientPlatform::Linux,
        runtime_cfg: cfg,
        mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    sync_h.update_bearer_token("jwt-path-b".into()).await.unwrap();
    sync_h.trigger_sync_cycle().await.unwrap();

    // (a) Strong gate before SnapshotEnd DB commit: while live_book GET is parked, work_* MUST remain empty!
    timeout(Duration::from_secs(3), async {
        while !live_get_started.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }).await.unwrap();
    assert_eq!(cas.registry().lookup(live_hash), None);
    assert!(!cas.container_path(live_hash).exists());
    assert!(
        query_bookshelf_cards(&read_pool).await.unwrap().is_empty(),
        "Rule G-4(1): Path B MUST NOT land live_book in work_* before live CAS 4-step fsync finishes"
    );

    // (b) Release live_book GET while historical deleted book GET stays BLOCKED:
    //     SnapshotEnd MUST commit live_book + record pending_historical_cas and enter OnlineFullDuplex WITHOUT blocking!
    live_get_released.store(true, Ordering::Release);
    live_get_notify.notify_waiters();

    let mut status_rx = sync_h.status_receiver();
    timeout(Duration::from_secs(3), async {
        while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
            if status_rx.changed().await.is_err() {
                break;
            }
        }
    }).await.unwrap();
    assert!(matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }));

    let cards = query_bookshelf_cards(&read_pool).await.unwrap();
    assert_eq!((cards.len(), cards[0].id, cards[0].file_hash), (1, live_bid, live_hash));
    assert_eq!(cards[0].title, "Path B Live Book");
    assert!(cas.container_path(live_hash).exists());
    assert_eq!(cas.registry().lookup(live_hash), Some((BookType::Epub, live_sz)));
    assert!(matches!(
        timeout(Duration::from_secs(2), sub_books.updates.recv()).await.unwrap().unwrap(),
        RegionFrame::CoalescedBatchDiff(_)
    ));

    // Historical deleted book is persisted in pending_historical_cas and NOT yet downloaded locally.
    let pending_hist = query_pending_historical_cas(&read_pool, NonZeroUsize::new(16).unwrap()).await.unwrap();
    assert_eq!(pending_hist.len(), 1, "SnapshotEnd must persist historical_cas_manifests into pending_historical_cas");
    assert_eq!((pending_hist[0].book_id, pending_hist[0].file_hash), (hist_bid, hist_hash));
    assert_eq!(cas.registry().lookup(hist_hash), None);
    assert!(!cas.container_path(hist_hash).exists());

    // (c) Unblock historical deleted book HTTP GET -> background idle backfill during FullDuplexSync completes
    //     4-step fsync into LocalCasStore + LocalCasRegistry and drains pending_historical_cas to zero!
    hist_get_released.store(true, Ordering::Release);
    hist_get_notify.notify_waiters();

    timeout(Duration::from_secs(4), async {
        loop {
            let pending = query_pending_historical_cas(&read_pool, NonZeroUsize::new(16).unwrap()).await.unwrap();
            let reg_hit = cas.registry().lookup(hist_hash).is_some();
            if pending.is_empty() && reg_hit {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    assert!(cas.container_path(hist_hash).exists());
    assert_eq!(cas.registry().lookup(hist_hash), Some((BookType::Pdf, hist_sz)));
    assert_eq!(std::fs::read_dir(&staging_dir).unwrap().count(), 0);
    let (_, mut hist_reader) = cas.open_payload_reader_lazy(hist_hash).unwrap();
    let mut hist_read_back = Vec::new();
    hist_reader.read_to_end(&mut hist_read_back).unwrap();
    assert_eq!(hist_read_back, hist_payload);

    sync_h.shutdown().await.unwrap();
    let _ = sched_h.shutdown().await;
    let _ = engine_task.await;
    sched_task.abort();
    srv.abort();

    let mut reopened = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    {
        let mut tx = reopened.write_db_mut().begin_local_write_tx().await.unwrap();
        assert_eq!(
            tx.base_read().load_sync_meta().await.unwrap().cursor,
            TimelineCursor::At { server_seq: seq_k, event_id: ev_k, chain_hash: chain_k }
        );
        tx.commit().await.unwrap();
    }
    assert_eq!(reopened.close_and_checkpoint().await.unwrap().busy, 0);
}
