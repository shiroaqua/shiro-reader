#![cfg(test)]

mod common;

use std::{
    fs,
    io::Cursor,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use common::{
    TestServerHandle, default_raw_cfg, device_id, session_id, sign_user_jwt, test_server_config,
    ts, user_id,
};
use shiro_book_container::{
    BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, StagedCasFile, compute_header_bound_hash,
};
use shiro_crypto::{AccessTokenClaims, sign_access_jwt};
use shiro_domain::{BookType, ContentHash, FileSize};
use shiro_protocol::{HEADER_SHIRO_BOOK_TYPE, HEADER_SHIRO_PAYLOAD_SIZE};
use shiro_server::ServerCasStore;
use shiro_sync_kernel::CasLookup;
use tempfile::TempDir;

fn build_raw_container_bytes(version: u8, book_type_byte: u8, hash: ContentHash, declared_size: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
    out.push(version);
    out.push(book_type_byte);
    out.extend_from_slice(hash.as_bytes());
    out.extend_from_slice(&declared_size.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn write_file_creating_parents(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

#[test]
fn server_cas_startup_scan_rebuilds_registry_ignoring_staging_garbage_and_corrupt_files() {
    let tmp = TempDir::new().unwrap();
    let cas_root = tmp.path().join("cas");
    let staging = tmp.path().join("cas_staging");
    let covers = tmp.path().join("cas_covers");

    // Seed two valid containers (EPUB & PDF) through 4-step fsync promote.
    let store1 = ServerCasStore::open_and_scan_formal_pool(cas_root.clone(), staging.clone(), covers.clone()).unwrap();
    let epub_bytes = b"PK\x03\x04valid-epub-container-body";
    let pdf_bytes = b"%PDF-1.4 valid-pdf-container-body";
    let epub_sz = FileSize::try_new(epub_bytes.len() as u64).unwrap();
    let pdf_sz = FileSize::try_new(pdf_bytes.len() as u64).unwrap();

    let mut cur1 = Cursor::new(epub_bytes);
    let tok_epub = store1
        .promote_staged_fsync(StagedCasFile::stage_from_payload(&staging, BookType::Epub, epub_sz, &mut cur1).unwrap())
        .unwrap();
    let mut cur2 = Cursor::new(pdf_bytes);
    let tok_pdf = store1
        .promote_staged_fsync(StagedCasFile::stage_from_payload(&staging, BookType::Pdf, pdf_sz, &mut cur2).unwrap())
        .unwrap();

    // Plant noise files:
    // (a) non-.book file in formal shard & (b) short <42B corrupt .book.
    let shard = cas_root.join("ff");
    fs::create_dir_all(&shard).unwrap();
    fs::write(shard.join("readme.txt"), b"ignore me").unwrap();
    let corrupt_short_hash = ContentHash::from_bytes([0xFFu8; 32]);
    write_file_creating_parents(&store1.container_path(corrupt_short_hash), b"short-corrupt-header");

    // (c) Valid 42B header with payload truncated by 1B (stat.len() != 42 + payload_size).
    let trunc_payload = b"PK\x03\x04truncated-container-body-0123456789";
    let trunc_sz = FileSize::try_new(trunc_payload.len() as u64).unwrap();
    let mut trunc_cur = Cursor::new(trunc_payload);
    let trunc_hash = compute_header_bound_hash(BookType::Epub, trunc_sz, &mut trunc_cur).unwrap();
    let trunc_bytes = build_raw_container_bytes(
        BOOK_CONTAINER_VERSION_V1,
        BookType::Epub.to_container_byte(),
        trunc_hash,
        trunc_sz.as_u64(),
        &trunc_payload[..trunc_payload.len() - 1],
    );
    write_file_creating_parents(&store1.container_path(trunc_hash), &trunc_bytes);

    // (d) Valid 42B header with bloated (+1B) trailing garbage.
    let bloat_payload = b"PK\x03\x04bloated-container-body-9876543210";
    let bloat_sz = FileSize::try_new(bloat_payload.len() as u64).unwrap();
    let mut bloat_cur = Cursor::new(bloat_payload);
    let bloat_hash = compute_header_bound_hash(BookType::Epub, bloat_sz, &mut bloat_cur).unwrap();
    let mut bloat_body = bloat_payload.to_vec();
    bloat_body.push(0x00);
    let bloat_bytes = build_raw_container_bytes(
        BOOK_CONTAINER_VERSION_V1,
        BookType::Epub.to_container_byte(),
        bloat_hash,
        bloat_sz.as_u64(),
        &bloat_body,
    );
    write_file_creating_parents(&store1.container_path(bloat_hash), &bloat_bytes);

    // (e) >= 42B file with invalid Version = 2 and matching length.
    let bad_ver_payload = b"bad-version-container-payload";
    let bad_ver_hash = ContentHash::from_bytes([0xA2u8; 32]);
    let bad_ver_bytes = build_raw_container_bytes(
        0x02,
        BookType::Epub.to_container_byte(),
        bad_ver_hash,
        bad_ver_payload.len() as u64,
        bad_ver_payload,
    );
    write_file_creating_parents(&store1.container_path(bad_ver_hash), &bad_ver_bytes);

    // (f) >= 42B file with invalid BookType = 2 and matching length.
    let bad_type_payload = b"bad-book-type-container-payload";
    let bad_type_hash = ContentHash::from_bytes([0xA3u8; 32]);
    let bad_type_bytes = build_raw_container_bytes(
        BOOK_CONTAINER_VERSION_V1,
        0x02,
        bad_type_hash,
        bad_type_payload.len() as u64,
        bad_type_payload,
    );
    write_file_creating_parents(&store1.container_path(bad_type_hash), &bad_type_bytes);

    // (g) Valid 42B container whose header ContentHash mismatches its filename (<wrong_hash>.book).
    let misnamed_payload = b"PK\x03\x04valid-header-under-wrong-filename";
    let misnamed_sz = FileSize::try_new(misnamed_payload.len() as u64).unwrap();
    let mut misnamed_cur = Cursor::new(misnamed_payload);
    let header_hash_a = compute_header_bound_hash(BookType::Epub, misnamed_sz, &mut misnamed_cur).unwrap();
    let filename_hash_b = ContentHash::from_bytes([0xB4u8; 32]);
    assert_ne!(header_hash_a, filename_hash_b);
    let misnamed_bytes = build_raw_container_bytes(
        BOOK_CONTAINER_VERSION_V1,
        BookType::Epub.to_container_byte(),
        header_hash_a,
        misnamed_sz.as_u64(),
        misnamed_payload,
    );
    write_file_creating_parents(&store1.container_path(filename_hash_b), &misnamed_bytes);

    // (h) Valid 42B container placed in the wrong shard directory (<other_shard>/<hash>.book).
    let wrong_shard_payload = b"%PDF-1.4 valid-header-under-wrong-shard";
    let wrong_shard_sz = FileSize::try_new(wrong_shard_payload.len() as u64).unwrap();
    let mut ws_cur = Cursor::new(wrong_shard_payload);
    let wrong_shard_hash = compute_header_bound_hash(BookType::Pdf, wrong_shard_sz, &mut ws_cur).unwrap();
    let other_shard = if wrong_shard_hash.shard_prefix() == "00" { "01" } else { "00" };
    let wrong_shard_path = cas_root.join(other_shard).join(format!("{}.book", wrong_shard_hash.to_hex()));
    let wrong_shard_bytes = build_raw_container_bytes(
        BOOK_CONTAINER_VERSION_V1,
        BookType::Pdf.to_container_byte(),
        wrong_shard_hash,
        wrong_shard_sz.as_u64(),
        wrong_shard_payload,
    );
    write_file_creating_parents(&wrong_shard_path, &wrong_shard_bytes);

    // (i) Unpromoted staging file.
    let mut stray_cur = Cursor::new(b"unpromoted-staging-bytes");
    let stray = StagedCasFile::stage_from_payload(
        &staging,
        BookType::Epub,
        FileSize::try_new(24).unwrap(),
        &mut stray_cur,
    )
    .unwrap();
    let stray_hash = stray.header().content_hash();
    let stray_copy = staging.join("crashed-partial.part");
    fs::copy(stray.temp_path(), &stray_copy).unwrap();
    drop(stray);
    drop(store1);

    // Cold restart scan MUST recover ONLY the 2 valid formal containers into CasRegistry.
    let store2 = ServerCasStore::open_and_scan_formal_pool(cas_root, staging, covers).unwrap();
    assert_eq!(store2.registry().len(), 2);
    assert_eq!(store2.registry().lookup(tok_epub.content_hash()), Some((BookType::Epub, epub_sz)));
    assert_eq!(store2.registry().lookup(tok_pdf.content_hash()), Some((BookType::Pdf, pdf_sz)));
    for rejected in [
        corrupt_short_hash,
        trunc_hash,
        bloat_hash,
        bad_ver_hash,
        bad_type_hash,
        header_hash_a,
        filename_hash_b,
        wrong_shard_hash,
        stray_hash,
    ] {
        assert_eq!(store2.registry().lookup(rejected), None);
    }

    // Zero-disk-I/O RFC 9110 HEAD metadata: Content-Length == payload_size + 42.
    let head_epub = store2.head_metadata(tok_epub.content_hash()).unwrap();
    assert_eq!(head_epub.content_length, epub_sz.as_u64() + BOOK_CONTAINER_HEADER_LEN as u64);
    assert_eq!(head_epub.book_type, BookType::Epub);
    assert_eq!(head_epub.payload_size, epub_sz);
    assert!(head_epub.matches_expected(BookType::Epub, epub_sz));
    let head_pdf = store2.head_metadata(tok_pdf.content_hash()).unwrap();
    assert_eq!(head_pdf.content_length, pdf_sz.as_u64() + BOOK_CONTAINER_HEADER_LEN as u64);
    assert_eq!(head_pdf.book_type, BookType::Pdf);
    assert!(store2.head_metadata(stray_hash).is_none());
}

#[tokio::test]
async fn http_cas_head_get_range_and_derived_cover_routes_enforce_contracts() {
    let tmp = TempDir::new().unwrap();
    let cfg = test_server_config(tmp.path().to_path_buf(), default_raw_cfg());
    let srv = TestServerHandle::spawn(std::sync::Arc::clone(&cfg)).await;

    let epub_payload = b"PK\x03\x04shiro-head-dedup-payload-bytes-0123456789";
    let epub_sz = FileSize::try_new(epub_payload.len() as u64).unwrap();
    let mut cur_epub = Cursor::new(epub_payload);
    let epub_tok = srv.state.cas_store.promote_staged_fsync(
        StagedCasFile::stage_from_payload(srv.state.cas_store.staging_dir(), BookType::Epub, epub_sz, &mut cur_epub).unwrap(),
    ).unwrap();

    let pdf_payload = b"%PDF-1.4 shiro-pdf-head-payload-bytes-abcdef";
    let pdf_sz = FileSize::try_new(pdf_payload.len() as u64).unwrap();
    let mut cur_pdf = Cursor::new(pdf_payload);
    let pdf_tok = srv.state.cas_store.promote_staged_fsync(
        StagedCasFile::stage_from_payload(srv.state.cas_store.staging_dir(), BookType::Pdf, pdf_sz, &mut cur_pdf).unwrap(),
    ).unwrap();

    let jwt = sign_user_jwt(&cfg, srv.server_id, user_id(1), device_id(1), session_id(1), 1_700_000_000_000);
    let http = reqwest::Client::new();

    // HEAD EPUB hit: 200 OK with RFC 9110 Content-Length = payload_size + 42 & X-Shiro-* headers.
    let epub_url = format!("{}/cas/blobs/{}", srv.base_url, epub_tok.content_hash().to_hex());
    let epub_total_len = epub_sz.as_u64() + BOOK_CONTAINER_HEADER_LEN as u64;
    let resp = http.head(&epub_url).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let cl: u64 = resp.headers().get(reqwest::header::CONTENT_LENGTH).unwrap().to_str().unwrap().parse().unwrap();
    assert_eq!(cl, epub_total_len);
    assert_eq!(resp.headers().get(HEADER_SHIRO_BOOK_TYPE).unwrap().to_str().unwrap(), "EPUB");
    let ps: u64 = resp.headers().get(HEADER_SHIRO_PAYLOAD_SIZE).unwrap().to_str().unwrap().parse().unwrap();
    assert_eq!(ps, epub_sz.as_u64());

    // HEAD PDF hit: X-Shiro-Book-Type == "PDF".
    let pdf_url = format!("{}/cas/blobs/{}", srv.base_url, pdf_tok.content_hash().to_hex());
    let resp_pdf = http.head(&pdf_url).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(resp_pdf.status(), reqwest::StatusCode::OK);
    let cl_pdf: u64 = resp_pdf.headers().get(reqwest::header::CONTENT_LENGTH).unwrap().to_str().unwrap().parse().unwrap();
    assert_eq!(cl_pdf, pdf_sz.as_u64() + BOOK_CONTAINER_HEADER_LEN as u64);
    assert_eq!(resp_pdf.headers().get(HEADER_SHIRO_BOOK_TYPE).unwrap().to_str().unwrap(), "PDF");
    let ps_pdf: u64 = resp_pdf.headers().get(HEADER_SHIRO_PAYLOAD_SIZE).unwrap().to_str().unwrap().parse().unwrap();
    assert_eq!(ps_pdf, pdf_sz.as_u64());

    // Miss (404), invalid non-hex hash (400), and unauthenticated HEAD (401).
    let missing_hash = ContentHash::from_bytes([0x11u8; 32]);
    let missing_url = format!("{}/cas/blobs/{}", srv.base_url, missing_hash.to_hex());
    let miss = http.head(&missing_url).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(miss.status(), reqwest::StatusCode::NOT_FOUND);
    let bad_hex_head = http.head(format!("{}/cas/blobs/not-a-valid-hex-hash", srv.base_url)).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(bad_hex_head.status(), reqwest::StatusCode::BAD_REQUEST);
    let unauth = http.head(&epub_url).send().await.unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // §1.5.1: GET /cas/blobs/{hash} MUST reject missing, malformed, and expired Bearer JWTs (401)
    // for both full GET and Range GET, and return 404 Not Found for authenticated missing hashes.
    let now_wall_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let expired_jwt = sign_access_jwt(
        &AccessTokenClaims {
            server_id: srv.server_id,
            user_id: user_id(1),
            device_id: device_id(1),
            session_id: session_id(99),
            issued_at: ts(now_wall_ms - 120_000),
            expires_at: ts(now_wall_ms - 60_000),
        },
        &cfg.jwt_signing_key,
    )
    .unwrap();
    let get_unauth = http.get(&epub_url).send().await.unwrap();
    assert_eq!(get_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
    let get_bad_jwt = http.get(&epub_url).bearer_auth("not-a-valid-jwt").send().await.unwrap();
    assert_eq!(get_bad_jwt.status(), reqwest::StatusCode::UNAUTHORIZED);
    let get_expired_jwt = http.get(&epub_url).bearer_auth(&expired_jwt).send().await.unwrap();
    assert_eq!(get_expired_jwt.status(), reqwest::StatusCode::UNAUTHORIZED);
    let get_range_unauth = http.get(&epub_url).header(reqwest::header::RANGE, "bytes=42-51").send().await.unwrap();
    assert_eq!(get_range_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
    let get_range_bad_jwt = http
        .get(&epub_url)
        .bearer_auth("not-a-valid-jwt")
        .header(reqwest::header::RANGE, "bytes=42-51")
        .send()
        .await
        .unwrap();
    assert_eq!(get_range_bad_jwt.status(), reqwest::StatusCode::UNAUTHORIZED);
    let get_missing = http.get(&missing_url).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(get_missing.status(), reqwest::StatusCode::NOT_FOUND);

    // GET full blob: length matches HEAD Content-Length and carries 42B header + exact payload.
    let get_full = http.get(&epub_url).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(get_full.status(), reqwest::StatusCode::OK);
    assert_eq!(get_full.headers().get(reqwest::header::ACCEPT_RANGES).unwrap().to_str().unwrap(), "bytes");
    let full_bytes = get_full.bytes().await.unwrap();
    assert_eq!(full_bytes.len() as u64, epub_total_len);
    assert_eq!(&full_bytes[BOOK_CONTAINER_HEADER_LEN..], epub_payload);

    // GET Range: bytes=42-51 -> 206 Partial Content with exact 10B payload slice & Content-Range.
    let get_range = http.get(&epub_url).bearer_auth(&jwt).header(reqwest::header::RANGE, "bytes=42-51").send().await.unwrap();
    assert_eq!(get_range.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(get_range.headers().get(reqwest::header::ACCEPT_RANGES).unwrap().to_str().unwrap(), "bytes");
    assert_eq!(
        get_range.headers().get(reqwest::header::CONTENT_RANGE).unwrap().to_str().unwrap(),
        format!("bytes 42-51/{epub_total_len}"),
    );
    let slice_bytes = get_range.bytes().await.unwrap();
    assert_eq!(slice_bytes.as_ref(), &epub_payload[0..10]);

    // GET out-of-range -> 416 Range Not Satisfiable; invalid hash -> 400 Bad Request.
    let get_416 = http.get(&epub_url).bearer_auth(&jwt).header(reqwest::header::RANGE, "bytes=999999-1000000").send().await.unwrap();
    assert_eq!(get_416.status(), reqwest::StatusCode::RANGE_NOT_SATISFIABLE);
    let bad_hex_get = http.get(format!("{}/cas/blobs/not-a-valid-hex-hash", srv.base_url)).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(bad_hex_get.status(), reqwest::StatusCode::BAD_REQUEST);

    // Derived static cover persistence & GET /cas/covers/{hash} (404 -> write -> 200 -> 401 -> 400).
    let cover_url = format!("{}/cas/covers/{}", srv.base_url, epub_tok.content_hash().to_hex());
    assert!(srv.state.cas_store.read_derived_cover(epub_tok.content_hash()).unwrap().is_none());
    let cover_404 = http.get(&cover_url).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(cover_404.status(), reqwest::StatusCode::NOT_FOUND);

    let fake_png = b"\x89PNG\r\n\x1a\nfake-derived-cover-bytes";
    let saved_path = srv.state.cas_store.write_derived_cover_atomic(epub_tok.content_hash(), fake_png, "image/png").unwrap();
    assert!(saved_path.exists());
    let (read_bytes, read_mime) = srv.state.cas_store.read_derived_cover(epub_tok.content_hash()).unwrap().unwrap();
    assert_eq!(read_bytes.as_ref(), fake_png);
    assert_eq!(read_mime, "image/png");

    let cover_200 = http.get(&cover_url).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(cover_200.status(), reqwest::StatusCode::OK);
    assert!(cover_200.headers().get(reqwest::header::CONTENT_TYPE).unwrap().to_str().unwrap().contains("image/png"));
    assert_eq!(cover_200.bytes().await.unwrap().as_ref(), fake_png);

    let cover_401 = http.get(&cover_url).send().await.unwrap();
    assert_eq!(cover_401.status(), reqwest::StatusCode::UNAUTHORIZED);
    let cover_400 = http.get(format!("{}/cas/covers/not-a-valid-hex-hash", srv.base_url)).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(cover_400.status(), reqwest::StatusCode::BAD_REQUEST);

    srv.shutdown().await;
}
