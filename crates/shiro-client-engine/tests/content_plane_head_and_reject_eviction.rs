#![cfg(test)]

mod common;

use std::{
    io::Cursor,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};
use common::{
    add_book_cmd, book_id, bookmark_id, cmd_id, default_cfg, driver_cfg, epub_bm_loc, gname,
    group_id, hlc, make_outbox_meta, title, ts,
};
use shiro_book_container::BOOK_CONTAINER_HEADER_LEN;
use shiro_client_engine::{
    CasHeadProbeOutcome, CasUploadOutcome, ContentPlaneClient, ContentPlaneLimits, FlatCausalDag,
    LocalCasStore, OutboxEdge, PersistedConflictInboxEntry, WorkspaceHandle,
    db::query_conflict_inbox,
};
use shiro_domain::{BookType, FileSize, NonEmptyVec, PageCount};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    CasUploadResponseDto, DepKind, HEADER_SHIRO_BOOK_TYPE, HEADER_SHIRO_PAYLOAD_SIZE,
    HttpErrorResponseDto, LibraryCommand, NonZeroDuration, OutboxStatus,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[derive(Debug, Clone)]
struct CapturedHttpReq {
    request_line: String,
    headers_lower: String,
    body: Vec<u8>,
}

fn try_decode_chunked(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    loop {
        let crlf = data[i..].windows(2).position(|w| w == b"\r\n")?;
        let size_hex = std::str::from_utf8(&data[i..i + crlf]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        i += crlf + 2;
        if size == 0 {
            return (data.len() >= i + 2).then_some(out);
        }
        if data.len() < i + size + 2 {
            return None;
        }
        out.extend_from_slice(&data[i..i + size]);
        i += size + 2;
    }
}

async fn read_full_http_request(stream: &mut TcpStream) -> CapturedHttpReq {
    let (mut buf, mut chunk) = (Vec::with_capacity(4096), [0u8; 4096]);
    let (mut hdr_end, mut content_len, mut is_chunked) = (None, None, false);
    loop {
        if let Some(end) = hdr_end {
            if let Some(cl) = content_len {
                if buf.len() >= end + cl {
                    let hdr = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let line = hdr.lines().next().unwrap_or("").to_owned();
                    return CapturedHttpReq { request_line: line, headers_lower: hdr.to_ascii_lowercase(), body: buf[end..end + cl].to_vec() };
                }
            } else if is_chunked {
                if let Some(decoded) = try_decode_chunked(&buf[end..]) {
                    let hdr = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let line = hdr.lines().next().unwrap_or("").to_owned();
                    return CapturedHttpReq { request_line: line, headers_lower: hdr.to_ascii_lowercase(), body: decoded };
                }
            } else {
                let hdr = String::from_utf8_lossy(&buf[..end]).into_owned();
                let line = hdr.lines().next().unwrap_or("").to_owned();
                return CapturedHttpReq { request_line: line, headers_lower: hdr.to_ascii_lowercase(), body: buf[end..].to_vec() };
            }
        }
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 { break; }
        buf.extend_from_slice(&chunk[..n]);
        if hdr_end.is_none() && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let end = pos + 4;
            hdr_end = Some(end);
            let hdr_str = String::from_utf8_lossy(&buf[..pos]);
            for line in hdr_str.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse::<usize>().ok();
                    } else if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
                        is_chunked = true;
                    } else if k.eq_ignore_ascii_case("expect") && v.to_ascii_lowercase().contains("100-continue") {
                        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await;
                    }
                }
            }
        }
    }
    let end = hdr_end.unwrap_or(buf.len());
    let hdr = String::from_utf8_lossy(&buf[..end]).into_owned();
    let line = hdr.lines().next().unwrap_or("").to_owned();
    CapturedHttpReq { request_line: line, headers_lower: hdr.to_ascii_lowercase(), body: buf[end..].to_vec() }
}

async fn spawn_http_stub(
    status_line: &'static str,
    extra_headers: String,
    body: String,
    captured: Arc<Mutex<Vec<CapturedHttpReq>>>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let req = read_full_http_request(&mut sock).await;
            captured.lock().unwrap().push(req);
            let resp = format!("HTTP/1.1 {status_line}\r\n{extra_headers}Connection: close\r\n\r\n{body}");
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    format!("http://{addr}")
}

fn test_limits() -> ContentPlaneLimits {
    ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(5)).unwrap(),
    }
}

#[tokio::test]
async fn head_instant_dedup_verifies_all_three_headers_independently_and_rejects_missing_headers() {
    let tmp = TempDir::new().unwrap();
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());
    let raw = b"PK\x03\x04head-dedup-instant-upload-bytes";
    let sz = FileSize::try_new(raw.len() as u64).unwrap();
    let mut cur = Cursor::new(raw);
    let tok = cas.import_payload_fsync(BookType::Epub, sz, &mut cur).unwrap();
    let full_len = sz.as_u64() + BOOK_CONTAINER_HEADER_LEN as u64;
    let captured = Arc::new(Mutex::new(Vec::new()));

    // 1) Valid RFC 9110 triple headers -> InstantHit, Authorization sent, zero PUT requests.
    let ok_hdrs = format!("Content-Length: {full_len}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\n", sz.as_u64());
    let c_ok = ContentPlaneClient::new(spawn_http_stub("200 OK", ok_hdrs, String::new(), Arc::clone(&captured)).await, Arc::clone(&cas), test_limits()).unwrap();
    let hit = c_ok.probe_cas_head("tok", tok.content_hash(), BookType::Epub, sz).await.unwrap();
    match hit {
        CasHeadProbeOutcome::InstantHit(meta) => {
            assert_eq!((meta.content_length, meta.book_type, meta.payload_size), (full_len, BookType::Epub, sz));
        }
        other => panic!("expected InstantHit, got {other:?}"),
    }
    {
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].request_line.starts_with(&format!("HEAD /cas/blobs/{}", tok.content_hash().to_hex())));
        assert!(reqs[0].headers_lower.contains("authorization: bearer tok"));
        assert!(!reqs.iter().any(|r| r.request_line.starts_with("PUT ")));
    }

    // 2a) Content-Length mismatch only (missing +42B) -> MetadataMismatch.
    let bad_cl = format!("Content-Length: {}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\n", sz.as_u64(), sz.as_u64());
    let c_cl = ContentPlaneClient::new(spawn_http_stub("200 OK", bad_cl, String::new(), Arc::clone(&captured)).await, Arc::clone(&cas), test_limits()).unwrap();
    assert!(matches!(c_cl.probe_cas_head("tok", tok.content_hash(), BookType::Epub, sz).await.unwrap(), CasHeadProbeOutcome::MetadataMismatch(_)));

    // 2b) X-Shiro-Book-Type mismatch only (Content-Length == sz+42 & Payload-Size == sz) -> MetadataMismatch!
    let bad_bt = format!("Content-Length: {full_len}\r\n{HEADER_SHIRO_BOOK_TYPE}: PDF\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\n", sz.as_u64());
    let c_bt = ContentPlaneClient::new(spawn_http_stub("200 OK", bad_bt, String::new(), Arc::clone(&captured)).await, Arc::clone(&cas), test_limits()).unwrap();
    match c_bt.probe_cas_head("tok", tok.content_hash(), BookType::Epub, sz).await.unwrap() {
        CasHeadProbeOutcome::MetadataMismatch(m) => assert_eq!((m.content_length, m.book_type, m.payload_size), (full_len, BookType::Pdf, sz)),
        other => panic!("expected MetadataMismatch on book_type mismatch, got {other:?}"),
    }

    // 2c) X-Shiro-Payload-Size mismatch only (Content-Length == sz+42 & Book-Type == EPUB) -> MetadataMismatch!
    let wrong_sz = FileSize::try_new(sz.as_u64() - 1).unwrap();
    let bad_psz = format!("Content-Length: {full_len}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\n", wrong_sz.as_u64());
    let c_psz = ContentPlaneClient::new(spawn_http_stub("200 OK", bad_psz, String::new(), Arc::clone(&captured)).await, Arc::clone(&cas), test_limits()).unwrap();
    match c_psz.probe_cas_head("tok", tok.content_hash(), BookType::Epub, sz).await.unwrap() {
        CasHeadProbeOutcome::MetadataMismatch(m) => assert_eq!((m.content_length, m.book_type, m.payload_size), (full_len, BookType::Epub, wrong_sz)),
        other => panic!("expected MetadataMismatch on payload_size mismatch, got {other:?}"),
    }

    // 2d) Missing mandatory X-Shiro-Book-Type or X-Shiro-Payload-Size header on 200 OK -> hard Err!
    let miss_bt = format!("Content-Length: {full_len}\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\n", sz.as_u64());
    let c_mbt = ContentPlaneClient::new(spawn_http_stub("200 OK", miss_bt, String::new(), Arc::clone(&captured)).await, Arc::clone(&cas), test_limits()).unwrap();
    assert!(c_mbt.probe_cas_head("tok", tok.content_hash(), BookType::Epub, sz).await.is_err());

    let miss_psz = format!("Content-Length: {full_len}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n");
    let c_mpsz = ContentPlaneClient::new(spawn_http_stub("200 OK", miss_psz, String::new(), Arc::clone(&captured)).await, Arc::clone(&cas), test_limits()).unwrap();
    assert!(c_mpsz.probe_cas_head("tok", tok.content_hash(), BookType::Epub, sz).await.is_err());

    // 3) 404 Not Found -> NotFound.
    let c404 = ContentPlaneClient::new(spawn_http_stub("404 Not Found", "Content-Length: 0\r\n".to_owned(), String::new(), captured).await, cas, test_limits()).unwrap();
    assert_eq!(c404.probe_cas_head("tok", tok.content_hash(), BookType::Epub, sz).await.unwrap(), CasHeadProbeOutcome::NotFound);
}

#[tokio::test]
async fn put_accepted_201_200_and_reject_403_422_verify_auth_full_container_body_and_dag_eviction() {
    let tmp = TempDir::new().unwrap();
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());
    let raw = b"PK\x03\x04content-plane-upload-and-rejection-payload";
    let sz = FileSize::try_new(raw.len() as u64).unwrap();
    let mut cur = Cursor::new(raw);
    let tok = cas.import_payload_fsync(BookType::Epub, sz, &mut cur).unwrap();
    let expected_container = std::fs::read(cas.container_path(tok.content_hash())).unwrap();
    assert_eq!(expected_container.len(), BOOK_CONTAINER_HEADER_LEN + raw.len());

    let dto = CasUploadResponseDto { file_hash: tok.content_hash(), book_type: BookType::Epub, payload_size: sz, page_count: PageCount::new(10) };
    let ok_json = serde_json::to_string(&dto).unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));

    // 1) PUT 201 Created & 200 OK -> CasUploadOutcome::Accepted(dto) with full 42+sz body + Bearer token!
    for status in ["201 Created", "200 OK"] {
        let url = spawn_http_stub(status, format!("Content-Type: application/json\r\nContent-Length: {}\r\n", ok_json.len()), ok_json.clone(), Arc::clone(&captured)).await;
        let client = ContentPlaneClient::new(url, Arc::clone(&cas), test_limits()).unwrap();
        assert_eq!(client.upload_cas_blob("tok", tok.content_hash()).await.unwrap(), CasUploadOutcome::Accepted(dto));
    }

    // 2) PUT 403 CasPolicyRejected & 422 CasCorruptBook with canonical dotted ErrorCode keys!
    let body403 = serde_json::to_string(&HttpErrorResponseDto { code: ErrorCode::CasPolicyRejected, message: "zip bomb".into() }).unwrap();
    assert!(body403.contains(r#""cas.policy_rejected""#));
    let c403 = ContentPlaneClient::new(spawn_http_stub("403 Forbidden", format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body403.len()), body403, Arc::clone(&captured)).await, Arc::clone(&cas), test_limits()).unwrap();
    assert_eq!(c403.upload_cas_blob("tok", tok.content_hash()).await.unwrap(), CasUploadOutcome::PolicyRejected403);

    let body422 = serde_json::to_string(&HttpErrorResponseDto { code: ErrorCode::CasCorruptBook, message: "crc failed".into() }).unwrap();
    assert!(body422.contains(r#""cas.corrupt_book""#));
    let c422 = ContentPlaneClient::new(spawn_http_stub("422 Unprocessable Entity", format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body422.len()), body422, Arc::clone(&captured)).await, Arc::clone(&cas), test_limits()).unwrap();
    assert_eq!(c422.upload_cas_blob("tok", tok.content_hash()).await.unwrap(), CasUploadOutcome::CorruptBook422);

    // Every single PUT must carry Authorization: Bearer tok and the exact 42+sz .book container bytes!
    {
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 4);
        for req in reqs.iter() {
            assert!(req.request_line.starts_with(&format!("PUT /cas/blobs/{}", tok.content_hash().to_hex())));
            assert!(req.headers_lower.contains("authorization: bearer tok"));
            assert_eq!(req.body, expected_container, "PUT body must stream exact 42+sz .book container bytes");
        }
    }

    // 3) §1.2.3 FlatCausalDag HardPrecondition-only eviction + conflict_inbox persistence (both 403 & 422 codes).
    let add_b1 = LibraryCommand::AddBook {
        book_id: book_id(1), file_hash: tok.content_hash(), book_type: BookType::Epub,
        file_size: sz, page_count: PageCount::new(10), title: title("Bad Book"), group_id: None,
    };
    let one = NonZeroUsize::new(1).unwrap();
    let e1 = make_outbox_meta(1, 1, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(tok.content_hash()) }, hlc(1000, 0, 1), 1000, vec![], add_b1);
    let e2 = make_outbox_meta(2, 2, OutboxStatus::BlockedOnCausal { unmet_parent_count: one }, hlc(1001, 0, 1), 1001, vec![cmd_id(1)],
        LibraryCommand::AddBookmark { bookmark_id: bookmark_id(1), book_id: book_id(1), locator: epub_bm_loc("OEBPS/ch1.xhtml", "/6/2!/4/2/1:0"), progression: None, label: None });
    let e3 = make_outbox_meta(3, 3, OutboxStatus::BlockedOnCausal { unmet_parent_count: one }, hlc(1002, 0, 1), 1002, vec![cmd_id(1)],
        LibraryCommand::SetBookTitle { book_id: book_id(1), title: title("Renamed") });
    let e4 = make_outbox_meta(4, 4, OutboxStatus::BlockedOnCausal { unmet_parent_count: one }, hlc(1003, 0, 1), 1003, vec![], add_book_cmd(2, 0x22, "Good Sibling Book", Some(group_id(1))));
    let e5 = make_outbox_meta(5, 5, OutboxStatus::Queued { ever_sent: false }, hlc(1004, 0, 1), 1004, vec![], LibraryCommand::CreateGroup { group_id: group_id(1), parent_id: None, name: gname("Shelf") });
    let edges = vec![
        OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(2), dep_kind: DepKind::HardPrecondition },
        OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(3), dep_kind: DepKind::HardPrecondition },
        OutboxEdge { parent_cmd_id: cmd_id(1), child_cmd_id: cmd_id(4), dep_kind: DepKind::OrderingBarrier },
    ];
    let dag = FlatCausalDag::from_persisted([e1.clone(), e2.clone(), e3.clone(), e4, e5], edges);
    let plan = dag.plan_hard_precondition_eviction(&[cmd_id(1)]);
    assert_eq!(plan.evicted_cmd_ids, vec![cmd_id(1), cmd_id(2), cmd_id(3)]);
    assert!(!plan.evicted_cmd_ids.contains(&cmd_id(4)));
    assert!(plan.removed_ordering_barriers.contains(&(cmd_id(1), cmd_id(4))));
    assert!(plan.refreshed_ready_ids.contains(&cmd_id(4)));

    let mut ws = WorkspaceHandle::open_local(&tmp.path().join("workspaces"), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let inbox = vec![
            PersistedConflictInboxEntry { command_id: e1.command_id, error_code: ErrorCode::CasPolicyRejected, envelope: e1.envelope, detected_at: ts(2000) },
            PersistedConflictInboxEntry { command_id: e2.command_id, error_code: ErrorCode::CasPolicyRejected, envelope: e2.envelope, detected_at: ts(2000) },
            PersistedConflictInboxEntry { command_id: e3.command_id, error_code: ErrorCode::CasCorruptBook, envelope: e3.envelope, detected_at: ts(2001) },
        ];
        tx.work_write().upsert_conflict_inbox_entries(&inbox).await.unwrap();
        tx.work_write().delete_outbox_rows_chunked(&plan.evicted_cmd_ids, &cfg).await.unwrap();
        tx.commit().await.unwrap();
    }
    let inbox_view = query_conflict_inbox(ws.read_pool()).await.unwrap();
    assert_eq!(inbox_view.len(), 3);
    assert!(inbox_view.iter().any(|c| c.command_id == cmd_id(1) && c.error_code == ErrorCode::CasPolicyRejected));
    assert!(inbox_view.iter().any(|c| c.command_id == cmd_id(3) && c.error_code == ErrorCode::CasCorruptBook));
    assert_eq!(ws.close_and_checkpoint().await.unwrap().busy, 0);
}
