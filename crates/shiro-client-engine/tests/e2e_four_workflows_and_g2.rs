#![cfg(test)]

mod common;

use std::{
    io::{Cursor, Read},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}},
    time::Duration,
};
use common::{
    book_id, clock_in, cmd_id, default_cfg, dev_model, device_id, driver_cfg, gname, group_id,
    server_id, tel_header, title, ts, user_id,
};
use futures_util::{SinkExt, StreamExt};
use shiro_book_container::BOOK_CONTAINER_HEADER_LEN;
use shiro_client_engine::{
    BookEvictionHandler, ContentPlaneClient, ContentPlaneLimits, LibrarySchedulerActor, LocalCasStore,
    LocalWriteTx, RegionFrame, RegionKind, RegionSnapshotPayload, SyncConnectionSnapshot,
    SyncEngineActor, SyncEngineBootstrap, WorkspaceHandle, WorkspaceState,
    dag::{submit_local_command, submit_single_tx_fanout},
    db::{query_bookshelf_cards, query_group_tree},
    workspace::record_local_telemetry_event,
};
use shiro_domain::{
    BookProgression, BookType, CommandId, FileSize, NavigationLocator, PageCount, PdfDestination,
    RecordId, UserId,
};
use shiro_protocol::{
    CasUploadResponseDto, ClientPlatform, ClientWsFrame, CommandEnvelope, InteractionEventKind,
    LibraryCommand, LocalSeq, NonZeroDuration, NonZeroServerSeq, OutboxStatus, PageTurnDirection,
    ProtocolVersion, PushCommandAck, ReaderRenderMode, ServerWsFrame, SystemInfoDto,
    TelemetryPayload, TelemetryStreamKind, TimelineCursor,
};
use shiro_sync_kernel::CasLookup;
use tempfile::TempDir;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};

async fn mark_all_outbox_ever_sent(tx: &mut LocalWriteTx<'_>) {
    for mut row in tx.work_write().load_all_outbox_rows().await.unwrap() {
        row.ever_sent = true;
        row.status = OutboxStatus::Queued { ever_sent: true };
        tx.work_write().upsert_outbox_row(&row).await.unwrap();
    }
}

fn try_decode_chunked(data: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut i) = (Vec::new(), 0usize);
    loop {
        let crlf = data[i..].windows(2).position(|w| w == b"\r\n")?;
        let sz = usize::from_str_radix(std::str::from_utf8(&data[i..i + crlf]).ok()?.split(';').next()?.trim(), 16).ok()?;
        i += crlf + 2;
        if sz == 0 { return (data.len() >= i + 2).then_some(out); }
        if data.len() < i + sz + 2 { return None; }
        out.extend_from_slice(&data[i..i + sz]);
        i += sz + 2;
    }
}

async fn read_http_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let (mut buf, mut chunk, mut hdr_end, mut cl, mut chunked) = (Vec::with_capacity(4096), [0u8; 4096], None, None::<usize>, false);
    loop {
        if let Some(end) = hdr_end {
            if let Some(n) = cl { if buf.len() >= end + n { return (String::from_utf8_lossy(&buf[..end]).into_owned(), buf[end..end + n].to_vec()); } }
            else if chunked { if let Some(d) = try_decode_chunked(&buf[end..]) { return (String::from_utf8_lossy(&buf[..end]).into_owned(), d); } }
            else { return (String::from_utf8_lossy(&buf[..end]).into_owned(), buf[end..].to_vec()); }
        }
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 { break; }
        buf.extend_from_slice(&chunk[..n]);
        if hdr_end.is_none() && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            hdr_end = Some(pos + 4);
            for line in String::from_utf8_lossy(&buf[..pos]).lines() {
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") { cl = v.trim().parse::<usize>().ok(); }
                    else if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") { chunked = true; }
                    else if k.eq_ignore_ascii_case("expect") && v.to_ascii_lowercase().contains("100-continue") { let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await; }
                }
            }
        }
    }
    let end = hdr_end.unwrap_or(buf.len());
    (String::from_utf8_lossy(&buf[..end]).into_owned(), buf[end..].to_vec())
}

fn collect_ts_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_ts_sources(&path, out);
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("ts" | "tsx")) {
            out.push(path);
        }
    }
}

fn assert_frontend_ui_zero_remote_network_primitives() {
    let packages_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/client/ui/packages");
    assert!(packages_dir.is_dir(), "missing frontend packages dir: {}", packages_dir.display());
    let mut ui_files = Vec::new();
    for pkg in std::fs::read_dir(&packages_dir).unwrap() {
        let src_dir = pkg.unwrap().path().join("src");
        if src_dir.is_dir() {
            collect_ts_sources(&src_dir, &mut ui_files);
        }
    }
    assert!(!ui_files.is_empty(), "Rule G-2 scan must discover > 0 frontend *.ts/*.tsx source files");
    const FORBIDDEN_NET_PATTERNS: &[&str] = &[
        "new WebSocket(",
        "XMLHttpRequest",
        "EventSource",
        "navigator.sendBeacon",
        "/sync/ws",
        "/cas/blobs",
        "/cas/covers",
        "/system/info",
        "/auth/login",
        "/auth/refresh",
        "/auth/logout",
        "ws://",
        "wss://",
    ];
    for path in &ui_files {
        let src = std::fs::read_to_string(path).unwrap();
        for pattern in FORBIDDEN_NET_PATTERNS {
            assert!(
                !src.contains(pattern),
                "Rule G-2 violation: frontend source {} contains forbidden remote network primitive `{pattern}`",
                path.display()
            );
        }
    }
}

#[tokio::test]
async fn e2e_workflow1_inner_loop_g7_merge_g8_dissolve_and_g2_zero_network() {
    // Rule G-2 static boundary check: frontend TypeScript UI packages MUST contain zero direct remote network calls.
    assert_frontend_ui_zero_remote_network_primitives();

    let tmp = TempDir::new().unwrap();
    let ws_root = tmp.path().join("workspaces");
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());
    let mut ws = WorkspaceHandle::open_local(&ws_root, &driver_cfg()).await.unwrap();
    let read_pool = ws.read_pool().clone();
    let cfg = default_cfg();
    let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _notif_rx) = LibrarySchedulerActor::spawn_channel(read_pool.clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
    let sched_task = tokio::spawn(sched.run());
    let mut sub_books = sched_h.subscribe(RegionKind::Bookshelf).await.unwrap();
    assert!(matches!(sub_books.initial_snapshot, RegionFrame::InitialSnapshot(RegionSnapshotPayload::Bookshelf(ref v)) if v.is_empty()));
    let raw = b"PK\x03\x04e2e-inner-loop-epub-payload-bytes";
    let sz = FileSize::try_new(raw.len() as u64).unwrap();
    let tok = cas.import_payload_fsync(BookType::Epub, sz, &mut Cursor::new(raw)).unwrap();
    assert_eq!(cas.registry().lookup(tok.content_hash()), Some((BookType::Epub, sz)));
    let (hdr, mut reader) = cas.open_payload_reader_lazy(tok.content_hash()).unwrap();
    assert_eq!((hdr.content_hash(), hdr.book_type(), hdr.payload_size()), (tok.content_hash(), BookType::Epub, sz));
    let mut read_back = Vec::new();
    reader.read_to_end(&mut read_back).unwrap();
    assert_eq!(read_back, raw);

    // Seed G2("SciFi"), child subgroup G3("Classic" under G2), split G1("SciFi (1)"), and B1 in G1.
    let fp1 = {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 10_000), cmd_id(1), LibraryCommand::CreateGroup { group_id: group_id(2), name: gname("SciFi"), parent_id: None }).await.unwrap();
        submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 10_200), cmd_id(2), LibraryCommand::CreateGroup { group_id: group_id(3), name: gname("Classic"), parent_id: Some(group_id(2)) }).await.unwrap();
        submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 10_500), cmd_id(3), LibraryCommand::CreateGroup { group_id: group_id(1), name: gname("SciFi (1)"), parent_id: None }).await.unwrap();
        let o4 = submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 11_000), cmd_id(4), LibraryCommand::AddBook {
            book_id: book_id(1), file_hash: tok.content_hash(), book_type: BookType::Epub, file_size: sz,
            page_count: PageCount::new(42), title: title("Dune"), group_id: Some(group_id(1)),
        }).await.unwrap();
        mark_all_outbox_ever_sent(&mut tx).await;
        tx.commit().await.unwrap();
        o4.affected_footprint
    };
    sched_h.invalidate_footprint(fp1).await.unwrap();
    assert!(matches!(timeout(Duration::from_secs(2), sub_books.updates.recv()).await.unwrap().unwrap(), RegionFrame::CoalescedBatchDiff(_)));

    // Rule G-7(3) Merge: MoveBook(B1: G1 -> G2) + DeleteGroup(G1).
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let merge = submit_single_tx_fanout(&mut tx, cas.registry(), &cfg, clock_in(1, 12_000), vec![
            (cmd_id(5), LibraryCommand::MoveBook { book_id: book_id(1), group_id: Some(group_id(2)) }),
            (cmd_id(6), LibraryCommand::DeleteGroup { group_id: group_id(1) }),
        ]).await.unwrap();
        assert_eq!(merge.committed_envelopes.len(), 2);
        assert!(merge.committed_envelopes[1].precondition_cmd_ids.contains(&cmd_id(5)));
        mark_all_outbox_ever_sent(&mut tx).await;
        tx.commit().await.unwrap();
    }
    let cards_m = query_bookshelf_cards(ws.read_pool()).await.unwrap();
    assert_eq!((cards_m.len(), cards_m[0].id, cards_m[0].group_id), (1, book_id(1), Some(group_id(2))));

    // Rule G-8(1) DissolveGroup: lift subgroup G3 -> root + evacuate B1 -> root + DeleteGroup(G2) in one tx!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let dissolve = submit_single_tx_fanout(&mut tx, cas.registry(), &cfg, clock_in(1, 13_000), vec![
            (cmd_id(7), LibraryCommand::MoveGroup { group_id: group_id(3), parent_id: None }),
            (cmd_id(8), LibraryCommand::MoveBook { book_id: book_id(1), group_id: None }),
            (cmd_id(9), LibraryCommand::DeleteGroup { group_id: group_id(2) }),
        ]).await.unwrap();
        assert_eq!(dissolve.committed_envelopes.len(), 3);
        assert!(dissolve.committed_envelopes[2].precondition_cmd_ids.contains(&cmd_id(7)));
        assert!(dissolve.committed_envelopes[2].precondition_cmd_ids.contains(&cmd_id(8)));
        tx.commit().await.unwrap();
    }
    let cards = query_bookshelf_cards(ws.read_pool()).await.unwrap();
    assert_eq!((cards.len(), cards[0].id, cards[0].group_id), (1, book_id(1), None));
    let groups = query_group_tree(&read_pool).await.unwrap();
    assert_eq!((groups.len(), groups[0].id, groups[0].parent_id), (1, group_id(3), None));

    // Rule G-2 offline facade: launch SyncEngineActor with `content_client: None` (`OfflineLocalOnly`) and verify
    // Inner Loop single + fanout writes persist locally and emit RegionFrame::CoalescedBatchDiff via LibrarySchedulerActor.
    while sub_books.updates.try_recv().is_ok() {}
    let (engine, sync_h) = SyncEngineActor::new(
        ws,
        Arc::clone(&cas),
        None,
        sched_h.clone(),
        SyncEngineBootstrap {
            device_id: device_id(1),
            device_model: dev_model("Offline Local Desktop"),
            platform: ClientPlatform::Linux,
            runtime_cfg: cfg,
            mailbox_capacity: NonZeroUsize::new(32).unwrap(),
        },
    );
    assert_eq!(*sync_h.status_receiver().borrow(), SyncConnectionSnapshot::OfflineLocalOnly);
    let engine_task = tokio::spawn(engine.run());

    let local_o = sync_h
        .submit_local_command(
            cmd_id(20),
            LibraryCommand::CreateGroup { group_id: group_id(4), name: gname("Offline G2"), parent_id: None },
        )
        .await
        .unwrap();
    assert_eq!(local_o.committed_envelopes.len(), 1);
    let fanout_o = sync_h
        .submit_fanout_commands(vec![
            (cmd_id(21), LibraryCommand::MoveBook { book_id: book_id(1), group_id: Some(group_id(4)) }),
            (cmd_id(22), LibraryCommand::SetBookTitle { book_id: book_id(1), title: title("Dune Offline G2") }),
        ])
        .await
        .unwrap();
    assert_eq!(fanout_o.committed_envelopes.len(), 2);
    assert!(matches!(
        timeout(Duration::from_secs(2), sub_books.updates.recv()).await.unwrap().unwrap(),
        RegionFrame::CoalescedBatchDiff(_)
    ));
    assert_eq!(*sync_h.status_receiver().borrow(), SyncConnectionSnapshot::OfflineLocalOnly);

    let cards_offline = query_bookshelf_cards(&read_pool).await.unwrap();
    assert_eq!(cards_offline.len(), 1);
    assert_eq!(
        (cards_offline[0].id, cards_offline[0].group_id, cards_offline[0].title.as_str()),
        (book_id(1), Some(group_id(4)), "Dune Offline G2")
    );
    let groups_offline = query_group_tree(&read_pool).await.unwrap();
    assert_eq!(groups_offline.len(), 2);

    sync_h.shutdown().await.unwrap();
    let _ = engine_task.await;
    sched_h.shutdown().await.unwrap();
    sched_task.abort();

    let reopened = WorkspaceHandle::open_local(&ws_root, &driver_cfg()).await.unwrap();
    let cards_reopen = query_bookshelf_cards(reopened.read_pool()).await.unwrap();
    assert_eq!(
        (cards_reopen.len(), cards_reopen[0].group_id, cards_reopen[0].title.as_str()),
        (1, Some(group_id(4)), "Dune Offline G2")
    );
    assert_eq!(reopened.close_and_checkpoint().await.unwrap().busy, 0);
}

#[tokio::test]
async fn e2e_workflows_2_3_4_workspace_upgrade_cas_push_and_telemetry_cycle() {
    let tmp = TempDir::new().unwrap();
    let (ws_root, cfg, sid, uid, bid) = (tmp.path().join("workspaces"), default_cfg(), server_id(7), user_id(7), book_id(20));
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());
    let raw_book = b"PK\x03\x04e2e-offline-bound-upgrade-book";
    let book_sz = FileSize::try_new(raw_book.len() as u64).unwrap();
    let book_hash = cas.import_payload_fsync(BookType::Epub, book_sz, &mut Cursor::new(raw_book)).unwrap().content_hash();
    let mut local_ws = WorkspaceHandle::open_local(&ws_root, &driver_cfg()).await.unwrap();
    assert!(matches!(local_ws.state(), WorkspaceState::UnboundLocal { .. }));
    {
        let mut tx = local_ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 20_000), cmd_id(10), LibraryCommand::CreateGroup { group_id: group_id(10), name: gname("Upgraded"), parent_id: None }).await.unwrap();
        submit_local_command(&mut tx, cas.registry(), &cfg, clock_in(1, 20_500), cmd_id(11), LibraryCommand::AddBook {
            book_id: bid, file_hash: book_hash, book_type: BookType::Epub, file_size: book_sz,
            page_count: PageCount::new(12), title: title("Bound E2E Book"), group_id: Some(group_id(10)),
        }).await.unwrap();
        tx.commit().await.unwrap();
    }
    // Rule D-9(3) / 附录 B.3: Record UnboundLocal offline desktop 2-stream telemetry (`recorded_user_id == None`)
    // before upgrading to Bound, verifying first-bind backfill binds `header.user_id == uid` and advances cursors.
    let local_state = local_ws.state().clone();
    let off_prog = record_local_telemetry_event(
        local_ws.lsm_store_mut(),
        &local_state,
        tel_header(900, bid, 21_000, 500),
        TelemetryPayload::ProgressSample {
            locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 3 } },
            chapter_index: Some(1),
            progression: BookProgression::try_new(0.15).unwrap(),
            visible_start_offset: None,
            visible_end_offset: None,
            render_mode: ReaderRenderMode::FixedPage,
            is_closing_flush: false,
        },
    )
    .unwrap();
    assert_eq!(off_prog.recorded_user_id, None);
    let off_int = record_local_telemetry_event(
        local_ws.lsm_store_mut(),
        &local_state,
        tel_header(901, bid, 21_100, 600),
        TelemetryPayload::InteractionEvent {
            kind: InteractionEventKind::PageTurn { direction: PageTurnDirection::Forward, page_delta: 1 },
        },
    )
    .unwrap();
    assert_eq!(off_int.recorded_user_id, None);

    let bound_ws = local_ws.upgrade_local_to_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    assert_eq!(bound_ws.state().bound_identity(), Some((sid, uid)));
    let read_pool = bound_ws.read_pool().clone();

    let (seq_gen, timeline, pushed_ids, telemetry_received) = (
        Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(Vec::<(usize, String)>::new())),
        Arc::new(Mutex::new(Vec::<CommandId>::new())),
        Arc::new(Mutex::new(Vec::<(TelemetryStreamKind, LocalSeq, RecordId, UserId)>::new())),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (sgen, stl, spush, stelu) = (Arc::clone(&seq_gen), Arc::clone(&timeline), Arc::clone(&pushed_ids), Arc::clone(&telemetry_received));
    let ws_srv = tokio::spawn(async move {
        let sys_json = serde_json::to_string(&SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT }).unwrap();
        let put_json = serde_json::to_string(&CasUploadResponseDto { file_hash: book_hash, book_type: BookType::Epub, payload_size: book_sz, page_count: PageCount::new(12) }).unwrap();
        while let Ok((mut stream, _)) = listener.accept().await {
            let (sgen, stl, spush, stelu, sj, pj) = (Arc::clone(&sgen), Arc::clone(&stl), Arc::clone(&spush), Arc::clone(&stelu), sys_json.clone(), put_json.clone());
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws = accept_async(stream).await.unwrap();
                    let (mut next_seq, mut prev) = (1u64, shiro_crypto::compute_genesis_chain_hash(sid, uid));
                    while let Some(Ok(Message::Text(txt))) = ws.next().await {
                        let resp = match serde_json::from_str::<ClientWsFrame>(&txt).unwrap() {
                            ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk { server_id: sid, user_id: uid, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::Genesis, server_now_ms: ts(1_700_000_000_000) }),
                            ClientWsFrame::Push { batch_id, envelopes } => {
                                let results = envelopes.into_iter().map(|env: CommandEnvelope| {
                                    let tag = if env.command_id == cmd_id(10) { "push:10" } else if env.command_id == cmd_id(11) { "push:11" } else { "push:other" };
                                    stl.lock().unwrap().push((sgen.fetch_add(1, Ordering::SeqCst), tag.into()));
                                    spush.lock().unwrap().push(env.command_id);
                                    let nz = NonZeroServerSeq::try_new(next_seq).unwrap();
                                    next_seq += 1;
                                    prev = shiro_crypto::compute_chain_step_bytes(prev, nz.to_be_bytes(), env.command_id, &env.canonical_bytes().unwrap());
                                    PushCommandAck::Accepted { command_id: env.command_id, server_seq: nz, chain_hash: prev, envelope: env }
                                }).collect();
                                Some(ServerWsFrame::PushAck { batch_id, results, server_now_ms: ts(1_700_000_001_000) })
                            }
                            ClientWsFrame::ReadingPulse { telemetry_batch, .. } => {
                                let acks = telemetry_batch.iter().map(|r| {
                                    stelu.lock().unwrap().push((r.stream_kind(), r.local_seq, r.header.record_id, r.header.user_id));
                                    (r.stream_kind(), r.local_seq)
                                }).collect();
                                Some(ServerWsFrame::ReadingPulseAck { acked_cursors: acks, server_now_ms: ts(1_700_000_002_000) })
                            }
                            ClientWsFrame::TelemetryBatch { records, .. } => {
                                let acks = records.iter().map(|r| {
                                    stelu.lock().unwrap().push((r.stream_kind(), r.local_seq, r.header.record_id, r.header.user_id));
                                    (r.stream_kind(), r.local_seq)
                                }).collect();
                                Some(ServerWsFrame::ReadingPulseAck { acked_cursors: acks, server_now_ms: ts(1_700_000_002_000) })
                            }
                            ClientWsFrame::Ping { .. } => Some(ServerWsFrame::Pong { server_now_ms: ts(1_700_000_002_000) }),
                            ClientWsFrame::QueryBookProgressList { query_id, book_id } => Some(ServerWsFrame::BookProgressListReply { query_id, book_id, device_positions: vec![] }),
                            _ => None,
                        };
                        if let Some(r) = resp { let _ = ws.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await; }
                    }
                } else {
                    let (req, body) = read_http_request(&mut stream).await;
                    let resp = if req.starts_with("GET /system/info") {
                        stl.lock().unwrap().push((sgen.fetch_add(1, Ordering::SeqCst), "sys_info".into()));
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}", sj.len())
                    } else if req.starts_with("HEAD /cas/blobs/") {
                        stl.lock().unwrap().push((sgen.fetch_add(1, Ordering::SeqCst), "cas_head".into()));
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                    } else if req.starts_with("PUT /cas/blobs/") {
                        assert_eq!(body.len(), BOOK_CONTAINER_HEADER_LEN + raw_book.len());
                        stl.lock().unwrap().push((sgen.fetch_add(1, Ordering::SeqCst), "cas_put".into()));
                        format!("HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pj}", pj.len())
                    } else { "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into() };
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
        }
    });

    let (ev_tx, _ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _notif_rx) = LibrarySchedulerActor::spawn_channel(read_pool.clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap());
    let sched_task = tokio::spawn(sched.run());
    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(), request_timeout: NonZeroDuration::try_new(Duration::from_secs(3)).unwrap(),
    }).unwrap();
    let (engine, sync_h) = SyncEngineActor::new(bound_ws, cas, Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1), device_model: dev_model("Linux Laptop"), platform: ClientPlatform::Linux, runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    sync_h.update_bearer_token("jwt-e2e".into()).await.unwrap();
    sync_h.trigger_sync_cycle().await.unwrap();
    let mut status_rx = sync_h.status_receiver();
    timeout(Duration::from_secs(3), async { while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) { if status_rx.changed().await.is_err() { break; } } }).await.unwrap();
    timeout(Duration::from_secs(3), async {
        loop {
            let done = { let ids = pushed_ids.lock().unwrap(); ids.contains(&cmd_id(10)) && ids.contains(&cmd_id(11)) };
            if done { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    let seq_of = |tag: &str| timeline.lock().unwrap().iter().find(|(_, t)| t == tag).map(|(s, _)| *s).unwrap_or_else(|| panic!("missing {tag}"));
    assert!(seq_of("sys_info") < seq_of("cas_head") && seq_of("cas_head") < seq_of("cas_put") && seq_of("cas_put") < seq_of("push:11"));
    assert!(seq_of("sys_info") < seq_of("push:10") && seq_of("push:10") < seq_of("push:11"));
    let cards_live = query_bookshelf_cards(&read_pool).await.unwrap();
    assert_eq!((cards_live.len(), cards_live[0].id, cards_live[0].group_id), (1, bid, Some(group_id(10))));

    // Workflow 4 (§1.2.4): Open book -> record progress -> close tail flush -> wire telemetry binds UserId!
    let loc = NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 7 } };
    let prog = BookProgression::try_new(0.35).unwrap();
    let _ = sync_h.on_book_opened(bid).await.unwrap();
    let mk_prog = |closing| TelemetryPayload::ProgressSample {
        locator: loc.clone(), chapter_index: Some(1), progression: prog,
        visible_start_offset: None, visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: closing,
    };
    let close_prog_hdr = tel_header(2, bid, 31_000, 2000);
    let close_int_hdr = tel_header(3, bid, 31_001, 2001);
    sync_h.record_telemetry(tel_header(1, bid, 30_000, 1000), mk_prog(false)).await.unwrap();
    sync_h.on_book_closed(bid, (close_prog_hdr, mk_prog(true)), close_int_hdr).await.unwrap();
    sync_h.trigger_sync_cycle().await.unwrap();
    timeout(Duration::from_secs(3), async {
        loop {
            let ready = {
                let recs = telemetry_received.lock().unwrap();
                recs.iter().any(|(_, _, rid, _)| *rid == off_prog.header.record_id)
                    && recs.iter().any(|(_, _, rid, _)| *rid == off_int.header.record_id)
                    && recs.iter().any(|(_, _, rid, _)| *rid == close_prog_hdr.record_id)
                    && recs.iter().any(|(_, _, rid, _)| *rid == close_int_hdr.record_id)
            };
            if ready { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let recs = telemetry_received.lock().unwrap().clone();
    assert!(!recs.is_empty() && recs.iter().all(|&(_, _, _, u)| u == uid));
    assert!(recs.iter().any(|&(k, s, rid, u)| k == TelemetryStreamKind::Progress && s == off_prog.local_seq && rid == off_prog.header.record_id && u == uid));
    assert!(recs.iter().any(|&(k, s, rid, u)| k == TelemetryStreamKind::Interaction && s == off_int.local_seq && rid == off_int.header.record_id && u == uid));
    let max_prog_seq = recs.iter().filter(|(k, ..)| *k == TelemetryStreamKind::Progress).map(|(_, s, ..)| *s).max().unwrap();
    let max_int_seq = recs.iter().filter(|(k, ..)| *k == TelemetryStreamKind::Interaction).map(|(_, s, ..)| *s).max().unwrap();
    assert!(max_prog_seq > off_prog.local_seq && max_int_seq > off_int.local_seq);
    sync_h.shutdown().await.unwrap();
    let _ = sched_h.shutdown().await;
    let _ = engine_task.await;
    sched_task.abort();
    ws_srv.abort();
    let mut reopened = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    assert_eq!(reopened.lsm_store().get_upload_cursor(TelemetryStreamKind::Progress).unwrap(), max_prog_seq);
    assert_eq!(reopened.lsm_store().get_upload_cursor(TelemetryStreamKind::Interaction).unwrap(), max_int_seq);
    assert!(reopened.lsm_store().read_pending_upload_batch(NonZeroUsize::new(32).unwrap()).unwrap().is_empty());
    let cards_after = query_bookshelf_cards(reopened.read_pool()).await.unwrap();
    assert_eq!((cards_after.len(), cards_after[0].id, cards_after[0].group_id), (1, bid, Some(group_id(10))));
    let mut tx = reopened.write_db_mut().begin_local_write_tx().await.unwrap();
    assert!(tx.work_write().load_all_outbox_rows().await.unwrap().is_empty());
    assert_eq!(tx.base_read().load_sync_meta().await.unwrap().cursor.server_seq().as_u64(), 2);
    tx.commit().await.unwrap();
    assert_eq!(reopened.close_and_checkpoint().await.unwrap().busy, 0);
}
