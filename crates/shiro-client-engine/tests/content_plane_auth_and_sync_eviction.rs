#![cfg(test)]

mod common;

use std::{
    io::Cursor,
    num::NonZeroUsize,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use common::{
    book_id, bookmark_id, clock_in, cmd_id, default_cfg, dev_model, device_id, driver_cfg,
    epub_bm_loc, server_id, title, ts, user_id,
};
use futures_util::{SinkExt, StreamExt};
use shiro_book_container::BOOK_CONTAINER_HEADER_LEN;
use shiro_client_engine::{
    BookEvictionHandler, BookEvictionReason, ContentPlaneClient, ContentPlaneLimits,
    LibrarySchedulerActor, LocalCasStore, SyncConnectionSnapshot, SyncEngineActor,
    SyncEngineBootstrap, WorkspaceHandle,
    dag::submit_local_command,
    db::{query_bookshelf_cards, query_conflict_inbox},
};
use shiro_domain::{BookType, CommandId, FileSize, PageCount};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    CasUploadResponseDto, ClientPlatform, ClientWsFrame, CommandEnvelope, HEADER_SHIRO_BOOK_TYPE,
    HEADER_SHIRO_PAYLOAD_SIZE, HttpErrorResponseDto, LibraryCommand, NonZeroDuration,
    NonZeroServerSeq, ProtocolVersion, PushCommandAck, ServerWsFrame, SystemInfoDto,
    TimelineCursor,
};
use tempfile::TempDir;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};

fn try_decode_chunked(data: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut i) = (Vec::new(), 0usize);
    loop {
        let crlf = data[i..].windows(2).position(|w| w == b"\r\n")?;
        let hex = std::str::from_utf8(&data[i..i + crlf]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(hex, 16).ok()?;
        i += crlf + 2;
        if size == 0 { return (data.len() >= i + 2).then_some(out); }
        if data.len() < i + size + 2 { return None; }
        out.extend_from_slice(&data[i..i + size]);
        i += size + 2;
    }
}

async fn read_http_line(stream: &mut TcpStream) -> String {
    let (mut buf, mut chunk, mut hdr_end, mut content_len, mut chunked) = (Vec::with_capacity(4096), [0u8; 4096], None, None, false);
    loop {
        if let Some(end) = hdr_end {
            let done = match content_len {
                Some(cl) => buf.len() >= end + cl,
                None if chunked => try_decode_chunked(&buf[end..]).is_some(),
                None => true,
            };
            if done { return String::from_utf8_lossy(&buf[..end]).lines().next().unwrap_or("").to_owned(); }
        }
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 { break; }
        buf.extend_from_slice(&chunk[..n]);
        if hdr_end.is_none() && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            hdr_end = Some(pos + 4);
            for line in String::from_utf8_lossy(&buf[..pos]).lines() {
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") { content_len = v.trim().parse::<usize>().ok(); }
                    else if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") { chunked = true; }
                    else if k.eq_ignore_ascii_case("expect") && v.to_ascii_lowercase().contains("100-continue") {
                        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await;
                    }
                }
            }
        }
    }
    String::from_utf8_lossy(&buf).lines().next().unwrap_or("").to_owned()
}

async fn run_sync_engine_cas_reject_closed_loop(reject_status: &'static str, expected_code: ErrorCode) {
    let tmp = TempDir::new().unwrap();
    let cfg = default_cfg();
    let (sid, uid, b_bad, b_good) = (server_id(41), user_id(41), book_id(41), book_id(42));
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());

    let bad_raw = b"PK\x03\x04bad-book-payload-rejected-by-server";
    let bad_sz = FileSize::try_new(bad_raw.len() as u64).unwrap();
    let bad_hash = cas.import_payload_fsync(BookType::Epub, bad_sz, &mut Cursor::new(bad_raw)).unwrap().content_hash();

    let good_raw = b"PK\x03\x04good-sibling-book-payload-accepted";
    let good_sz = FileSize::try_new(good_raw.len() as u64).unwrap();
    let good_hash = cas.import_payload_fsync(BookType::Epub, good_sz, &mut Cursor::new(good_raw)).unwrap().content_hash();

    // Seed cmd1 = AddBook(b_bad, "Dune"), cmd2 = AddBookmark(b_bad) [HardPrecondition->cmd1],
    // cmd3 = AddBook(b_good, "Dune (1)") [same CanonicalStem OrderingBarrier->cmd1]!
    let mut ws = WorkspaceHandle::open_bound(&tmp.path().join("workspaces"), sid, uid, &driver_cfg()).await.unwrap();
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 10_000), cmd_id(1), LibraryCommand::AddBook {
            book_id: b_bad, file_hash: bad_hash, book_type: BookType::Epub, file_size: bad_sz,
            page_count: PageCount::new(10), title: title("Dune"), group_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 10_100), cmd_id(2), LibraryCommand::AddBookmark {
            bookmark_id: bookmark_id(1), book_id: b_bad, locator: epub_bm_loc("OEBPS/ch1.xhtml", "/6/2!/4/2/1:0"),
            progression: None, label: None,
        }).await.unwrap();
        submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 10_200), cmd_id(3), LibraryCommand::AddBook {
            book_id: b_good, file_hash: good_hash, book_type: BookType::Epub, file_size: good_sz,
            page_count: PageCount::new(12), title: title("Dune (1)"), group_id: None,
        }).await.unwrap();
        tx.commit().await.unwrap();
    }
    let read_pool = ws.read_pool().clone();
    assert_eq!(query_bookshelf_cards(&read_pool).await.unwrap().len(), 2);

    let pushed = Arc::new(Mutex::new(Vec::<CommandId>::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (spush, bad_hex, good_hex) = (Arc::clone(&pushed), bad_hash.to_hex(), good_hash.to_hex());
    let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
    let reject_json = serde_json::to_string(&HttpErrorResponseDto { code: expected_code, message: "rejected".into() }).unwrap();
    let ok_json = serde_json::to_string(&CasUploadResponseDto { file_hash: good_hash, book_type: BookType::Epub, payload_size: good_sz, page_count: PageCount::new(12) }).unwrap();
    let srv = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (sp, bh, gh, sj, rj, oj) = (Arc::clone(&spush), bad_hex.clone(), good_hex.clone(), sys_json.clone(), reject_json.clone(), ok_json.clone());
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws_s = accept_async(stream).await.unwrap();
                    let (mut seq, mut prev) = (1u64, shiro_crypto::compute_genesis_chain_hash(sid, uid));
                    while let Some(Ok(Message::Text(txt))) = ws_s.next().await {
                        let frame: ClientWsFrame = serde_json::from_str(&txt).unwrap();
                        let reply = match frame {
                            ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Push { batch_id, envelopes } => {
                                let results = envelopes.into_iter().map(|env: CommandEnvelope| {
                                    sp.lock().unwrap().push(env.command_id);
                                    let nz = NonZeroServerSeq::try_new(seq).unwrap();
                                    seq += 1;
                                    prev = shiro_crypto::compute_chain_step_bytes(prev, nz.to_be_bytes(), env.command_id, &env.canonical_bytes().unwrap());
                                    PushCommandAck::Accepted { command_id: env.command_id, server_seq: nz, chain_hash: prev, envelope: env }
                                }).collect();
                                Some(ServerWsFrame::PushAck { batch_id, results, server_now_ms: ts(1_700_000_001_000) })
                            }
                            ClientWsFrame::Ping { .. } => Some(ServerWsFrame::Pong { server_now_ms: ts(1_700_000_001_000) }),
                            _ => None,
                        };
                        if let Some(r) = reply { let _ = ws_s.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await; }
                    }
                } else {
                    let line = read_http_line(&mut stream).await;
                    let resp = if line.starts_with("GET /system/info") {
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}", sj.len())
                    } else if line.starts_with("HEAD /cas/blobs/") {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                    } else if line.starts_with(&format!("PUT /cas/blobs/{bh}")) {
                        format!("HTTP/1.1 {reject_status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{rj}", rj.len())
                    } else if line.starts_with(&format!("PUT /cas/blobs/{gh}")) {
                        format!("HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{oj}", oj.len())
                    } else {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                    };
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });

    let (ev_tx, mut ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _notif_rx) = LibrarySchedulerActor::spawn_channel(read_pool.clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
    let sched_task = tokio::spawn(sched.run());
    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(5)).unwrap(),
    }).unwrap();
    let (engine, sync_h) = SyncEngineActor::new(ws, Arc::clone(&cas), Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1), device_model: dev_model("Desktop"), platform: ClientPlatform::Linux, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    sync_h.update_bearer_token("jwt-evict".into()).await.unwrap();
    sync_h.trigger_sync_cycle().await.unwrap();
    let mut status_rx = sync_h.status_receiver();
    timeout(Duration::from_secs(3), async {
        while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
            if status_rx.changed().await.is_err() { break; }
        }
    }).await.unwrap();

    // Eviction notice for b_bad with CasRejected MUST be delivered!
    let notice = timeout(Duration::from_secs(3), ev_rx.recv()).await.unwrap().expect("BookEvictionNotice on CAS 403/422");
    assert!(notice.book_ids.iter().any(|&id| id == b_bad));
    assert_eq!(notice.reason, BookEvictionReason::CasRejected);

    // Wait for OrderingBarrier sibling cmd3 (b_good) to unlock + push, and conflict_inbox to capture {cmd1, cmd2}!
    timeout(Duration::from_secs(3), async {
        loop {
            let has_sibling = pushed.lock().unwrap().contains(&cmd_id(3));
            let inbox = query_conflict_inbox(&read_pool).await.unwrap();
            let cards = query_bookshelf_cards(&read_pool).await.unwrap();
            if has_sibling && inbox.len() == 2 && cards.len() == 1 { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    let pushed_ids = pushed.lock().unwrap().clone();
    assert!(pushed_ids.contains(&cmd_id(3)), "OrderingBarrier sibling cmd3 MUST unlock and push");
    assert!(!pushed_ids.contains(&cmd_id(1)) && !pushed_ids.contains(&cmd_id(2)));

    let inbox = query_conflict_inbox(&read_pool).await.unwrap();
    assert_eq!(inbox.len(), 2);
    assert!(inbox.iter().any(|e| e.command_id == cmd_id(1) && e.error_code == expected_code));
    assert!(inbox.iter().any(|e| e.command_id == cmd_id(2) && e.error_code == expected_code));

    let cards = query_bookshelf_cards(&read_pool).await.unwrap();
    assert_eq!((cards.len(), cards[0].id), (1, b_good));
    assert!(cas.container_path(bad_hash).exists(), "Rule G-4(3): local .book container must remain intact on disk");

    sync_h.shutdown().await.unwrap();
    let _ = sched_h.shutdown().await;
    let _ = engine_task.await;
    sched_task.abort();
    srv.abort();
}

#[tokio::test]
async fn sync_engine_put_403_and_422_evict_hard_precondition_subgraph_and_unlock_ordering_barrier() {
    run_sync_engine_cas_reject_closed_loop("403 Forbidden", ErrorCode::CasPolicyRejected).await;
    run_sync_engine_cas_reject_closed_loop("422 Unprocessable Entity", ErrorCode::CasCorruptBook).await;
}

#[tokio::test]
async fn sync_engine_head_instant_hit_unlocks_with_zero_put_and_triple_mismatch_blocks_push() {
    // Part 1: HEAD 200 OK with exact triple headers (file_size + 42, book_type, file_size)
    // MUST unlock BlockedOnAsset with ZERO PUT requests and Push AddBook + dependent child SetBookTitle!
    {
        let tmp = TempDir::new().unwrap();
        let (sid, uid, cfg) = (server_id(81), user_id(81), default_cfg());
        let cas = Arc::new(LocalCasStore::open_or_create(
            tmp.path().join("cas"),
            tmp.path().join("staging"),
            tmp.path().join("covers"),
        ).unwrap());
        let mut ws = WorkspaceHandle::open_bound(&tmp.path().join("workspaces"), sid, uid, &driver_cfg()).await.unwrap();
        let read_pool = ws.read_pool().clone();

        let payload = b"PK\x03\x04head-instant-dedup-sync-engine-epub-payload";
        let sz = FileSize::try_new(payload.len() as u64).unwrap();
        let full_len = sz.as_u64() + BOOK_CONTAINER_HEADER_LEN as u64;
        let hash = cas.import_payload_fsync(BookType::Epub, sz, &mut Cursor::new(payload)).unwrap().content_hash();
        let b_dedup = book_id(81);

        {
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            submit_local_command(
                &mut tx, cas.registry(), &cfg, clock_in(1, 10_000), cmd_id(101),
                LibraryCommand::AddBook {
                    book_id: b_dedup, file_hash: hash, book_type: BookType::Epub,
                    file_size: sz, page_count: PageCount::new(15), title: title("InstantDedup"), group_id: None,
                },
            ).await.unwrap();
            submit_local_command(
                &mut tx, cas.registry(), &cfg, clock_in(1, 11_000), cmd_id(102),
                LibraryCommand::AddBookmark {
                    bookmark_id: bookmark_id(102), book_id: b_dedup,
                    locator: epub_bm_loc("OEBPS/ch1.xhtml", "/6/2!/4/2/1:0"),
                    progression: None, label: None,
                },
            ).await.unwrap();
            tx.commit().await.unwrap();
        }

        let pushed: Arc<Mutex<Vec<CommandId>>> = Arc::new(Mutex::new(Vec::new()));
        let head_count = Arc::new(AtomicUsize::new(0));
        let put_count = Arc::new(AtomicUsize::new(0));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        let (spush, hcnt, pcnt, target_hex) = (Arc::clone(&pushed), Arc::clone(&head_count), Arc::clone(&put_count), hash.to_hex());

        let srv = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (sp, hc, pc, hex, sj) = (Arc::clone(&spush), Arc::clone(&hcnt), Arc::clone(&pcnt), target_hex.clone(), sys_json.clone());
                tokio::spawn(async move {
                    let mut peek = [0u8; 512];
                    let n = stream.peek(&mut peek).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                    if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                        let mut ws_s = accept_async(stream).await.unwrap();
                        let (mut seq, mut prev) = (1u64, shiro_crypto::compute_genesis_chain_hash(sid, uid));
                        while let Some(Ok(Message::Text(txt))) = ws_s.next().await {
                            let frame: ClientWsFrame = serde_json::from_str(&txt).unwrap();
                            let reply = match frame {
                                ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(1_700_000_000_000) }),
                                ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(1_700_000_000_000) }),
                                ClientWsFrame::Push { batch_id, envelopes } => {
                                    let results = envelopes.into_iter().map(|env: CommandEnvelope| {
                                        sp.lock().unwrap().push(env.command_id);
                                        let nz = NonZeroServerSeq::try_new(seq).unwrap();
                                        seq += 1;
                                        prev = shiro_crypto::compute_chain_step_bytes(prev, nz.to_be_bytes(), env.command_id, &env.canonical_bytes().unwrap());
                                        PushCommandAck::Accepted { command_id: env.command_id, server_seq: nz, chain_hash: prev, envelope: env }
                                    }).collect();
                                    Some(ServerWsFrame::PushAck { batch_id, results, server_now_ms: ts(1_700_000_001_000) })
                                }
                                ClientWsFrame::Ping { .. } => Some(ServerWsFrame::Pong { server_now_ms: ts(1_700_000_001_000) }),
                                _ => None,
                            };
                            if let Some(r) = reply { let _ = ws_s.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await; }
                        }
                    } else {
                        let line = read_http_line(&mut stream).await;
                        let resp = if line.starts_with("GET /system/info") {
                            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}", sj.len())
                        } else if line.starts_with(&format!("HEAD /cas/blobs/{hex}")) {
                            hc.fetch_add(1, Ordering::AcqRel);
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {full_len}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\nConnection: close\r\n\r\n",
                                sz.as_u64()
                            )
                        } else if line.starts_with("PUT /cas/blobs/") {
                            pc.fetch_add(1, Ordering::AcqRel);
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                        } else {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                        };
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.shutdown().await;
                    }
                });
            }
        });

        let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
        let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(read_pool, cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
        let sched_task = tokio::spawn(sched.run());
        let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
            max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
            request_timeout: NonZeroDuration::try_new(Duration::from_secs(5)).unwrap(),
        }).unwrap();
        let (engine, sync_h) = SyncEngineActor::new(ws, Arc::clone(&cas), Some(content), sched_h.clone(), SyncEngineBootstrap {
            device_id: device_id(1), device_model: dev_model("DedupClient"), platform: ClientPlatform::Linux,
            runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        });
        let engine_task = tokio::spawn(engine.run());

        sync_h.update_bearer_token("jwt-dedup".into()).await.unwrap();
        sync_h.trigger_sync_cycle().await.unwrap();

        timeout(Duration::from_secs(3), async {
            loop {
                let done = {
                    let ids = pushed.lock().unwrap();
                    ids.contains(&cmd_id(101)) && ids.contains(&cmd_id(102))
                };
                if done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();

        assert!(head_count.load(Ordering::Acquire) >= 1, "SyncEngineActor must probe HEAD /cas/blobs/{{hash}}");
        assert_eq!(put_count.load(Ordering::Acquire), 0, "Rule D-8(4) instant hit MUST emit ZERO PUT requests");
        let ids = pushed.lock().unwrap().clone();
        let pos_101 = ids.iter().position(|&c| c == cmd_id(101)).expect("AddBook pushed");
        let pos_102 = ids.iter().position(|&c| c == cmd_id(102)).expect("dependent SetBookTitle pushed");
        assert!(pos_101 < pos_102, "AddBook must push before dependent SetBookTitle");

        sync_h.shutdown().await.unwrap();
        let _ = sched_h.shutdown().await;
        let _ = engine_task.await;
        sched_task.abort();
        srv.abort();
    }

    // Part 2: HEAD 200 OK with mismatched triple header (Content-Length == file_size, missing +42B)
    // MUST NEVER be treated as InstantHit to unlock assetless AddBook Push!
    {
        let tmp = TempDir::new().unwrap();
        let (sid, uid, cfg) = (server_id(82), user_id(82), default_cfg());
        let cas = Arc::new(LocalCasStore::open_or_create(
            tmp.path().join("cas"),
            tmp.path().join("staging"),
            tmp.path().join("covers"),
        ).unwrap());
        let mut ws = WorkspaceHandle::open_bound(&tmp.path().join("workspaces"), sid, uid, &driver_cfg()).await.unwrap();
        let read_pool = ws.read_pool().clone();

        let payload = b"PK\x03\x04head-mismatch-must-not-instant-unlock";
        let sz = FileSize::try_new(payload.len() as u64).unwrap();
        let hash = cas.import_payload_fsync(BookType::Epub, sz, &mut Cursor::new(payload)).unwrap().content_hash();
        let b_mm = book_id(82);

        {
            let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
            submit_local_command(
                &mut tx, cas.registry(), &cfg, clock_in(1, 10_000), cmd_id(201),
                LibraryCommand::AddBook {
                    book_id: b_mm, file_hash: hash, book_type: BookType::Epub,
                    file_size: sz, page_count: PageCount::new(10), title: title("MismatchGuard"), group_id: None,
                },
            ).await.unwrap();
            tx.commit().await.unwrap();
        }

        let pushed: Arc<Mutex<Vec<CommandId>>> = Arc::new(Mutex::new(Vec::new()));
        let head_count = Arc::new(AtomicUsize::new(0));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        let (spush, hcnt, target_hex) = (Arc::clone(&pushed), Arc::clone(&head_count), hash.to_hex());

        let srv = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (sp, hc, hex, sj) = (Arc::clone(&spush), Arc::clone(&hcnt), target_hex.clone(), sys_json.clone());
                tokio::spawn(async move {
                    let mut peek = [0u8; 512];
                    let n = stream.peek(&mut peek).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                    if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                        let mut ws_s = accept_async(stream).await.unwrap();
                        let (mut seq, mut prev) = (1u64, shiro_crypto::compute_genesis_chain_hash(sid, uid));
                        while let Some(Ok(Message::Text(txt))) = ws_s.next().await {
                            let frame: ClientWsFrame = serde_json::from_str(&txt).unwrap();
                            let reply = match frame {
                                ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(1_700_000_000_000) }),
                                ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(1_700_000_000_000) }),
                                ClientWsFrame::Push { batch_id, envelopes } => {
                                    let results = envelopes.into_iter().map(|env: CommandEnvelope| {
                                        sp.lock().unwrap().push(env.command_id);
                                        let nz = NonZeroServerSeq::try_new(seq).unwrap();
                                        seq += 1;
                                        prev = shiro_crypto::compute_chain_step_bytes(prev, nz.to_be_bytes(), env.command_id, &env.canonical_bytes().unwrap());
                                        PushCommandAck::Accepted { command_id: env.command_id, server_seq: nz, chain_hash: prev, envelope: env }
                                    }).collect();
                                    Some(ServerWsFrame::PushAck { batch_id, results, server_now_ms: ts(1_700_000_001_000) })
                                }
                                ClientWsFrame::Ping { .. } => Some(ServerWsFrame::Pong { server_now_ms: ts(1_700_000_001_000) }),
                                _ => None,
                            };
                            if let Some(r) = reply { let _ = ws_s.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await; }
                        }
                    } else {
                        let line = read_http_line(&mut stream).await;
                        let resp = if line.starts_with("GET /system/info") {
                            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}", sj.len())
                        } else if line.starts_with(&format!("HEAD /cas/blobs/{hex}")) {
                            hc.fetch_add(1, Ordering::AcqRel);
                            // Deliberately omit +42B from Content-Length -> CasHeadProbeOutcome::MetadataMismatch!
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\nConnection: close\r\n\r\n",
                                sz.as_u64(),
                                sz.as_u64()
                            )
                        } else if line.starts_with(&format!("PUT /cas/blobs/{hex}")) {
                            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                        } else {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                        };
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.shutdown().await;
                    }
                });
            }
        });

        let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
        let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(read_pool, cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
        let sched_task = tokio::spawn(sched.run());
        let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
            max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
            request_timeout: NonZeroDuration::try_new(Duration::from_secs(5)).unwrap(),
        }).unwrap();
        let (engine, sync_h) = SyncEngineActor::new(ws, Arc::clone(&cas), Some(content), sched_h.clone(), SyncEngineBootstrap {
            device_id: device_id(1), device_model: dev_model("MismatchClient"), platform: ClientPlatform::Linux,
            runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        });
        let engine_task = tokio::spawn(engine.run());

        sync_h.update_bearer_token("jwt-mm".into()).await.unwrap();
        sync_h.trigger_sync_cycle().await.unwrap();
        let mut status_rx = sync_h.status_receiver();
        timeout(Duration::from_secs(3), async {
            while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
                if status_rx.changed().await.is_err() { break; }
            }
        }).await.unwrap();
        timeout(Duration::from_secs(3), async {
            while head_count.load(Ordering::Acquire) == 0 {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert!(
            !pushed.lock().unwrap().contains(&cmd_id(201)),
            "Rule D-8(4): HEAD 200 OK with triple-header mismatch MUST NEVER unlock assetless AddBook Push"
        );

        sync_h.shutdown().await.unwrap();
        let _ = sched_h.shutdown().await;
        let _ = engine_task.await;
        sched_task.abort();
        srv.abort();
    }
}
