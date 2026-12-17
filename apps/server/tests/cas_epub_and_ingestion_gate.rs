#![cfg(test)]

mod common;

use std::{
    fs,
    io::{Cursor, Write},
    num::NonZeroUsize,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use axum::http::StatusCode;
use common::{
    TestServerHandle, default_raw_cfg, device_id, session_id, sign_user_jwt, test_server_config,
    ts, user_id,
};
use flate2::{Compression, write::{DeflateEncoder, ZlibEncoder}};
use book_container::{
    BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, CasDir, CasLayout, StagedCasFile,
    compute_header_bound_hash,
};
use crypto::{AccessTokenClaims, sign_access_jwt};
use domain::{BookType, ContentHash, FileSize};
use error_catalog::{CatalogMappedError, ErrorCode};
use protocol::{CasUploadResponseDto, HttpErrorResponseDto};
use server::{BoundedSink, EpubIngestionLimits, EpubParserPool, ServerError};
use sync_kernel::CasLookup;
use tempfile::TempDir;

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn minimal_valid_png() -> Vec<u8> {
    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_buf = Vec::with_capacity(4 + data.len());
        crc_buf.extend_from_slice(kind);
        crc_buf.extend_from_slice(data);
        out.extend_from_slice(&crc32_ieee(&crc_buf).to_be_bytes());
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    // 1x1 RGB 8-bit PNG
    let ihdr = [0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0];
    push_chunk(&mut png, b"IHDR", &ihdr);
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&[0, 0x33, 0x66, 0x99]).unwrap();
    let idat = z.finish().unwrap();
    push_chunk(&mut png, b"IDAT", &idat);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

fn minimal_valid_pdf_bytes() -> Vec<u8> {
    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");
    let off1 = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let off2 = pdf.len();
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let off3 = pdf.len();
    pdf.extend_from_slice(b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n");
    let xref_off = pdf.len();
    let xref = format!(
        "xref\n0 4\n0000000000 65535 f \n{off1:010} 00000 n \n{off2:010} 00000 n \n{off3:010} 00000 n \ntrailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n"
    );
    pdf.extend_from_slice(xref.as_bytes());
    pdf
}

fn build_zip(entries: &[(&str, &[u8], bool, bool)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, raw, deflate, corrupt_crc) in entries {
        let off = out.len() as u32;
        let mut crc = crc32_ieee(raw);
        if corrupt_crc { crc ^= 0xDEAD_BEEF; }
        let (method, comp): (u16, Vec<u8>) = if deflate {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
            enc.write_all(raw).unwrap();
            (8, enc.finish().unwrap())
        } else {
            (0, raw.to_vec())
        };
        let nb = name.as_bytes();
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(&comp);

        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        central.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(nb);
    }
    let cd_off = out.len() as u32;
    let cd_len = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[derive(Default)]
struct EpubSpec {
    chap1_pad: usize,
    chap1_corrupt_crc: bool,
    chap2_pad: usize,
    chap2_corrupt_crc: bool,
    chap2_missing_in_zip: bool,
    chap3_pad: Option<usize>,
    cover_corrupt_crc: bool,
    cover_missing_in_zip: bool,
    css_pad: usize,
    css_corrupt_crc: bool,
    css_missing_in_zip: bool,
}

fn build_chapter_xhtml(label: &str, pad_spaces: usize) -> Vec<u8> {
    let mut chap = format!("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>{label}</p>").into_bytes();
    chap.extend(std::iter::repeat_n(b' ', pad_spaces));
    chap.extend_from_slice(b"</body></html>");
    chap
}

fn build_style_css(pad_spaces: usize) -> Vec<u8> {
    let mut css = b"body { color: #111; } /* ".to_vec();
    css.extend(std::iter::repeat_n(b' ', pad_spaces));
    css.extend_from_slice(b" */");
    css
}

fn build_multi_entry_epub(spec: &EpubSpec) -> Vec<u8> {
    let container_xml = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let c3_manifest = if spec.chap3_pad.is_some() {
        r#"<item id="c3" href="chap3.xhtml" media-type="application/xhtml+xml"/>"#
    } else {
        ""
    };
    let c3_spine = if spec.chap3_pad.is_some() { r#"<itemref idref="c3"/>"# } else { "" };
    // Deliberately non-strict OPF (missing optional dc:identifier/dc:language) to verify strict(false) acceptance.
    // Includes ordinary non-spine, non-cover manifest item `style.css` for eager manifest validation coverage.
    let opf = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Shiro EPUB</dc:title><meta name="cover" content="cover-img"/></metadata><manifest><item id="c1" href="chap1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="chap2.xhtml" media-type="application/xhtml+xml"/>{c3_manifest}<item id="css1" href="style.css" media-type="text/css"/><item id="cover-img" href="cover.png" media-type="image/png" properties="cover-image"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/>{c3_spine}</spine></package>"#
    );
    let chap1 = build_chapter_xhtml("Chapter 1", spec.chap1_pad);
    let chap2 = build_chapter_xhtml("Chapter 2", spec.chap2_pad);
    let chap3 = spec.chap3_pad.map(|p| build_chapter_xhtml("Chapter 3", p));
    let style_css = build_style_css(spec.css_pad);
    let cover_png = minimal_valid_png();

    let mut entries: Vec<(&str, &[u8], bool, bool)> = vec![
        ("mimetype", b"application/epub+zip", false, false),
        ("META-INF/container.xml", container_xml, true, false),
        ("OEBPS/content.opf", opf.as_bytes(), true, false),
        ("OEBPS/chap1.xhtml", &chap1, true, spec.chap1_corrupt_crc),
    ];
    if !spec.chap2_missing_in_zip {
        entries.push(("OEBPS/chap2.xhtml", &chap2, true, spec.chap2_corrupt_crc));
    }
    if let Some(ref c3) = chap3 {
        entries.push(("OEBPS/chap3.xhtml", c3, true, false));
    }
    if !spec.css_missing_in_zip {
        entries.push(("OEBPS/style.css", &style_css, true, spec.css_corrupt_crc));
    }
    if !spec.cover_missing_in_zip {
        entries.push(("OEBPS/cover.png", &cover_png, true, spec.cover_corrupt_crc));
    }
    build_zip(&entries)
}

fn pack_container(bt: BookType, payload: &[u8]) -> (ContentHash, FileSize, Vec<u8>) {
    let sz = FileSize::try_new(payload.len() as u64).unwrap();
    let mut cur = Cursor::new(payload);
    let hash = compute_header_bound_hash(bt, sz, &mut cur).unwrap();
    let mut full = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
    full.push(BOOK_CONTAINER_VERSION_V1);
    full.push(bt.to_container_byte());
    full.extend_from_slice(hash.as_bytes());
    full.extend_from_slice(&sz.as_u64().to_be_bytes());
    full.extend_from_slice(payload);
    (hash, sz, full)
}

fn assert_staging_empty(srv: &TestServerHandle) {
    let leftover = fs::read_dir(srv.state.cas_store.staging_dir()).unwrap().count();
    assert_eq!(leftover, 0, "staging must contain zero leftover temp files");
}

#[test]
fn bounded_sink_enforces_entry_and_total_limits_with_403_policy_rejected() {
    let mut sink = BoundedSink::new(NonZeroUsize::new(64).unwrap(), NonZeroUsize::new(100).unwrap());
    sink.write_checked(&[b'a'; 64]).unwrap();
    assert_eq!(sink.entry_written(), 64);
    assert_eq!(sink.total_written(), 64);

    let err_entry = sink.write_checked(b"b").unwrap_err();
    assert!(matches!(err_entry, ServerError::CasPolicyRejected { .. }));
    assert_eq!(err_entry.http_status(), StatusCode::FORBIDDEN);
    assert_eq!(err_entry.error_code(), ErrorCode::CasPolicyRejected);

    sink.begin_next_entry();
    assert_eq!(sink.entry_written(), 0);
    sink.write_checked(&[b'c'; 36]).unwrap();
    assert_eq!(sink.total_written(), 100);

    let err_total = sink.write_checked(b"d").unwrap_err();
    assert!(matches!(err_total, ServerError::CasPolicyRejected { .. }));
    assert_eq!(err_total.http_status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn epub_pool_enforces_eager_multi_entry_crc_missing_items_cumulative_bomb_and_header_gate() {
    let tmp = TempDir::new().unwrap();
    let cas_dir = CasDir::open_or_create(tmp.path(), CasLayout::Sharded).unwrap();
    let pool = EpubParserPool::new(EpubIngestionLimits {
        max_entry_bytes: NonZeroUsize::new(32 * 1024).unwrap(),
        max_total_bytes: NonZeroUsize::new(64 * 1024).unwrap(),
        max_concurrent_parses: NonZeroUsize::new(2).unwrap(),
    });

    // 1. Valid multi-entry non-strict EPUB (chap1 + chap2 + non-spine cover.png).
    let valid = build_multi_entry_epub(&EpubSpec::default());
    let mut cur_ok = Cursor::new(&valid);
    let st_ok = StagedCasFile::stage_from_payload(&cas_dir, BookType::Epub, FileSize::try_new(valid.len() as u64).unwrap(), &mut cur_ok).unwrap();
    let ok_res = pool.validate_and_extract(st_ok.temp_path()).await.unwrap();
    assert_eq!(ok_res.header.book_type(), BookType::Epub);
    let (cover_bytes, cover_mime) = ok_res.cover_bytes.expect("cover image must be extracted");
    assert_eq!(cover_mime, "image/png");
    assert!(!cover_bytes.is_empty());

    // 2. Eager full-spine & manifest CRC-32 + missing entry checks
    // (chap2, cover-image, and ordinary non-spine/non-cover manifest resource OEBPS/style.css).
    for spec in [
        EpubSpec { chap2_corrupt_crc: true, ..EpubSpec::default() },
        EpubSpec { cover_corrupt_crc: true, ..EpubSpec::default() },
        EpubSpec { chap2_missing_in_zip: true, ..EpubSpec::default() },
        EpubSpec { cover_missing_in_zip: true, ..EpubSpec::default() },
        EpubSpec { css_corrupt_crc: true, ..EpubSpec::default() },
        EpubSpec { css_missing_in_zip: true, ..EpubSpec::default() },
    ] {
        let epub = build_multi_entry_epub(&spec);
        let mut cur = Cursor::new(&epub);
        let st = StagedCasFile::stage_from_payload(&cas_dir, BookType::Epub, FileSize::try_new(epub.len() as u64).unwrap(), &mut cur).unwrap();
        let err = pool.validate_and_extract(st.temp_path()).await.unwrap_err();
        assert!(matches!(err, ServerError::CasCorruptBook { .. }), "expected 422 CasCorruptBook, got {err:?}");
        assert_eq!(err.http_status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err.error_code(), ErrorCode::CasCorruptBook);
    }

    // 3. Single-entry ZIP bomb (> 32 KiB max_entry_bytes), covering both spine chapter and ordinary manifest CSS.
    for spec in [
        EpubSpec { chap1_pad: 96 * 1024, ..EpubSpec::default() },
        EpubSpec { css_pad: 96 * 1024, ..EpubSpec::default() },
    ] {
        let single_bomb = build_multi_entry_epub(&spec);
        assert!(single_bomb.len() < 4096, "deflated single-entry bomb should stay tiny on wire");
        let mut cur_sb = Cursor::new(&single_bomb);
        let st_sb = StagedCasFile::stage_from_payload(&cas_dir, BookType::Epub, FileSize::try_new(single_bomb.len() as u64).unwrap(), &mut cur_sb).unwrap();
        let err_sb = pool.validate_and_extract(st_sb.temp_path()).await.unwrap_err();
        assert!(matches!(err_sb, ServerError::CasPolicyRejected { .. }));
        assert_eq!(err_sb.http_status(), StatusCode::FORBIDDEN);
        assert_eq!(err_sb.error_code(), ErrorCode::CasPolicyRejected);
    }

    // 4. Cross-entry cumulative ZIP bomb: (a) 3 spine chapters x 24 KiB, (b) 2 spine chapters + manifest CSS x 24 KiB (> 64 KiB total).
    for spec in [
        EpubSpec {
            chap1_pad: 24 * 1024,
            chap2_pad: 24 * 1024,
            chap3_pad: Some(24 * 1024),
            ..EpubSpec::default()
        },
        EpubSpec {
            chap1_pad: 24 * 1024,
            chap2_pad: 24 * 1024,
            css_pad: 24 * 1024,
            ..EpubSpec::default()
        },
    ] {
        let cum_bomb = build_multi_entry_epub(&spec);
        assert!(cum_bomb.len() < 8192, "deflated cumulative bomb should stay compact on wire");
        let mut cur_cb = Cursor::new(&cum_bomb);
        let st_cb = StagedCasFile::stage_from_payload(&cas_dir, BookType::Epub, FileSize::try_new(cum_bomb.len() as u64).unwrap(), &mut cur_cb).unwrap();
        let err_cb = pool.validate_and_extract(st_cb.temp_path()).await.unwrap_err();
        assert!(matches!(err_cb, ServerError::CasPolicyRejected { .. }));
        assert_eq!(err_cb.http_status(), StatusCode::FORBIDDEN);
        assert_eq!(err_cb.error_code(), ErrorCode::CasPolicyRejected);
    }

    // 5. Rule G-3(4): Raw bare .epub without 42B .book container header MUST be hard rejected.
    let bare_epub_path = tmp.path().join("raw-no-header.epub");
    fs::write(&bare_epub_path, &valid).unwrap();
    let err_raw = pool.validate_and_extract(&bare_epub_path).await.unwrap_err();
    assert!(
        matches!(err_raw, ServerError::Container(_) | ServerError::CasCorruptBook { .. } | ServerError::BadRequest { .. }),
        "bare .epub without 42B header must be rejected, got {err_raw:?}",
    );
}

#[tokio::test]
async fn http_put_cas_blob_enforces_epub_pdf_tracks_covers_and_zero_staging_residue() {
    let tmp = TempDir::new().unwrap();
    let mut cfg = (*test_server_config(tmp.path().to_path_buf(), default_raw_cfg())).clone();
    cfg.epub_limits = EpubIngestionLimits {
        max_entry_bytes: NonZeroUsize::new(32 * 1024).unwrap(),
        max_total_bytes: NonZeroUsize::new(64 * 1024).unwrap(),
        max_concurrent_parses: NonZeroUsize::new(2).unwrap(),
    };
    let cfg = Arc::new(cfg);
    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;
    let jwt = sign_user_jwt(&cfg, srv.server_id, user_id(1), device_id(1), session_id(1), 1_700_000_000_000);
    let http = reqwest::Client::new();

    // §1.5.1: PUT /cas/blobs/{hash} MUST reject missing, malformed, and expired Bearer JWTs with
    // 401 Unauthorized before touching CasRegistry or leaving any residue in staging.
    let (valid_h, valid_sz, valid_body) = pack_container(BookType::Epub, &build_multi_entry_epub(&EpubSpec::default()));
    let valid_put_url = format!("{}/cas/blobs/{}", srv.base_url, valid_h.to_hex());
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
    let put_unauth = http.put(&valid_put_url).body(valid_body.clone()).send().await.unwrap();
    assert_eq!(put_unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert!(srv.state.cas_store.registry().lookup(valid_h).is_none());
    assert_staging_empty(&srv);

    let put_bad_jwt = http.put(&valid_put_url).bearer_auth("not-a-valid-jwt").body(valid_body.clone()).send().await.unwrap();
    assert_eq!(put_bad_jwt.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert!(srv.state.cas_store.registry().lookup(valid_h).is_none());
    assert_staging_empty(&srv);

    let put_expired_jwt = http.put(&valid_put_url).bearer_auth(&expired_jwt).body(valid_body.clone()).send().await.unwrap();
    assert_eq!(put_expired_jwt.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert!(srv.state.cas_store.registry().lookup(valid_h).is_none());
    assert_staging_empty(&srv);

    // 400 Bad Request on URL hash / body header mismatch + 0 staging residue.
    let wrong_h = ContentHash::from_bytes([0x99u8; 32]);
    let r400 = http.put(format!("{}/cas/blobs/{}", srv.base_url, wrong_h.to_hex())).bearer_auth(&jwt).body(valid_body.clone()).send().await.unwrap();
    assert_eq!(r400.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_staging_empty(&srv);

    // 403 Forbidden on ZIP bombs: (a) 3-chapter cumulative bomb, (b) ordinary manifest CSS single-entry bomb,
    // and (c) 2 chapters + ordinary manifest CSS cumulative bomb — all must leave CasRegistry & staging clean.
    for spec in [
        EpubSpec {
            chap1_pad: 24 * 1024,
            chap2_pad: 24 * 1024,
            chap3_pad: Some(24 * 1024),
            ..EpubSpec::default()
        },
        EpubSpec {
            css_pad: 96 * 1024,
            ..EpubSpec::default()
        },
        EpubSpec {
            chap1_pad: 24 * 1024,
            chap2_pad: 24 * 1024,
            css_pad: 24 * 1024,
            ..EpubSpec::default()
        },
    ] {
        let (bomb_h, _, bomb_body) = pack_container(BookType::Epub, &build_multi_entry_epub(&spec));
        let r403 = http.put(format!("{}/cas/blobs/{}", srv.base_url, bomb_h.to_hex())).bearer_auth(&jwt).body(bomb_body).send().await.unwrap();
        assert_eq!(r403.status(), reqwest::StatusCode::FORBIDDEN);
        let dto403: HttpErrorResponseDto = r403.json().await.unwrap();
        assert_eq!(dto403.code, ErrorCode::CasPolicyRejected);
        assert!(srv.state.cas_store.registry().lookup(bomb_h).is_none());
        assert_staging_empty(&srv);
    }

    // 422 Unprocessable Entity on chap2, non-spine cover, and ordinary manifest CSS CRC corruption / missing entry + 0 staging residue.
    for spec in [
        EpubSpec { chap2_corrupt_crc: true, ..EpubSpec::default() },
        EpubSpec { cover_corrupt_crc: true, ..EpubSpec::default() },
        EpubSpec { chap2_missing_in_zip: true, ..EpubSpec::default() },
        EpubSpec { css_corrupt_crc: true, ..EpubSpec::default() },
        EpubSpec { css_missing_in_zip: true, ..EpubSpec::default() },
    ] {
        let (bad_h, _, bad_body) = pack_container(BookType::Epub, &build_multi_entry_epub(&spec));
        let r422 = http.put(format!("{}/cas/blobs/{}", srv.base_url, bad_h.to_hex())).bearer_auth(&jwt).body(bad_body).send().await.unwrap();
        assert_eq!(r422.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
        let dto422: HttpErrorResponseDto = r422.json().await.unwrap();
        assert_eq!(dto422.code, ErrorCode::CasCorruptBook);
        assert!(srv.state.cas_store.registry().lookup(bad_h).is_none());
        assert_staging_empty(&srv);
    }

    // 201 Created on valid EPUB with cover, then 200 OK on idempotent re-PUT + GET /cas/covers/{hash} 200 OK.
    let ok_url = format!("{}/cas/blobs/{}", srv.base_url, valid_h.to_hex());
    let r201 = http.put(&ok_url).bearer_auth(&jwt).body(valid_body.clone()).send().await.unwrap();
    assert_eq!(r201.status(), reqwest::StatusCode::CREATED);
    let dto: CasUploadResponseDto = r201.json().await.unwrap();
    assert_eq!(dto.file_hash, valid_h);
    assert_eq!(dto.book_type, BookType::Epub);
    assert_eq!(dto.payload_size, valid_sz);
    assert_eq!(srv.state.cas_store.registry().lookup(valid_h), Some((BookType::Epub, valid_sz)));
    assert_staging_empty(&srv);

    let r200_idem = http.put(&ok_url).bearer_auth(&jwt).body(valid_body).send().await.unwrap();
    assert_eq!(r200_idem.status(), reqwest::StatusCode::OK);
    assert_staging_empty(&srv);

    assert!(srv.state.cas_store.read_derived_cover(valid_h).unwrap().is_some());
    let cover_resp = http.get(format!("{}/cas/covers/{}", srv.base_url, valid_h.to_hex())).bearer_auth(&jwt).send().await.unwrap();
    assert_eq!(cover_resp.status(), reqwest::StatusCode::OK);
    assert!(cover_resp.headers().get(reqwest::header::CONTENT_TYPE).unwrap().to_str().unwrap().contains("image/png"));
    assert!(!cover_resp.bytes().await.unwrap().is_empty());

    // PDF track: corrupt PDF -> 422 CasCorruptBook, valid PDF -> 201 Created -> 200 OK, always 0 staging residue.
    let (bad_pdf_h, _, bad_pdf_body) = pack_container(BookType::Pdf, b"%PDF-1.4\ncorrupted-not-a-valid-xref");
    let pdf_422 = http.put(format!("{}/cas/blobs/{}", srv.base_url, bad_pdf_h.to_hex())).bearer_auth(&jwt).body(bad_pdf_body).send().await.unwrap();
    assert_eq!(pdf_422.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let pdf_err: HttpErrorResponseDto = pdf_422.json().await.unwrap();
    assert_eq!(pdf_err.code, ErrorCode::CasCorruptBook);
    assert!(srv.state.cas_store.registry().lookup(bad_pdf_h).is_none());
    assert_staging_empty(&srv);

    let (pdf_h, pdf_sz, pdf_body) = pack_container(BookType::Pdf, &minimal_valid_pdf_bytes());
    let pdf_url = format!("{}/cas/blobs/{}", srv.base_url, pdf_h.to_hex());
    let pdf_201 = http.put(&pdf_url).bearer_auth(&jwt).body(pdf_body.clone()).send().await.unwrap();
    assert_eq!(pdf_201.status(), reqwest::StatusCode::CREATED);
    let pdf_dto: CasUploadResponseDto = pdf_201.json().await.unwrap();
    assert_eq!(pdf_dto.file_hash, pdf_h);
    assert_eq!(pdf_dto.book_type, BookType::Pdf);
    assert_eq!(pdf_dto.payload_size, pdf_sz);
    assert_eq!(srv.state.cas_store.registry().lookup(pdf_h), Some((BookType::Pdf, pdf_sz)));
    assert_staging_empty(&srv);

    let pdf_200 = http.put(&pdf_url).bearer_auth(&jwt).body(pdf_body).send().await.unwrap();
    assert_eq!(pdf_200.status(), reqwest::StatusCode::OK);
    assert_staging_empty(&srv);

    srv.shutdown().await;
}
