#![cfg(test)]

mod common;

use std::{io::{Cursor, Write}, sync::Arc, time::Duration};
use common::{
    TestServerHandle, batch_id, book_id, cmd_id, default_raw_cfg, dev_model, device_id, gname,
    group_id, hlc, query_id, record_id, seed_identity_user, session_id, test_server_config, title,
    ts, uname, user_id,
};
use flate2::{Compression, write::DeflateEncoder};
use futures_util::{SinkExt, StreamExt};
use shiro_book_container::{
    BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, compute_header_bound_hash,
};
use shiro_domain::{
    BookProgression, BookType, ChainHash, CommandId, ContentHash, FileSize, NavigationLocator,
    PageCount, PdfDestination,
};
use shiro_protocol::{
    AuthTokenPairDto, BookLatestPosition, CasUploadResponseDto, ClientPlatform, ClientWsFrame,
    CommandEnvelope, HEADER_SHIRO_BOOK_TYPE, HEADER_SHIRO_PAYLOAD_SIZE, HistoricalCasManifestEntry,
    Hlc, InteractionEventKind, LibraryCommand, LocalSeq, LocationFixTrigger, LoginRequestDto,
    MonotonicMillis, PushCommandAck, ROUTE_AUTH_LOGIN, ROUTE_SYSTEM_INFO, ReaderRenderMode,
    ServerSeq, ServerWsFrame, SnapshotChunkPayload, SystemInfoDto, TelemetryCommonHeader,
    TelemetryPayload, TelemetryRecord, TelemetryStreamKind, TimelineCursor, Tombstone,
    TzOffsetMinutes,
};
use tempfile::TempDir;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message};

type WsStream = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 { crc = if (crc & 1) != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 }; }
    }
    !crc
}

fn minimal_epub_container() -> (ContentHash, FileSize, Vec<u8>) {
    let cxml = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let opf = br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>E2E Book</dc:title></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#;
    let chap = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>E2E</p></body></html>"#;
    let entries: &[(&str, &[u8], bool)] = &[
        ("mimetype", b"application/epub+zip", false),
        ("META-INF/container.xml", cxml, true),
        ("OEBPS/content.opf", opf, true),
        ("OEBPS/c1.xhtml", chap, true),
    ];
    let (mut zip, mut cd) = (Vec::new(), Vec::new());
    for &(name, raw, deflate) in entries {
        let off = zip.len() as u32;
        let crc = crc32_ieee(raw);
        let (method, data): (u16, Vec<u8>) = if deflate {
            let mut e = DeflateEncoder::new(Vec::new(), Compression::fast());
            e.write_all(raw).unwrap();
            (8, e.finish().unwrap())
        } else { (0, raw.to_vec()) };
        let nb = name.as_bytes();
        zip.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&method.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(nb);
        zip.extend_from_slice(&data);

        cd.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&method.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        cd.extend_from_slice(&[0u8; 12]);
        cd.extend_from_slice(&off.to_le_bytes());
        cd.extend_from_slice(nb);
    }
    let (cd_off, cd_len) = (zip.len() as u32, cd.len() as u32);
    zip.extend_from_slice(&cd);
    zip.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    zip.extend_from_slice(&0u32.to_le_bytes());
    zip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    zip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    zip.extend_from_slice(&cd_len.to_le_bytes());
    zip.extend_from_slice(&cd_off.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());

    let sz = FileSize::try_new(zip.len() as u64).unwrap();
    let mut cur = Cursor::new(&zip);
    let hash = compute_header_bound_hash(BookType::Epub, sz, &mut cur).unwrap();
    let mut full = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + zip.len());
    full.push(BOOK_CONTAINER_VERSION_V1);
    full.push(BookType::Epub.to_container_byte());
    full.extend_from_slice(hash.as_bytes());
    full.extend_from_slice(&sz.as_u64().to_be_bytes());
    full.extend_from_slice(&zip);
    (hash, sz, full)
}

async fn send_ws(ws: &mut WsStream, f: &ClientWsFrame) {
    ws.send(Message::Text(serde_json::to_string(f).unwrap().into())).await.unwrap();
}

async fn recv_ws(ws: &mut WsStream) -> ServerWsFrame {
    loop {
        match timeout(Duration::from_secs(3), ws.next()).await.unwrap().unwrap().unwrap() {
            Message::Text(txt) => return serde_json::from_str(&txt).unwrap(),
            _ => continue,
        }
    }
}

struct PathBCapture {
    event_id_k: CommandId,
    chain_hash_k: ChainHash,
    max_hlc_k: Hlc,
    historical_cas_manifests: Vec<HistoricalCasManifestEntry>,
    groups: Vec<shiro_domain::GroupId>,
    books: Vec<shiro_domain::BookId>,
    tombstones: Vec<Tombstone>,
}

async fn collect_strict_path_b_catchup(
    ws: &mut WsStream,
    expected_seq: u64,
    expected_event_id: CommandId,
    expected_chain_hash: ChainHash,
    expected_max_hlc: Hlc,
) -> PathBCapture {
    // Frame 1 MUST be SnapshotBegin(checkpoint_seq == expected_seq) with exact K watermark anchors.
    let (begin_event_id_k, begin_chain_hash_k, begin_max_hlc_k, historical_cas_manifests) = match recv_ws(ws).await {
        ServerWsFrame::SnapshotBegin {
            checkpoint_seq,
            event_id_k,
            chain_hash_k,
            max_hlc_k,
            reconciled_commands,
            historical_cas_manifests,
            server_now_ms,
        } => {
            assert_eq!(checkpoint_seq.get(), expected_seq, "Path B SnapshotBegin checkpoint_seq mismatch");
            assert_eq!(event_id_k, expected_event_id, "Path B SnapshotBegin event_id_k mismatch");
            assert_eq!(chain_hash_k, expected_chain_hash, "Path B SnapshotBegin chain_hash_k mismatch");
            assert_eq!(max_hlc_k, expected_max_hlc, "Path B SnapshotBegin max_hlc_k mismatch");
            assert!(reconciled_commands.is_empty(), "genesis subscribe with empty ever_sent must have empty reconciled_commands");
            assert!(server_now_ms.as_millis() > 1_000_000_000_000, "SnapshotBegin server_now_ms must be valid epoch ms");
            (event_id_k, chain_hash_k, max_hlc_k, historical_cas_manifests)
        }
        other => panic!("expected Path B SnapshotBegin(seq={expected_seq}) first, got {other:?}"),
    };

    // Middle frames MUST be ordered SnapshotChunk(0, 1, ...) terminated by SnapshotEnd(expected_seq).
    let (mut groups, mut books, mut tombstones) = (Vec::new(), Vec::new(), Vec::new());
    let mut expected_chunk_idx = 0u32;
    let mut saw_end = false;
    loop {
        match recv_ws(ws).await {
            ServerWsFrame::SnapshotChunk { chunk_index, payload } => {
                assert!(!saw_end, "SnapshotChunk must precede SnapshotEnd");
                assert_eq!(chunk_index.as_u32(), expected_chunk_idx, "SnapshotChunk index must be contiguous");
                expected_chunk_idx += 1;
                match payload {
                    SnapshotChunkPayload::Groups(xs) => groups.extend(xs.into_iter().map(|g| g.id)),
                    SnapshotChunkPayload::Books(xs) => books.extend(xs.into_iter().map(|b| b.id)),
                    SnapshotChunkPayload::Tombstones(xs) => tombstones.extend(xs),
                    _ => {}
                }
            }
            ServerWsFrame::SnapshotEnd {
                checkpoint_seq,
                event_id_k,
                chain_hash_k,
            } => {
                assert!(!saw_end, "SnapshotEnd must arrive exactly once");
                assert_eq!(checkpoint_seq.get(), expected_seq, "SnapshotEnd checkpoint_seq mismatch");
                assert_eq!(event_id_k, begin_event_id_k, "SnapshotEnd event_id_k must match SnapshotBegin");
                assert_eq!(chain_hash_k, begin_chain_hash_k, "SnapshotEnd chain_hash_k must match SnapshotBegin");
                assert_eq!(event_id_k, expected_event_id, "SnapshotEnd event_id_k mismatch");
                assert_eq!(chain_hash_k, expected_chain_hash, "SnapshotEnd chain_hash_k mismatch");
                saw_end = true;
            }
            ServerWsFrame::CaughtUp {
                head_cursor: TimelineCursor::At { server_seq, event_id, chain_hash },
                server_now_ms,
            } => {
                assert!(saw_end, "CaughtUp must arrive AFTER SnapshotEnd");
                assert_eq!(server_seq.get(), expected_seq);
                assert_eq!(event_id, expected_event_id);
                assert_eq!(chain_hash, expected_chain_hash);
                assert!(server_now_ms.as_millis() > 1_000_000_000_000);
                break;
            }
            other => panic!("unexpected Path B catch-up frame: {other:?}"),
        }
    }
    PathBCapture {
        event_id_k: begin_event_id_k,
        chain_hash_k: begin_chain_hash_k,
        max_hlc_k: begin_max_hlc_k,
        historical_cas_manifests,
        groups,
        books,
        tombstones,
    }
}

async fn assert_head_triple_ok(http: &reqwest::Client, blob_url: &str, jwt: &str, epub_sz: FileSize) {
    let head_r = http.head(blob_url).bearer_auth(jwt).send().await.unwrap();
    assert_eq!(head_r.status(), reqwest::StatusCode::OK);
    let head_cl: u64 = head_r.headers().get(reqwest::header::CONTENT_LENGTH).unwrap().to_str().unwrap().parse().unwrap();
    assert_eq!(head_cl, epub_sz.as_u64() + BOOK_CONTAINER_HEADER_LEN as u64);
    assert_eq!(head_r.headers().get(HEADER_SHIRO_BOOK_TYPE).unwrap().to_str().unwrap(), "EPUB");
    assert_eq!(head_r.headers().get(HEADER_SHIRO_PAYLOAD_SIZE).unwrap().to_str().unwrap(), epub_sz.as_u64().to_string());
}

#[tokio::test]
async fn e2e_server_multi_device_all_four_workflows_and_restart_durability() {
    let tmp = TempDir::new().unwrap();
    let cfg = test_server_config(tmp.path().to_path_buf(), default_raw_cfg());
    let uid = user_id(1);
    seed_identity_user(&cfg, uid, "e2e_user", "ShiroE2E!Pass").await;

    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;
    let http = reqwest::Client::new();

    // 1) SystemInfo + Two-Device Argon2id Login (Device A = Linux Desktop, Device B = Android).
    let info: SystemInfoDto = http.get(format!("{}{ROUTE_SYSTEM_INFO}", srv.base_url)).send().await.unwrap().json().await.unwrap();
    assert_eq!(info.server_id, srv.server_id);
    let auth_a: AuthTokenPairDto = http.post(format!("{}{ROUTE_AUTH_LOGIN}", srv.base_url)).json(&LoginRequestDto {
        username: uname("e2e_user"), password: "ShiroE2E!Pass".into(),
        device_id: device_id(1), device_model: dev_model("Desktop"), platform: ClientPlatform::Linux,
    }).send().await.unwrap().json().await.unwrap();
    let auth_b: AuthTokenPairDto = http.post(format!("{}{ROUTE_AUTH_LOGIN}", srv.base_url)).json(&LoginRequestDto {
        username: uname("e2e_user"), password: "ShiroE2E!Pass".into(),
        device_id: device_id(2), device_model: dev_model("Pixel 9"), platform: ClientPlatform::Android,
    }).send().await.unwrap().json().await.unwrap();

    // 2) §1.2.3 Content Plane: Device A PUTs EPUB; Device B HEAD instant-dedups & GET downloads container!
    let (epub_h, epub_sz, epub_body) = minimal_epub_container();
    let blob_url = format!("{}/cas/blobs/{}", srv.base_url, epub_h.to_hex());
    let put_r = http.put(&blob_url).bearer_auth(&auth_a.access_token).body(epub_body.clone()).send().await.unwrap();
    assert_eq!(put_r.status(), reqwest::StatusCode::CREATED);
    let up_dto: CasUploadResponseDto = put_r.json().await.unwrap();
    assert_eq!((up_dto.file_hash, up_dto.book_type, up_dto.payload_size), (epub_h, BookType::Epub, epub_sz));

    assert_head_triple_ok(&http, &blob_url, &auth_b.access_token, epub_sz).await;
    let get_bytes = http.get(&blob_url).bearer_auth(&auth_b.access_token).send().await.unwrap().bytes().await.unwrap();
    assert_eq!(get_bytes.as_ref(), epub_body.as_slice());

    // 3) §1.2.1 + §1.2.2 Control Plane: Device A pushes CreateGroup + AddBook; Device B receives strict Path B snapshot!
    let (mut ws_a, _) = connect_async(&srv.ws_url).await.unwrap();
    send_ws(&mut ws_a, &ClientWsFrame::Authenticate {
        access_token: auth_a.access_token.clone(), device_id: device_id(1),
        device_model: dev_model("Desktop"), platform: ClientPlatform::Linux,
    }).await;
    assert!(matches!(recv_ws(&mut ws_a).await, ServerWsFrame::AuthOk { .. }));
    send_ws(&mut ws_a, &ClientWsFrame::Subscribe {
        server_id: srv.server_id, after_seq: ServerSeq::ZERO,
        after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![],
    }).await;
    assert!(matches!(recv_ws(&mut ws_a).await, ServerWsFrame::CaughtUp { .. }));

    let env1 = CommandEnvelope {
        command_id: cmd_id(1), precondition_cmd_ids: vec![], occurred_at: ts(1_700_000_001_000), hlc: hlc(1_700_000_001_000, 0, 1),
        command: LibraryCommand::CreateGroup { group_id: group_id(1), name: gname("Library"), parent_id: None },
    };
    let env2_hlc = hlc(1_700_000_002_000, 0, 1);
    let env2 = CommandEnvelope {
        command_id: cmd_id(2), precondition_cmd_ids: vec![cmd_id(1)], occurred_at: ts(1_700_000_002_000), hlc: env2_hlc,
        command: LibraryCommand::AddBook {
            book_id: book_id(1), file_hash: epub_h, book_type: BookType::Epub, file_size: epub_sz,
            page_count: PageCount::new(10), title: title("E2E Book"), group_id: Some(group_id(1)),
        },
    };
    send_ws(&mut ws_a, &ClientWsFrame::Push { batch_id: batch_id(1), envelopes: vec![env1, env2] }).await;
    let (seq2, cid2, chain2) = match recv_ws(&mut ws_a).await {
        ServerWsFrame::PushAck { results, .. } => {
            assert_eq!(results.len(), 2);
            assert!(matches!(
                &results[0],
                PushCommandAck::Accepted { server_seq, command_id, .. }
                if server_seq.get() == 1 && *command_id == cmd_id(1)
            ));
            match &results[1] {
                PushCommandAck::Accepted { server_seq, command_id, chain_hash, .. } => {
                    assert_eq!(server_seq.get(), 2);
                    assert_eq!(*command_id, cmd_id(2));
                    (*server_seq, *command_id, *chain_hash)
                }
                other => panic!("expected Accepted seq 2, got {other:?}"),
            }
        }
        other => panic!("expected PushAck, got {other:?}"),
    };

    // Device B subscribes from genesis (after_seq == 0, K == 2) -> MUST stream SnapshotBegin -> SnapshotChunk* -> SnapshotEnd -> CaughtUp!
    let (mut ws_b, _) = connect_async(&srv.ws_url).await.unwrap();
    send_ws(&mut ws_b, &ClientWsFrame::Authenticate {
        access_token: auth_b.access_token.clone(), device_id: device_id(2),
        device_model: dev_model("Pixel 9"), platform: ClientPlatform::Android,
    }).await;
    assert!(matches!(recv_ws(&mut ws_b).await, ServerWsFrame::AuthOk { .. }));
    send_ws(&mut ws_b, &ClientWsFrame::Subscribe {
        server_id: srv.server_id, after_seq: ServerSeq::ZERO,
        after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![],
    }).await;
    let cap_b = collect_strict_path_b_catchup(&mut ws_b, seq2.get(), cid2, chain2, env2_hlc).await;
    assert_eq!((cap_b.event_id_k, cap_b.chain_hash_k, cap_b.max_hlc_k), (cid2, chain2, env2_hlc));
    assert_eq!(cap_b.groups, vec![group_id(1)], "Path B snapshot chunks must carry Group(1)");
    assert_eq!(cap_b.books, vec![book_id(1)], "Path B snapshot chunks must carry Book(1)");
    assert!(cap_b.historical_cas_manifests.is_empty());

    let env3 = CommandEnvelope {
        command_id: cmd_id(3), precondition_cmd_ids: vec![], occurred_at: ts(1_700_000_003_000), hlc: hlc(1_700_000_003_000, 0, 2),
        command: LibraryCommand::SetBookTitle { book_id: book_id(1), title: title("Converged E2E Title") },
    };
    send_ws(&mut ws_b, &ClientWsFrame::Push { batch_id: batch_id(2), envelopes: vec![env3] }).await;
    let cursor3 = match recv_ws(&mut ws_b).await {
        ServerWsFrame::PushAck { results, .. } => match &results[0] {
            PushCommandAck::Accepted { server_seq, command_id, chain_hash, .. } => (*server_seq, *command_id, *chain_hash),
            other => panic!("expected Accepted seq 3, got {other:?}"),
        },
        other => panic!("expected PushAck, got {other:?}"),
    };
    // Device A receives live ServerDelta(seq = 3)!
    match recv_ws(&mut ws_a).await {
        ServerWsFrame::ServerDelta { server_seq, event_id, chain_hash, .. } => {
            assert_eq!((server_seq, event_id, chain_hash), (cursor3.0, cursor3.1, cursor3.2));
        }
        other => panic!("expected live ServerDelta on Device A, got {other:?}"),
    }

    // 4) §1.2.4 Telemetry: Device B uploads 4-stream ReadingPulse -> Device A queries cross-device progress!
    let loc = NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 6 } };
    let prog = BookProgression::try_new(0.65).unwrap();
    let thdr = |r: u128, mono: u64| TelemetryCommonHeader {
        record_id: record_id(r), user_id: uid, device_id: device_id(2), session_id: session_id(2),
        book_id: book_id(1), wall_time_ms: ts(1_700_000_010_000),
        tz_offset_min: TzOffsetMinutes::try_new(0).unwrap(), monotonic_ms: MonotonicMillis::new(mono),
    };
    send_ws(&mut ws_b, &ClientWsFrame::ReadingPulse {
        client_wall_ms: ts(1_700_000_010_000),
        latest_positions: vec![BookLatestPosition { book_id: book_id(1), updated_at: ts(1_700_000_010_000), locator: loc.clone(), progression: prog }],
        telemetry_batch: vec![
            TelemetryRecord { local_seq: LocalSeq::new(1), header: thdr(1, 100), payload: TelemetryPayload::ProgressSample { locator: loc, chapter_index: Some(1), progression: prog, visible_start_offset: None, visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush: false } },
            TelemetryRecord { local_seq: LocalSeq::new(1), header: thdr(2, 200), payload: TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionOpen } },
            TelemetryRecord { local_seq: LocalSeq::new(1), header: thdr(3, 300), payload: TelemetryPayload::SensorWindow { window_duration_ms: 4000, accel_mean_mps2: [0.0, 0.0, 9.8], accel_variance_mps2: [0.0, 0.0, 0.0], step_cadence_spm: None, gravity_tilt_deg: [0.0, 0.0], ambient_lux: None, screen_orientation_deg: 0, screen_brightness_norm: None, battery_level_pct: Some(80), battery_charging: Some(false) } },
            TelemetryRecord { local_seq: LocalSeq::new(1), header: thdr(4, 400), payload: TelemetryPayload::LocationFix { latitude_deg: 35.0, longitude_deg: 139.0, accuracy_m: 10.0, altitude_m: None, trigger: LocationFixTrigger::SessionStart } },
        ],
    }).await;
    match recv_ws(&mut ws_b).await {
        ServerWsFrame::ReadingPulseAck { acked_cursors, .. } => {
            assert!(TelemetryStreamKind::ALL.iter().all(|k| acked_cursors.contains(&(*k, LocalSeq::new(1)))));
        }
        other => panic!("expected 4-stream ReadingPulseAck, got {other:?}"),
    }

    send_ws(&mut ws_a, &ClientWsFrame::QueryBookProgressList { query_id: query_id(1), book_id: book_id(1) }).await;
    match recv_ws(&mut ws_a).await {
        ServerWsFrame::BookProgressListReply { device_positions, .. } => {
            assert!(device_positions.iter().any(|d| d.device_id == device_id(2) && d.progression == prog));
        }
        other => panic!("expected BookProgressListReply, got {other:?}"),
    }

    // 5) Server restart durability: reconnect Device A at cursor3 -> CaughtUp(seq=3) + verify progress (0.65) & CAS HEAD 200 OK!
    drop((ws_a, ws_b));
    srv.shutdown().await;
    let srv2 = TestServerHandle::spawn(cfg).await;
    let (mut ws_re, _) = connect_async(&srv2.ws_url).await.unwrap();
    send_ws(&mut ws_re, &ClientWsFrame::Authenticate {
        access_token: auth_a.access_token.clone(), device_id: device_id(1),
        device_model: dev_model("Desktop"), platform: ClientPlatform::Linux,
    }).await;
    assert!(matches!(recv_ws(&mut ws_re).await, ServerWsFrame::AuthOk { .. }));
    send_ws(&mut ws_re, &ClientWsFrame::Subscribe {
        server_id: srv2.server_id, after_seq: cursor3.0.as_server_seq(),
        after_event_id: Some(cursor3.1), after_chain_hash: Some(cursor3.2), ever_sent_cmd_ids: vec![],
    }).await;
    assert!(matches!(
        recv_ws(&mut ws_re).await,
        ServerWsFrame::CaughtUp { head_cursor: TimelineCursor::At { server_seq, .. }, .. } if server_seq == cursor3.0
    ));

    // Actually query persisted cross-device progress (0.65) AND CAS HEAD triple headers after restart!
    send_ws(&mut ws_re, &ClientWsFrame::QueryBookProgressList { query_id: query_id(2), book_id: book_id(1) }).await;
    match recv_ws(&mut ws_re).await {
        ServerWsFrame::BookProgressListReply { query_id: qid, book_id: rbid, device_positions } => {
            assert_eq!((qid, rbid), (query_id(2), book_id(1)));
            assert!(
                device_positions.iter().any(|d| d.device_id == device_id(2) && d.progression == prog),
                "restarted server MUST preserve 0.65 cross-device progress"
            );
        }
        other => panic!("expected post-restart BookProgressListReply, got {other:?}"),
    }
    let blob_url2 = format!("{}/cas/blobs/{}", srv2.base_url, epub_h.to_hex());
    assert_head_triple_ok(&http, &blob_url2, &auth_a.access_token, epub_sz).await;

    // 6) Rule G-4(2)-(3): DeleteBook preserves physical .book file, HEAD 200 OK, and Device C Path B historical_cas_manifests!
    let env4_hlc = hlc(1_700_000_020_000, 0, 1);
    let env4 = CommandEnvelope {
        command_id: cmd_id(4), precondition_cmd_ids: vec![], occurred_at: ts(1_700_000_020_000), hlc: env4_hlc,
        command: LibraryCommand::DeleteBook { book_id: book_id(1) },
    };
    send_ws(&mut ws_re, &ClientWsFrame::Push { batch_id: batch_id(3), envelopes: vec![env4] }).await;
    let (seq4, cid4, chain4) = match recv_ws(&mut ws_re).await {
        ServerWsFrame::PushAck { results, .. } => match results.as_slice() {
            [PushCommandAck::Accepted { server_seq, command_id, chain_hash, .. }] => {
                assert_eq!(server_seq.get(), 4);
                assert_eq!(*command_id, cmd_id(4));
                (*server_seq, *command_id, *chain_hash)
            }
            other => panic!("expected DeleteBook PushAck(seq=4), got {other:?}"),
        },
        other => panic!("expected DeleteBook PushAck(seq=4), got {other:?}"),
    };

    assert!(srv2.state.cas_store.container_path(epub_h).exists(), "Rule G-4(3): DeleteBook MUST NEVER physically delete .book");
    assert_head_triple_ok(&http, &blob_url2, &auth_a.access_token, epub_sz).await;

    // 3rd new device (Device C) connects from genesis -> Path B SnapshotBegin MUST carry deleted book in historical_cas_manifests!
    let auth_c: AuthTokenPairDto = http.post(format!("{}{ROUTE_AUTH_LOGIN}", srv2.base_url)).json(&LoginRequestDto {
        username: uname("e2e_user"), password: "ShiroE2E!Pass".into(),
        device_id: device_id(3), device_model: dev_model("Tablet"), platform: ClientPlatform::Android,
    }).send().await.unwrap().json().await.unwrap();
    let (mut ws_c, _) = connect_async(&srv2.ws_url).await.unwrap();
    send_ws(&mut ws_c, &ClientWsFrame::Authenticate {
        access_token: auth_c.access_token, device_id: device_id(3),
        device_model: dev_model("Tablet"), platform: ClientPlatform::Android,
    }).await;
    assert!(matches!(recv_ws(&mut ws_c).await, ServerWsFrame::AuthOk { .. }));
    send_ws(&mut ws_c, &ClientWsFrame::Subscribe {
        server_id: srv2.server_id, after_seq: ServerSeq::ZERO,
        after_event_id: None, after_chain_hash: None, ever_sent_cmd_ids: vec![],
    }).await;
    let cap_c = collect_strict_path_b_catchup(&mut ws_c, seq4.get(), cid4, chain4, env4_hlc).await;
    assert_eq!((cap_c.event_id_k, cap_c.chain_hash_k, cap_c.max_hlc_k), (cid4, chain4, env4_hlc));
    assert!(cap_c.books.is_empty(), "deleted book must not appear in live Books chunk");
    assert!(cap_c.tombstones.iter().any(|t| matches!(t, Tombstone::Book { book_id: bid, .. } if *bid == book_id(1))));
    assert_eq!(
        cap_c.historical_cas_manifests,
        vec![HistoricalCasManifestEntry {
            book_id: book_id(1),
            file_hash: epub_h,
            book_type: BookType::Epub,
            file_size: epub_sz,
        }],
        "Device C Path B SnapshotBegin must carry deleted book in historical_cas_manifests"
    );

    drop((ws_re, ws_c));
    srv2.shutdown().await;
}
