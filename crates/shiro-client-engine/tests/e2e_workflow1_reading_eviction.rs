#![cfg(test)]

mod common;

use std::{
    io::Cursor,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use common::{
    book_id, clock_in, cmd_id, default_cfg, dev_model, device_id, driver_cfg, gname, group_id,
    server_id, tel_header, title, ts, user_id,
};
use futures_util::{SinkExt, StreamExt};
use shiro_book_container::BOOK_CONTAINER_HEADER_LEN;
use shiro_client_engine::{
    BookEvictionHandler, BookEvictionReason, ContentPlaneClient, ContentPlaneLimits,
    LibrarySchedulerActor, LocalCasStore, RegionFrame, RegionKind, SyncConnectionSnapshot,
    SyncEngineActor, SyncEngineBootstrap, WorkspaceHandle,
    dag::submit_local_command,
    db::{query_archived_books, query_bookshelf_cards},
    workspace::{flush_book_close_or_eviction_tail, open_book_instant_resume},
};
use shiro_domain::{
    BookProgression, BookType, CommandId, FileSize, NavigationLocator, PageCount, PdfDestination,
};
use shiro_protocol::{
    CasUploadResponseDto, ClientPlatform, ClientWsFrame, CommandEnvelope, HEADER_SHIRO_BOOK_TYPE,
    HEADER_SHIRO_PAYLOAD_SIZE, Hlc, InteractionEventKind, LibraryCommand, NonZeroDuration,
    NonZeroServerSeq, OutboxStatus, ProtocolVersion, PushCommandAck, ReaderRenderMode,
    ServerWsFrame, SystemInfoDto, TelemetryPayload, TimelineCursor,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
    time::timeout,
};
use tokio_tungstenite::{accept_async, tungstenite::Message};

#[tokio::test]
async fn e2e_workflow1_reading_time_archive_and_delete_eviction_flushes_tail_and_retains_cas() {
    let tmp = TempDir::new().unwrap();
    let cas = LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap();
    let mut ws = WorkspaceHandle::open_local(&tmp.path().join("workspaces"), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();

    let (ev_tx, mut ev_rx) = BookEvictionHandler::bounded_channel(NonZeroUsize::new(8).unwrap());
    let (sched, sched_h, _notif_rx) = LibrarySchedulerActor::spawn_channel(
        ws.read_pool().clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap(),
    );
    let sched_task = tokio::spawn(sched.run());

    let raw = b"PK\x03\x04e2e-reading-eviction-immutable-book-payload";
    let sz = FileSize::try_new(raw.len() as u64).unwrap();
    let tok = cas.import_payload_fsync(BookType::Epub, sz, &mut Cursor::new(raw)).unwrap();

    // Seed AddBook (marked ever_sent = true so ArchiveBook & DeleteBook take standard eviction paths).
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(
            &mut tx, cas.registry(), &cfg, clock_in(1, 10_000), cmd_id(1),
            LibraryCommand::AddBook {
                book_id: book_id(1), file_hash: tok.content_hash(), book_type: BookType::Epub,
                file_size: sz, page_count: PageCount::new(40), title: title("Reading Book"), group_id: None,
            },
        ).await.unwrap();
        for mut row in tx.work_write().load_all_outbox_rows().await.unwrap() {
            row.ever_sent = true;
            row.status = OutboxStatus::Queued { ever_sent: true };
            tx.work_write().upsert_outbox_row(&row).await.unwrap();
        }
        tx.commit().await.unwrap();
    }

    // 1) ArchiveBook while reading -> LibrarySchedulerActor forwards EffectivelyArchived via ev_rx -> tail flush -> .book retained!
    let arch_notice = {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let out = submit_local_command(
            &mut tx, cas.registry(), &cfg, clock_in(1, 14_000), cmd_id(2),
            LibraryCommand::ArchiveBook { book_id: book_id(1), archived: true },
        ).await.unwrap();
        for mut row in tx.work_write().load_all_outbox_rows().await.unwrap() {
            row.ever_sent = true;
            row.status = OutboxStatus::Queued { ever_sent: true };
            tx.work_write().upsert_outbox_row(&row).await.unwrap();
        }
        tx.commit().await.unwrap();
        out.eviction_notice.expect("ArchiveBook must emit eviction notice")
    };
    sched_h.trigger_eviction(arch_notice).await.unwrap();
    let got_arch = timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
    assert_eq!(got_arch.reason, BookEvictionReason::EffectivelyArchived);
    assert!(got_arch.book_ids.iter().any(|&b| b == book_id(1)));

    let ws_state = ws.state().clone();
    let evict_prog = BookProgression::try_new(0.62).unwrap();
    let flushed = flush_book_close_or_eviction_tail(
        ws.lsm_store_mut(), &ws_state, tel_header(70, book_id(1), 14_100, 14_100),
        TelemetryPayload::ProgressSample {
            locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 25 } },
            chapter_index: Some(2), progression: evict_prog, visible_start_offset: None,
            visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: true,
        },
        tel_header(71, book_id(1), 14_101, 14_101),
    ).unwrap();
    assert_eq!(flushed.len(), 2);
    assert!(matches!(&flushed[0].payload, TelemetryPayload::ProgressSample { is_closing_flush: true, .. }));
    assert!(matches!(&flushed[1].payload, TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionClose }));
    assert_eq!(open_book_instant_resume(ws.lsm_store(), book_id(1)).unwrap().unwrap().progression, evict_prog);
    assert!(cas.container_path(tok.content_hash()).exists());

    // 2) DeleteBook -> LibrarySchedulerActor forwards Deleted via ev_rx -> DB cleared while .book stays on disk!
    let del_notice = {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let out = submit_local_command(
            &mut tx, cas.registry(), &cfg, clock_in(1, 15_000), cmd_id(3),
            LibraryCommand::DeleteBook { book_id: book_id(1) },
        ).await.unwrap();
        tx.commit().await.unwrap();
        out.eviction_notice.expect("DeleteBook must emit eviction notice")
    };
    sched_h.trigger_eviction(del_notice).await.unwrap();
    let got_del = timeout(Duration::from_secs(2), ev_rx.recv()).await.unwrap().unwrap();
    assert_eq!(got_del.reason, BookEvictionReason::Deleted);
    assert!(got_del.book_ids.iter().any(|&b| b == book_id(1)));
    assert!(query_bookshelf_cards(ws.read_pool()).await.unwrap().is_empty());
    assert!(query_archived_books(ws.read_pool()).await.unwrap().is_empty());
    assert!(cas.container_path(tok.content_hash()).exists(), "Rule G-4(3): .book must survive archive + delete");

    sched_h.shutdown().await.unwrap();
    sched_task.abort();
    assert_eq!(ws.close_and_checkpoint().await.unwrap().busy, 0);
}

#[tokio::test]
async fn sync_engine_online_facade_submit_fanout_and_remote_server_delta_reading_eviction() {
    let tmp = TempDir::new().unwrap();
    let ws_root = tmp.path().join("workspaces");
    let (sid, uid, cfg) = (server_id(91), user_id(91), default_cfg());
    let cas = Arc::new(LocalCasStore::open_or_create(
        tmp.path().join("cas"),
        tmp.path().join("staging"),
        tmp.path().join("covers"),
    ).unwrap());
    let ws = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    let read_pool = ws.read_pool().clone();

    let raw = b"PK\x03\x04online-facade-and-remote-delta-eviction-epub-payload";
    let sz = FileSize::try_new(raw.len() as u64).unwrap();
    let full_len = sz.as_u64() + BOOK_CONTAINER_HEADER_LEN as u64;
    let tok = cas.import_payload_fsync(BookType::Epub, sz, &mut Cursor::new(raw)).unwrap();
    let hash = tok.content_hash();

    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    let pushed_cmds: Arc<Mutex<Vec<CommandId>>> = Arc::new(Mutex::new(Vec::new()));
    let (remote_delta_tx, remote_delta_rx) = mpsc::unbounded_channel::<CommandEnvelope>();
    let remote_delta_rx = Arc::new(tokio::sync::Mutex::new(remote_delta_rx));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sys_json = serde_json::to_string(&SystemInfoDto {
        server_id: sid,
        protocol_version: ProtocolVersion::CURRENT,
    }).unwrap();
    let ok_put_json = serde_json::to_string(&CasUploadResponseDto {
        file_hash: hash,
        book_type: BookType::Epub,
        payload_size: sz,
        page_count: PageCount::new(40),
    }).unwrap();

    let (spush, target_hex, rrx) = (Arc::clone(&pushed_cmds), hash.to_hex(), Arc::clone(&remote_delta_rx));
    let srv = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (sp, hex, sj, oj, rrx) = (
                Arc::clone(&spush),
                target_hex.clone(),
                sys_json.clone(),
                ok_put_json.clone(),
                Arc::clone(&rrx),
            );
            tokio::spawn(async move {
                let mut peek = [0u8; 512];
                let n = stream.peek(&mut peek).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&peek[..n]).to_ascii_lowercase();
                if head.contains("upgrade: websocket") || head.starts_with("get /sync/ws") {
                    let mut ws_s = accept_async(stream).await.unwrap();
                    let (mut seq, mut prev) = (1u64, shiro_crypto::compute_genesis_chain_hash(sid, uid));
                    let mut delta_rx = rrx.lock().await;
                    loop {
                        tokio::select! {
                            incoming = ws_s.next() => {
                                let Some(Ok(Message::Text(txt))) = incoming else { break; };
                                let frame: ClientWsFrame = serde_json::from_str(&txt).unwrap();
                                let reply = match frame {
                                    ClientWsFrame::Authenticate { .. } => Some(ServerWsFrame::AuthOk {
                                        server_id: sid, user_id: uid, server_now_ms: ts(now_ms),
                                    }),
                                    ClientWsFrame::Subscribe { .. } => Some(ServerWsFrame::CaughtUp {
                                        head_cursor: TimelineCursor::Genesis, server_now_ms: ts(now_ms),
                                    }),
                                    ClientWsFrame::Push { batch_id, envelopes } => {
                                        let results = envelopes.into_iter().map(|env: CommandEnvelope| {
                                            sp.lock().unwrap().push(env.command_id);
                                            let nz = NonZeroServerSeq::try_new(seq).unwrap();
                                            seq += 1;
                                            prev = shiro_crypto::compute_chain_step_bytes(
                                                prev, nz.to_be_bytes(), env.command_id, &env.canonical_bytes().unwrap(),
                                            );
                                            PushCommandAck::Accepted {
                                                command_id: env.command_id, server_seq: nz, chain_hash: prev, envelope: env,
                                            }
                                        }).collect();
                                        Some(ServerWsFrame::PushAck { batch_id, results, server_now_ms: ts(now_ms + 500) })
                                    }
                                    ClientWsFrame::Ping { .. } => Some(ServerWsFrame::Pong { server_now_ms: ts(now_ms + 500) }),
                                    _ => None,
                                };
                                if let Some(r) = reply {
                                    let _ = ws_s.send(Message::Text(serde_json::to_string(&r).unwrap().into())).await;
                                }
                            }
                            remote_env = delta_rx.recv() => {
                                let Some(env) = remote_env else { break; };
                                let nz = NonZeroServerSeq::try_new(seq).unwrap();
                                seq += 1;
                                prev = shiro_crypto::compute_chain_step_bytes(
                                    prev, nz.to_be_bytes(), env.command_id, &env.canonical_bytes().unwrap(),
                                );
                                let delta = ServerWsFrame::ServerDelta {
                                    server_seq: nz,
                                    event_id: env.command_id,
                                    chain_hash: prev,
                                    envelope: env,
                                    server_now_ms: ts(now_ms + 1_000),
                                };
                                let _ = ws_s.send(Message::Text(serde_json::to_string(&delta).unwrap().into())).await;
                            }
                        }
                    }
                } else {
                    let mut buf = vec![0u8; 4096];
                    let rn = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..rn]);
                    let line = req.lines().next().unwrap_or("");
                    let resp = if line.starts_with("GET /system/info") {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sj}",
                            sj.len()
                        )
                    } else if line.starts_with(&format!("HEAD /cas/blobs/{hex}")) {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {full_len}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\nConnection: close\r\n\r\n",
                            sz.as_u64()
                        )
                    } else if line.starts_with(&format!("PUT /cas/blobs/{hex}")) {
                        format!(
                            "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{oj}",
                            oj.len()
                        )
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
    let (sched, sched_h, _nrx) = LibrarySchedulerActor::spawn_channel(
        read_pool.clone(), cfg.clone(), ev_tx, NonZeroUsize::new(16).unwrap(), NonZeroUsize::new(16).unwrap(),
    );
    let sched_task = tokio::spawn(sched.run());
    let mut sub_books = sched_h.subscribe(RegionKind::Bookshelf).await.unwrap();
    let mut sub_groups = sched_h.subscribe(RegionKind::GroupTree).await.unwrap();

    let content = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(5)).unwrap(),
    }).unwrap();
    let (engine, sync_h) = SyncEngineActor::new(ws, Arc::clone(&cas), Some(content), sched_h.clone(), SyncEngineBootstrap {
        device_id: device_id(1), device_model: dev_model("OnlineFacadeClient"), platform: ClientPlatform::Linux,
        runtime_cfg: cfg, mailbox_capacity: NonZeroUsize::new(32).unwrap(),
    });
    let engine_task = tokio::spawn(engine.run());

    sync_h.update_bearer_token("jwt-facade".into()).await.unwrap();
    sync_h.trigger_sync_cycle().await.unwrap();
    let mut status_rx = sync_h.status_receiver();
    timeout(Duration::from_secs(3), async {
        while !matches!(*status_rx.borrow(), SyncConnectionSnapshot::OnlineFullDuplex { .. }) {
            if status_rx.changed().await.is_err() { break; }
        }
    }).await.unwrap();

    // 1) Online facade SyncEngineHandle::submit_local_command (CreateGroup + AddBook) -> CoalescedBatchDiff + auto Push!
    let (g1, b_read) = (group_id(91), book_id(91));
    let out_grp = sync_h.submit_local_command(
        cmd_id(301),
        LibraryCommand::CreateGroup { group_id: g1, name: gname("DissolveOnline"), parent_id: None },
    ).await.unwrap();
    assert_eq!(out_grp.committed_envelopes.len(), 1);
    assert_eq!(out_grp.committed_envelopes[0].command_id, cmd_id(301));
    assert!(matches!(
        timeout(Duration::from_secs(2), sub_groups.updates.recv()).await.unwrap().unwrap(),
        RegionFrame::CoalescedBatchDiff(_)
    ));

    let out_book = sync_h.submit_local_command(
        cmd_id(302),
        LibraryCommand::AddBook {
            book_id: b_read, file_hash: hash, book_type: BookType::Epub, file_size: sz,
            page_count: PageCount::new(40), title: title("OnlineReadingBook"), group_id: Some(g1),
        },
    ).await.unwrap();
    assert_eq!(out_book.committed_envelopes.len(), 1);
    let add_hlc = out_book.committed_envelopes[0].hlc;
    assert!(matches!(
        timeout(Duration::from_secs(2), sub_books.updates.recv()).await.unwrap().unwrap(),
        RegionFrame::CoalescedBatchDiff(_)
    ));

    timeout(Duration::from_secs(3), async {
        loop {
            let done = {
                let ids = pushed_cmds.lock().unwrap();
                ids.contains(&cmd_id(301)) && ids.contains(&cmd_id(302))
            };
            if done { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    // 2) Online facade SyncEngineHandle::submit_fanout_commands (Rule G-8(1) dissolve-group pre-evacuation fanout)
    //    -> CoalescedBatchDiff + automatic online Push of both commands!
    let out_fanout = sync_h.submit_fanout_commands(vec![
        (cmd_id(303), LibraryCommand::MoveBook { book_id: b_read, group_id: None }),
        (cmd_id(304), LibraryCommand::DeleteGroup { group_id: g1 }),
    ]).await.unwrap();
    assert_eq!(out_fanout.committed_envelopes.len(), 2);
    assert!(
        out_fanout.committed_envelopes[1].precondition_cmd_ids.contains(&cmd_id(303)),
        "dissolve-group DeleteGroup must mount same-tx fanout MoveBook as HardPrecondition"
    );
    assert!(matches!(
        timeout(Duration::from_secs(2), sub_groups.updates.recv()).await.unwrap().unwrap(),
        RegionFrame::CoalescedBatchDiff(_)
    ));
    timeout(Duration::from_secs(3), async {
        loop {
            let done = {
                let ids = pushed_cmds.lock().unwrap();
                ids.contains(&cmd_id(303)) && ids.contains(&cmd_id(304))
            };
            if done { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    // 3) Open reading session via SyncEngineHandle::on_book_opened; remote peer ServerDelta(ArchiveBook(true))
    //    MUST automatically fire BookEvictionHandler (EffectivelyArchived) without manual trigger_eviction!
    let initial_resume = sync_h.on_book_opened(b_read).await.unwrap();
    assert!(initial_resume.is_none());

    let remote_wall_1 = add_hlc.wall_ms() + 1_000;
    remote_delta_tx.send(CommandEnvelope {
        command_id: cmd_id(401),
        precondition_cmd_ids: vec![],
        occurred_at: ts(remote_wall_1 as i64),
        hlc: Hlc::new(remote_wall_1, 0, device_id(2)),
        command: LibraryCommand::ArchiveBook { book_id: b_read, archived: true },
    }).unwrap();

    let got_arch = timeout(Duration::from_secs(3), ev_rx.recv()).await.unwrap()
        .expect("inbound ServerDelta(ArchiveBook) must automatically emit BookEvictionNotice");
    assert_eq!(got_arch.reason, BookEvictionReason::EffectivelyArchived);
    assert!(got_arch.book_ids.iter().any(|&b| b == b_read));

    // Closing tail flush executes un-debounced via SyncEngineHandle::on_book_closed, and .book stays intact on disk!
    let arch_prog = BookProgression::try_new(0.77).unwrap();
    sync_h.on_book_closed(
        b_read,
        (
            tel_header(90, b_read, remote_wall_1 as i64 + 100, remote_wall_1 as u64 + 100),
            TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 30 } },
                chapter_index: Some(3), progression: arch_prog, visible_start_offset: None,
                visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: true,
            },
        ),
        tel_header(91, b_read, remote_wall_1 as i64 + 101, remote_wall_1 as u64 + 101),
    ).await.unwrap();
    assert!(cas.container_path(hash).exists(), "Rule G-4(3): local .book container must survive remote ArchiveBook");
    assert!(query_bookshelf_cards(&read_pool).await.unwrap().is_empty());
    assert_eq!(query_archived_books(&read_pool).await.unwrap().len(), 1);

    // 4) Unarchive via remote ServerDelta, reopen reading session (verifying 0.77 tail progress resumed),
    //    then receive remote peer ServerDelta(DeleteBook) -> automatic BookEvictionReason::Deleted + tail flush + .book kept!
    let remote_wall_2 = add_hlc.wall_ms() + 2_000;
    remote_delta_tx.send(CommandEnvelope {
        command_id: cmd_id(402),
        precondition_cmd_ids: vec![],
        occurred_at: ts(remote_wall_2 as i64),
        hlc: Hlc::new(remote_wall_2, 0, device_id(2)),
        command: LibraryCommand::ArchiveBook { book_id: b_read, archived: false },
    }).unwrap();
    timeout(Duration::from_secs(3), async {
        loop {
            if !query_bookshelf_cards(&read_pool).await.unwrap().is_empty() { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    let resumed = sync_h.on_book_opened(b_read).await.unwrap().expect("tail flush from archive eviction must persist in LSM");
    assert_eq!(resumed.progression, arch_prog);

    let remote_wall_3 = add_hlc.wall_ms() + 3_000;
    remote_delta_tx.send(CommandEnvelope {
        command_id: cmd_id(403),
        precondition_cmd_ids: vec![],
        occurred_at: ts(remote_wall_3 as i64),
        hlc: Hlc::new(remote_wall_3, 0, device_id(2)),
        command: LibraryCommand::DeleteBook { book_id: b_read },
    }).unwrap();

    let got_del = timeout(Duration::from_secs(3), ev_rx.recv()).await.unwrap()
        .expect("inbound ServerDelta(DeleteBook) must automatically emit BookEvictionNotice");
    assert_eq!(got_del.reason, BookEvictionReason::Deleted);
    assert!(got_del.book_ids.iter().any(|&b| b == b_read));

    let del_prog = BookProgression::try_new(0.85).unwrap();
    sync_h.on_book_closed(
        b_read,
        (
            tel_header(92, b_read, remote_wall_3 as i64 + 100, remote_wall_3 as u64 + 100),
            TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 34 } },
                chapter_index: Some(4), progression: del_prog, visible_start_offset: None,
                visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: true,
            },
        ),
        tel_header(93, b_read, remote_wall_3 as i64 + 101, remote_wall_3 as u64 + 101),
    ).await.unwrap();

    assert!(query_bookshelf_cards(&read_pool).await.unwrap().is_empty());
    assert!(query_archived_books(&read_pool).await.unwrap().is_empty());
    assert!(cas.container_path(hash).exists(), "Rule G-4(3): local .book container must survive remote DeleteBook");

    sync_h.shutdown().await.unwrap();
    let _ = sched_h.shutdown().await;
    let _ = engine_task.await;
    sched_task.abort();
    srv.abort();

    let reopened = WorkspaceHandle::open_bound(&ws_root, sid, uid, &driver_cfg()).await.unwrap();
    assert_eq!(
        open_book_instant_resume(reopened.lsm_store(), b_read).unwrap().unwrap().progression,
        del_prog,
        "tail flush on DeleteBook eviction must survive workspace reopen"
    );
    assert_eq!(reopened.close_and_checkpoint().await.unwrap().busy, 0);
}
