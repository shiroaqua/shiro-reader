#![cfg(test)]

mod common;

use std::{
    collections::HashMap, io::{Cursor, Read}, num::NonZeroUsize, path::Path,
    sync::{Arc, Mutex}, time::Duration,
};
use common::{book_id, default_cfg, driver_cfg};
use shiro_book_container::{
    BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, ContainerIoError,
    compute_header_bound_hash,
};
use shiro_client_engine::{
    ClientEngineError, ContentPlaneClient, ContentPlaneLimits, LiveBookAssetRequirement,
    LocalCasStore, WorkspaceHandle, db::{query_bookshelf_cards, query_pending_historical_cas},
};
use shiro_domain::{BookType, ContentHash, FileSize};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{
    HEADER_SHIRO_BOOK_TYPE, HEADER_SHIRO_PAYLOAD_SIZE, HistoricalCasManifestEntry, NonZeroDuration,
};
use shiro_sync_kernel::CasLookup;
use tempfile::TempDir;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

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

fn assert_staging_empty(staging_dir: &Path) {
    let leftover: Vec<_> = std::fs::read_dir(staging_dir).unwrap().collect();
    assert!(leftover.is_empty(), "staging must have zero leftover files, found {leftover:?}");
}

async fn spawn_cas_get_stub(
    blobs: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    get_counts: Arc<Mutex<HashMap<String, usize>>>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
            let hash_hex = path.strip_prefix("/cas/blobs/").unwrap_or("").to_owned();
            *get_counts.lock().unwrap().entry(hash_hex.clone()).or_insert(0) += 1;
            let found = blobs.lock().unwrap().get(&hash_hex).cloned();
            match found {
                Some(bytes) => {
                    let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&bytes).await;
                }
                None => {
                    let _ = sock.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                }
            }
            let _ = sock.shutdown().await;
        }
    });
    format!("http://{addr}")
}

fn limits() -> ContentPlaneLimits {
    ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(5)).unwrap(),
    }
}

#[tokio::test]
async fn rule_g4_live_book_strong_gate_vs_historical_tombstone_nonblocking_idle_backfill() {
    let tmp = TempDir::new().unwrap();
    let staging_dir = tmp.path().join("staging");
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), staging_dir.clone(), tmp.path().join("covers")).unwrap());
    let mut ws = WorkspaceHandle::open_local(&tmp.path().join("workspaces"), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();

    let (live_ok_h, live_ok_sz, live_ok_bytes) = pack_book_container(BookType::Epub, b"PK\x03\x04live-strong-gate-ok");
    let (live_fail_h, live_fail_sz, _) = pack_book_container(BookType::Pdf, b"%PDF-1.4 missing-on-server");
    let (hist1_h, hist1_sz, hist1_bytes) = pack_book_container(BookType::Epub, b"PK\x03\x04historical-tombstone-1");
    let (hist2_h, hist2_sz, _) = pack_book_container(BookType::Pdf, b"%PDF-1.4 historical-tombstone-2");

    let served: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
    let get_counts: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    served.lock().unwrap().insert(live_ok_h.to_hex(), live_ok_bytes);
    let client = ContentPlaneClient::new(spawn_cas_get_stub(Arc::clone(&served), Arc::clone(&get_counts)).await, Arc::clone(&cas), limits()).unwrap();

    // 1) Track 1 — Missing live book (503) fails BEFORE DB tx with zero staging residue.
    let err_missing = client.ensure_live_books_present_before_tx(
        "jwt", &[LiveBookAssetRequirement { file_hash: live_fail_h, book_type: BookType::Pdf, file_size: live_fail_sz }],
    ).await.unwrap_err();
    assert_ne!(err_missing.error_code(), ErrorCode::Unknown);
    assert_eq!(cas.registry().lookup(live_fail_h), None);
    assert!(!cas.container_path(live_fail_h).exists());
    assert_staging_empty(&staging_dir);
    assert!(query_bookshelf_cards(ws.read_pool()).await.unwrap().is_empty());

    // Reachable live book downloads + 4-step fsyncs + enters LocalCasRegistry; second call skips duplicate GET!
    let live_req = LiveBookAssetRequirement { file_hash: live_ok_h, book_type: BookType::Epub, file_size: live_ok_sz };
    let tokens = client.ensure_live_books_present_before_tx("jwt", &[live_req]).await.unwrap();
    assert_eq!((tokens.len(), tokens[0].content_hash()), (1, live_ok_h));
    assert_eq!(cas.registry().lookup(live_ok_h), Some((BookType::Epub, live_ok_sz)));
    assert!(cas.container_path(live_ok_h).exists());
    assert_staging_empty(&staging_dir);
    assert_eq!(get_counts.lock().unwrap().get(&live_ok_h.to_hex()).copied(), Some(1));

    let tokens_again = client.ensure_live_books_present_before_tx("jwt", &[live_req]).await.unwrap();
    assert_eq!((tokens_again.len(), tokens_again[0].content_hash()), (1, live_ok_h));
    assert_eq!(get_counts.lock().unwrap().get(&live_ok_h.to_hex()).copied(), Some(1));

    // 2) Track 2 — Historical Tombstoned Books non-blocking record + idle backfill + idempotent skip!
    let hist_entries = vec![
        HistoricalCasManifestEntry { book_id: book_id(50), file_hash: hist1_h, book_type: BookType::Epub, file_size: hist1_sz },
        HistoricalCasManifestEntry { book_id: book_id(51), file_hash: hist2_h, book_type: BookType::Pdf, file_size: hist2_sz },
    ];
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        tx.work_write().upsert_pending_historical_cas(&hist_entries, &cfg).await.unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(query_pending_historical_cas(ws.read_pool(), NonZeroUsize::new(16).unwrap()).await.unwrap().len(), 2);
    assert_eq!(cas.registry().lookup(hist1_h), None);

    served.lock().unwrap().insert(hist1_h.to_hex(), hist1_bytes);
    let backfilled = client.backfill_historical_cas_entry("jwt", &hist_entries[0]).await.unwrap();
    assert_eq!(backfilled.content_hash(), hist1_h);
    assert_eq!(cas.registry().lookup(hist1_h), Some((BookType::Epub, hist1_sz)));
    assert_staging_empty(&staging_dir);
    assert_eq!(get_counts.lock().unwrap().get(&hist1_h.to_hex()).copied(), Some(1));

    let backfilled_again = client.backfill_historical_cas_entry("jwt", &hist_entries[0]).await.unwrap();
    assert_eq!(backfilled_again.content_hash(), hist1_h);
    assert_eq!(get_counts.lock().unwrap().get(&hist1_h.to_hex()).copied(), Some(1));

    let (_, mut reader) = cas.open_payload_reader_lazy(hist1_h).unwrap();
    let mut payload_out = Vec::new();
    reader.read_to_end(&mut payload_out).unwrap();
    assert_eq!(payload_out, b"PK\x03\x04historical-tombstone-1");

    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        tx.work_write().remove_pending_historical_cas(book_id(50)).await.unwrap();
        tx.commit().await.unwrap();
    }
    let pending_after = query_pending_historical_cas(ws.read_pool(), NonZeroUsize::new(16).unwrap()).await.unwrap();
    assert_eq!((pending_after.len(), pending_after[0].book_id), (1, book_id(51)));
    assert_eq!(ws.close_and_checkpoint().await.unwrap().busy, 0);
}

#[tokio::test]
async fn rule_g4_inbound_dual_track_rejects_corrupted_bytes_and_metadata_mismatch_with_zero_staging_leak() {
    let tmp = TempDir::new().unwrap();
    let staging_dir = tmp.path().join("staging");
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), staging_dir.clone(), tmp.path().join("covers")).unwrap());
    let served: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
    let get_counts: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));

    // A) 1-bit payload corruption on live & historical streams -> hard HashMismatch / CasCorruptBook!
    let (live_bad_h, live_bad_sz, mut live_bad_bytes) = pack_book_container(BookType::Epub, b"PK\x03\x04live-corrupt-bitflip");
    live_bad_bytes[BOOK_CONTAINER_HEADER_LEN] ^= 0x01;
    let (hist_bad_h, hist_bad_sz, mut hist_bad_bytes) = pack_book_container(BookType::Pdf, b"%PDF-1.4 hist-corrupt-bitflip");
    hist_bad_bytes[BOOK_CONTAINER_HEADER_LEN] ^= 0x80;

    // B) Valid container header + hash, but (book_type, file_size) disagrees with declared manifest!
    let (bt_h, bt_sz, bt_bytes) = pack_book_container(BookType::Epub, b"PK\x03\x04actual-epub-declared-pdf");
    let (sz_h, sz_actual, sz_bytes) = pack_book_container(BookType::Epub, b"PK\x03\x04actual-size-mismatch");
    let (hist_mm_h, hist_mm_sz, hist_mm_bytes) = pack_book_container(BookType::Pdf, b"%PDF-1.4 hist-meta-mismatch");
    {
        let mut map = served.lock().unwrap();
        map.insert(live_bad_h.to_hex(), live_bad_bytes);
        map.insert(hist_bad_h.to_hex(), hist_bad_bytes);
        map.insert(bt_h.to_hex(), bt_bytes);
        map.insert(sz_h.to_hex(), sz_bytes);
        map.insert(hist_mm_h.to_hex(), hist_mm_bytes);
    }

    let client = ContentPlaneClient::new(spawn_cas_get_stub(Arc::clone(&served), get_counts).await, Arc::clone(&cas), limits()).unwrap();

    // 1) Track 1 corrupted payload bytes.
    let err_live_corrupt = client.ensure_live_books_present_before_tx(
        "jwt", &[LiveBookAssetRequirement { file_hash: live_bad_h, book_type: BookType::Epub, file_size: live_bad_sz }],
    ).await.unwrap_err();
    assert!(matches!(err_live_corrupt, ClientEngineError::Container(ContainerIoError::HashMismatch) | ClientEngineError::CasCorruptBook));
    assert_eq!(cas.registry().lookup(live_bad_h), None);
    assert!(!cas.container_path(live_bad_h).exists());
    assert_staging_empty(&staging_dir);

    // 2) Track 1 BookType mismatch (declared Pdf, container header is Epub).
    let err_bt = client.ensure_live_books_present_before_tx(
        "jwt", &[LiveBookAssetRequirement { file_hash: bt_h, book_type: BookType::Pdf, file_size: bt_sz }],
    ).await.unwrap_err();
    assert_ne!(err_bt.error_code(), ErrorCode::Unknown);
    assert_eq!(cas.registry().lookup(bt_h), None);
    assert!(!cas.container_path(bt_h).exists());
    assert_staging_empty(&staging_dir);

    // 3) Track 1 FileSize mismatch (declared sz+1, container header has sz).
    let err_sz = client.ensure_live_books_present_before_tx(
        "jwt", &[LiveBookAssetRequirement { file_hash: sz_h, book_type: BookType::Epub, file_size: FileSize::try_new(sz_actual.as_u64() + 1).unwrap() }],
    ).await.unwrap_err();
    assert_ne!(err_sz.error_code(), ErrorCode::Unknown);
    assert_eq!(cas.registry().lookup(sz_h), None);
    assert!(!cas.container_path(sz_h).exists());
    assert_staging_empty(&staging_dir);

    // 4) Track 2 corrupted payload bytes.
    let err_hist_corrupt = client.backfill_historical_cas_entry(
        "jwt", &HistoricalCasManifestEntry { book_id: book_id(60), file_hash: hist_bad_h, book_type: BookType::Pdf, file_size: hist_bad_sz },
    ).await.unwrap_err();
    assert!(matches!(err_hist_corrupt, ClientEngineError::Container(ContainerIoError::HashMismatch) | ClientEngineError::CasCorruptBook));
    assert_eq!(cas.registry().lookup(hist_bad_h), None);
    assert!(!cas.container_path(hist_bad_h).exists());
    assert_staging_empty(&staging_dir);

    // 5) Track 2 (book_type, file_size) mismatch.
    let err_hist_mm = client.backfill_historical_cas_entry(
        "jwt", &HistoricalCasManifestEntry {
            book_id: book_id(61), file_hash: hist_mm_h, book_type: BookType::Epub,
            file_size: FileSize::try_new(hist_mm_sz.as_u64() + 7).unwrap(),
        },
    ).await.unwrap_err();
    assert_ne!(err_hist_mm.error_code(), ErrorCode::Unknown);
    assert_eq!(cas.registry().lookup(hist_mm_h), None);
    assert!(!cas.container_path(hist_mm_h).exists());
    assert_staging_empty(&staging_dir);
}

#[tokio::test]
async fn local_cas_ingest_container_stream_fsync_and_download_cas_blob_fsync_http_range_resume() {
    let tmp = TempDir::new().unwrap();
    let staging_dir = tmp.path().join("staging");
    let cas = Arc::new(LocalCasStore::open_or_create(
        tmp.path().join("cas"),
        staging_dir.clone(),
        tmp.path().join("covers"),
    ).unwrap());

    // 1) Direct LocalCasStore::ingest_container_stream_fsync: valid stream promotes + registers; corrupted hash rejects cleanly.
    let direct_payload = b"%PDF-1.4 direct-ingest-container-stream-fsync-bytes";
    let (ok_h, ok_sz, ok_bytes) = pack_book_container(BookType::Pdf, direct_payload);
    let tok_ok = cas.ingest_container_stream_fsync(ok_h, &mut Cursor::new(&ok_bytes)).unwrap();
    assert_eq!(tok_ok.content_hash(), ok_h);
    assert_eq!(cas.registry().lookup(ok_h), Some((BookType::Pdf, ok_sz)));
    assert!(cas.container_path(ok_h).exists());
    assert_staging_empty(&staging_dir);

    let (_, mut reader_ok) = cas.open_payload_reader_lazy(ok_h).unwrap();
    let mut back_ok = Vec::new();
    reader_ok.read_to_end(&mut back_ok).unwrap();
    assert_eq!(back_ok, direct_payload);

    let (bad_h, _, mut bad_bytes) = pack_book_container(BookType::Epub, b"PK\x03\x04corrupt-stream-payload");
    let last_idx = bad_bytes.len() - 1;
    bad_bytes[last_idx] ^= 0xFF;
    let err_corrupt = cas.ingest_container_stream_fsync(bad_h, &mut Cursor::new(&bad_bytes)).unwrap_err();
    assert!(
        matches!(err_corrupt, ClientEngineError::Container(ContainerIoError::HashMismatch) | ClientEngineError::CasCorruptBook),
        "corrupted container stream must be rejected, got {err_corrupt:?}"
    );
    assert_eq!(cas.registry().lookup(bad_h), None);
    assert!(!cas.container_path(bad_h).exists());
    assert_staging_empty(&staging_dir);

    let wrong_expected_h = ContentHash::from_bytes([0xEE; 32]);
    let (_, _, valid_other_bytes) = pack_book_container(BookType::Epub, b"PK\x03\x04wrong-expected-hash");
    let err_wrong_h = cas.ingest_container_stream_fsync(wrong_expected_h, &mut Cursor::new(&valid_other_bytes)).unwrap_err();
    assert!(
        matches!(err_wrong_h, ClientEngineError::Container(ContainerIoError::HashMismatch) | ClientEngineError::CasCorruptBook),
        "header/expected hash mismatch must be rejected, got {err_wrong_h:?}"
    );
    assert_eq!(cas.registry().lookup(wrong_expected_h), None);
    assert!(!cas.container_path(wrong_expected_h).exists());
    assert_staging_empty(&staging_dir);

    // 2) Direct ContentPlaneClient::download_cas_blob_fsync with mid-stream drop + HTTP Range 206 Partial Content resume!
    let mut range_payload = Vec::with_capacity(16 * 1024);
    for i in 0..(16 * 1024) {
        range_payload.push(((i * 31 + 7) & 0xFF) as u8);
    }
    let (dl_h, dl_sz, dl_bytes) = pack_book_container(BookType::Epub, &range_payload);
    let split_at = 4096usize;
    let seen_ranges: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (dl_bytes_srv, dl_hex_srv, seen_ranges_srv) = (dl_bytes.clone(), dl_h.to_hex(), Arc::clone(&seen_ranges));
    let srv_task = tokio::spawn(async move {
        let mut attempt = 0usize;
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                req.lines().next().unwrap_or("").starts_with(&format!("GET /cas/blobs/{dl_hex_srv}")),
                "unexpected request line: {req}"
            );
            assert!(req.to_ascii_lowercase().contains("authorization: bearer jwt-range"));
            let range_hdr = req
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("range") { Some(v.trim().to_owned()) } else { None }
                });
            seen_ranges_srv.lock().unwrap().push(range_hdr.clone());
            attempt += 1;

            let total = dl_bytes_srv.len();
            if attempt == 1 && range_hdr.is_none() {
                // Truncated initial 200 OK stream: advertise full Content-Length, send only `split_at` bytes, then drop TCP.
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\nConnection: close\r\n\r\n",
                    dl_sz.as_u64()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&dl_bytes_srv[..split_at]).await;
                let _ = sock.shutdown().await;
            } else if let Some(ref rh) = range_hdr {
                let start: usize = rh
                    .strip_prefix("bytes=")
                    .and_then(|s| s.split('-').next())
                    .and_then(|s| s.parse().ok())
                    .expect("valid Range: bytes=<offset>- header");
                assert!(start > 0 && start < total, "resume offset must be strictly within (0, {total}), got {start}");
                let rem = &dl_bytes_srv[start..];
                let hdr = format!(
                    "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{}/{total}\r\nContent-Length: {}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\nConnection: close\r\n\r\n",
                    total - 1,
                    rem.len(),
                    dl_sz.as_u64()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(rem).await;
                let _ = sock.shutdown().await;
            } else {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\n{HEADER_SHIRO_BOOK_TYPE}: EPUB\r\n{HEADER_SHIRO_PAYLOAD_SIZE}: {}\r\nConnection: close\r\n\r\n",
                    dl_sz.as_u64()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(&dl_bytes_srv).await;
                let _ = sock.shutdown().await;
            }
        }
    });

    let client = ContentPlaneClient::new(format!("http://{addr}"), Arc::clone(&cas), limits()).unwrap();
    let dl_tok = client.download_cas_blob_fsync(
        "jwt-range",
        LiveBookAssetRequirement { file_hash: dl_h, book_type: BookType::Epub, file_size: dl_sz },
    ).await.unwrap();
    assert_eq!(dl_tok.content_hash(), dl_h);
    assert_eq!(cas.registry().lookup(dl_h), Some((BookType::Epub, dl_sz)));
    assert!(cas.container_path(dl_h).exists());
    assert_staging_empty(&staging_dir);

    let recorded_ranges = seen_ranges.lock().unwrap().clone();
    assert!(recorded_ranges.len() >= 2, "expected interrupted initial GET + Range resume GET, saw {recorded_ranges:?}");
    assert!(
        recorded_ranges.iter().any(|r| r.as_deref().is_some_and(|v| v.starts_with("bytes="))),
        "download_cas_blob_fsync MUST issue HTTP Range resume after partial transfer, saw {recorded_ranges:?}"
    );

    let (_, mut reader_dl) = cas.open_payload_reader_lazy(dl_h).unwrap();
    let mut back_dl = Vec::new();
    reader_dl.read_to_end(&mut back_dl).unwrap();
    assert_eq!(back_dl, range_payload);

    srv_task.abort();
}
