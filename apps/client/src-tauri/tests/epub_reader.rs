#![cfg(test)]

mod support;

use std::{collections::BTreeMap, fs, io::Cursor, sync::Arc};

use futures_util::future::join_all;
use domain::{BookId, BookType, CommandId, ContentHash, FileSize};
use error_catalog::{AppLocale, ErrorCode};
use shiro_reader_client_lib::{
    config::PlatformCapabilities,
    dto::StartupPhase,
    reader_config::{ReaderProfilePatchDto, ReaderSurfacePreset, ReaderTypographyPatchDto},
    runtime::ClientRuntime,
};
use support::{
    RecordingSink, ZipMethod, build_zip, epub_container_xml, epub_package_opf, smoke_cover_epub,
    smoke_pattern_pdf, snapshot_bookshelf, xhtml_chapter,
};
use uuid::Uuid;

/// Builds a valid multi-chunk EPUB (> 320 KiB) with stored `mimetype` + deflated container/OPF/chapters.
fn build_multi_chunk_epub() -> (Vec<u8>, BTreeMap<String, Vec<u8>>) {
    let container_xml = epub_container_xml("OEBPS/content.opf");
    let content_opf = epub_package_opf("multi-chunk-test", "Multi Chunk EPUB", Some("large.bin"));
    let chapter1 = xhtml_chapter("Chunked");
    let large_blob: Vec<u8> = (0..(340 * 1024))
        .map(|i| ((i * 73 + 19) % 251) as u8)
        .collect();

    let mut files = BTreeMap::new();
    files.insert("mimetype".to_owned(), b"application/epub+zip".to_vec());
    files.insert("META-INF/container.xml".to_owned(), container_xml);
    files.insert("OEBPS/content.opf".to_owned(), content_opf);
    files.insert("OEBPS/chapter1.xhtml".to_owned(), chapter1);
    files.insert("OEBPS/large.bin".to_owned(), large_blob);

    // Order `mimetype` first (stored), remaining entries deflated/stored so total ZIP > 340 KiB.
    let ordered_keys = [
        ("mimetype", ZipMethod::Stored),
        ("META-INF/container.xml", ZipMethod::Deflated),
        ("OEBPS/content.opf", ZipMethod::Deflated),
        ("OEBPS/chapter1.xhtml", ZipMethod::Deflated),
        ("OEBPS/large.bin", ZipMethod::Stored),
    ];
    let entries: Vec<(&str, &[u8], ZipMethod)> = ordered_keys
        .iter()
        .map(|&(name, method)| (name, files[name].as_slice(), method))
        .collect();
    let out = build_zip(&entries);

    (out, files)
}

#[tokio::test]
async fn local_epub_reader_reads_entries_blocks_pdf_evicts_deleted_and_enforces_lru_session_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_dir = tmp.path().join("library");
    let sink = Arc::new(RecordingSink::default());

    let rt = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(lib_dir),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await
    .unwrap();
    assert_eq!(rt.bootstrap_state().phase, StartupPhase::Ready);

    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();
    let (multi_epub_bytes, multi_expected) = build_multi_chunk_epub();

    let epub_book = rt
        .import_stream("op-1", "Smoke.epub", Cursor::new(epub_bytes.clone()), None, None)
        .await
        .unwrap();
    let pdf_book = rt
        .import_stream("op-2", "Pattern.pdf", Cursor::new(pdf_bytes), None, None)
        .await
        .unwrap();
    let multi_book = rt
        .import_stream(
            "op-3",
            "MultiChunk.epub",
            Cursor::new(multi_epub_bytes),
            None,
            None,
        )
        .await
        .unwrap();

    // 1. Open smoke_cover.epub and concurrently read every entry + verify navigation forwarding.
    let local_nav = rt.get_book_navigation(epub_book.id.clone()).await.unwrap();
    assert!(!local_nav.linear_units.is_empty());
    let opened = rt.open_epub(epub_book.id.clone()).await.unwrap();
    assert_eq!(opened.book_id, epub_book.id);
    assert_eq!(opened.file_size, epub_bytes.len() as u64);
    assert!(!opened.entries.is_empty());

    let entry_reads = join_all(opened.entries.iter().map(|(path, expected_len)| {
        let rt = &rt;
        let session_id = opened.session_id;
        let path = path.clone();
        let expected_len = *expected_len;
        async move {
            let bytes = rt.read_epub_entry(session_id, &path).await.unwrap();
            assert_eq!(bytes.len() as u64, expected_len, "entry length for {path}");
            (path, bytes)
        }
    }))
    .await;
    let map: BTreeMap<String, _> = entry_reads.into_iter().collect();
    assert_eq!(map["mimetype"].as_ref(), b"application/epub+zip");
    assert!(
        std::str::from_utf8(&map["META-INF/container.xml"])
            .unwrap()
            .contains("rootfile")
    );

    // Also verify attach_or_open_epub reuses live session O(1) for the same book
    // and transparently reopens on mismatched book_id or missing session.
    let attached_same = rt
        .attach_or_open_epub(epub_book.id.clone(), Some(opened.session_id))
        .await
        .unwrap();
    assert_eq!(attached_same.session_id, opened.session_id);
    assert_eq!(attached_same.entries, opened.entries);

    let fallback_mismatch = rt
        .attach_or_open_epub(multi_book.id.clone(), Some(opened.session_id))
        .await
        .unwrap();
    assert_ne!(fallback_mismatch.session_id, opened.session_id);
    assert_eq!(fallback_mismatch.book_id, multi_book.id);
    let closed_sid = fallback_mismatch.session_id;
    rt.close_epub(closed_sid).await.unwrap();

    // Attaching with a closed/evicted session_id transparently reopens a fresh live session.
    let reopened_after_close = rt
        .attach_or_open_epub(multi_book.id.clone(), Some(closed_sid))
        .await
        .unwrap();
    assert_ne!(reopened_after_close.session_id, closed_sid);
    assert_eq!(reopened_after_close.book_id, multi_book.id);
    assert_eq!(
        rt.read_epub_entry(reopened_after_close.session_id, "mimetype")
            .await
            .unwrap()
            .as_ref(),
        b"application/epub+zip"
    );
    rt.close_epub(reopened_after_close.session_id).await.unwrap();

    // Attaching with None opens a fresh live session cleanly.
    let opened_from_none = rt
        .attach_or_open_epub(multi_book.id.clone(), None)
        .await
        .unwrap();
    assert_eq!(opened_from_none.book_id, multi_book.id);
    rt.close_epub(opened_from_none.session_id).await.unwrap();

    // Also verify multi-chunk EPUB matches every original entry byte-for-byte.
    let opened_multi = rt.open_epub(multi_book.id.clone()).await.unwrap();
    for (path, expected) in &multi_expected {
        let got = rt
            .read_epub_entry(opened_multi.session_id, path)
            .await
            .unwrap();
        assert_eq!(got.as_ref(), expected.as_slice(), "mismatch for {path}");
    }

    // 2. Non-EPUB (PDF) is rejected with ReaderUnsupportedFormat, and invalid BookId is rejected upfront.
    sink.clear_errors();
    let pdf_err = rt.open_epub(pdf_book.id.clone()).await.unwrap_err();
    assert_eq!(pdf_err.code, ErrorCode::ReaderUnsupportedFormat.code());
    assert_eq!(sink.error_count(), 1);
    for invalid_id in ["", "not-a-uuid", "foo/bar", "../../../healthz?"] {
        let id_err = rt.open_epub(invalid_id.to_owned()).await.unwrap_err();
        assert_eq!(
            id_err.code,
            ErrorCode::BookInvalidId.code(),
            "expected BookInvalidId for {invalid_id:?}"
        );
    }

    // 3. Missing entry error is command-only (no global error event emitted).
    sink.clear_errors();
    let miss_err = rt
        .read_epub_entry(opened.session_id, "missing/chapter.xhtml")
        .await
        .unwrap_err();
    assert_eq!(miss_err.code, ErrorCode::ReaderEntryNotFound.code());
    assert_eq!(sink.error_count(), 0);

    // 4. Rule G-9(3): archiving epub_book triggers BookEvictionHandler to evict the active
    //    session and hides it from the default bookshelf, while underlying metadata writes
    //    and file-backed open remain allowed until hard deletion (purge).
    let epub_book_id =
        BookId::from_uuid(Uuid::parse_str(&epub_book.id).expect("epub_book uuid"));
    rt.archive_books_with_cmd(
        CommandId::from_uuid(Uuid::now_v7()),
        vec![epub_book_id],
        true,
    )
    .await
    .unwrap();
    let evicted_err = rt
        .read_epub_entry(opened.session_id, "mimetype")
        .await
        .unwrap_err();
    assert_eq!(evicted_err.code, ErrorCode::ReaderSessionNotFound.code());
    assert!(
        !snapshot_bookshelf(&rt)
            .await
            .iter()
            .any(|book| book.id == epub_book.id)
    );
    assert!(
        rt.resolve_reader_book_open_info(epub_book_id)
            .await
            .unwrap()
            .is_archived
    );
    rt.rename_book_with_cmd(
        CommandId::from_uuid(Uuid::now_v7()),
        epub_book_id,
        "Archived Smoke".to_owned(),
    )
    .await
    .unwrap();
    let reopened_archived = rt.open_epub(epub_book.id.clone()).await.unwrap();
    rt.purge_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![epub_book_id])
        .await
        .unwrap();
    assert_eq!(
        rt.read_epub_entry(reopened_archived.session_id, "mimetype")
            .await
            .unwrap_err()
            .code,
        ErrorCode::ReaderSessionNotFound.code()
    );
    let reopen_purged_err = rt.open_epub(epub_book.id.clone()).await.unwrap_err();
    assert_eq!(reopen_purged_err.code, ErrorCode::BookNotFound.code());

    // Also verify purge_books_with_cmd evicts any remaining active session after archive/restore check.
    let epub_again = rt
        .import_stream("op-4", "SmokePerm.epub", Cursor::new(epub_bytes), None, None)
        .await
        .unwrap();
    let epub_again_id =
        BookId::from_uuid(Uuid::parse_str(&epub_again.id).expect("epub_again uuid"));
    let perm_opened = rt.open_epub(epub_again.id.clone()).await.unwrap();
    rt.archive_books_with_cmd(
        CommandId::from_uuid(Uuid::now_v7()),
        vec![epub_again_id],
        true,
    )
    .await
    .unwrap();
    rt.purge_books_with_cmd(CommandId::from_uuid(Uuid::now_v7()), vec![epub_again_id])
        .await
        .unwrap();
    assert_eq!(
        rt.read_epub_entry(perm_opened.session_id, "mimetype")
            .await
            .unwrap_err()
            .code,
        ErrorCode::ReaderSessionNotFound.code()
    );

    // 5. close_epub is idempotent.
    rt.close_epub(opened_multi.session_id).await.unwrap();
    rt.close_epub(opened_multi.session_id).await.unwrap();
    assert_eq!(
        rt.read_epub_entry(opened_multi.session_id, "mimetype")
            .await
            .unwrap_err()
            .code,
        ErrorCode::ReaderSessionNotFound.code()
    );

    // 6. Opening > MAX_OPEN_SESSIONS (8) evicts the least-recently-accessed session.
    let mut sessions = Vec::new();
    for _ in 0..8 {
        sessions.push(rt.open_epub(multi_book.id.clone()).await.unwrap().session_id);
    }
    // Touch sessions[0] so sessions[1] becomes least recently accessed.
    rt.read_epub_entry(sessions[0], "mimetype").await.unwrap();
    let ninth = rt.open_epub(multi_book.id.clone()).await.unwrap().session_id;

    assert!(rt.read_epub_entry(sessions[0], "mimetype").await.is_ok());
    assert_eq!(
        rt.read_epub_entry(sessions[1], "mimetype")
            .await
            .unwrap_err()
            .code,
        ErrorCode::ReaderSessionNotFound.code()
    );
    assert!(rt.read_epub_entry(ninth, "mimetype").await.is_ok());

    rt.shutdown().await;
}

#[tokio::test]
async fn reader_settings_persist_independently_before_setup_and_across_restart() {
    let app_root = tempfile::tempdir().unwrap();
    let config_dir = app_root.path().join("config");
    let sink = Arc::new(RecordingSink::default());

    // Even when workspace startup fails (StartupFailed), reader/common.toml and
    // reader/<book_hash>.toml work and persist independently across restarts.
    let broken_lib = app_root.path().join("broken_library");
    fs::write(&broken_lib, b"not-a-directory").unwrap();

    let rt = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(broken_lib),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await
    .unwrap();
    assert_eq!(rt.bootstrap_state().phase, StartupPhase::StartupFailed);

    let mut next_global = rt.get_reader_settings().global;
    next_global.appearance.surface = ReaderSurfacePreset::SepiaWarm;
    next_global.typography.font_size_px = 24.0;
    let updated = rt
        .update_reader_global_settings(next_global.clone())
        .unwrap();
    assert_eq!(updated.global, next_global);

    let book_hash = blake3::hash(b"independent-reader-book")
        .to_hex()
        .to_string();
    rt.set_reader_book_override(
        book_hash.clone(),
        ReaderProfilePatchDto {
            typography: Some(ReaderTypographyPatchDto {
                line_height: Some(1.9),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(config_dir.join("reader/common.toml").is_file());
    assert!(config_dir.join(format!("reader/{book_hash}.toml")).is_file());
    drop(rt);

    fs::remove_file(config_dir.join("settings.toml")).unwrap();
    let reloaded = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(app_root.path().join("library")),
        AppLocale::Zh,
        None,
        sink,
    )
    .await
    .unwrap();
    assert_eq!(reloaded.bootstrap_state().phase, StartupPhase::Ready);
    let reloaded_snap = reloaded.get_reader_settings();
    assert_eq!(reloaded_snap.global, next_global);
    assert_eq!(
        reloaded_snap
            .book_overrides
            .get(&book_hash)
            .and_then(|p| p.typography.as_ref())
            .and_then(|t| t.line_height),
        Some(1.9)
    );
    let reset = reloaded.reset_reader_book_override(book_hash.clone()).unwrap();
    assert!(reset.book_overrides.is_empty());
    assert!(!config_dir.join(format!("reader/{book_hash}.toml")).exists());
    reloaded.shutdown().await;
}

#[tokio::test]
async fn validate_reader_open_target_checks_readiness_uuid_and_normalizes_hash() {
    let app_root = tempfile::tempdir().unwrap();
    let config_dir = app_root.path().join("config");
    let lib_dir = app_root.path().join("library");
    let sink = Arc::new(RecordingSink::default());

    let broken_lib = app_root.path().join("broken_library");
    fs::write(&broken_lib, b"not-a-directory").unwrap();

    let rt = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(broken_lib),
        AppLocale::En,
        None,
        sink,
    )
    .await
    .unwrap();
    assert_eq!(rt.bootstrap_state().phase, StartupPhase::StartupFailed);

    let valid_id = uuid::Uuid::new_v4().to_string();
    let upper_hash = blake3::hash(b"target-book")
        .to_hex()
        .to_string()
        .to_uppercase();

    // 1. StartupFailed -> both validate_reader_open_target and open_epub reject with RuntimeNotReady
    assert_eq!(
        rt.validate_reader_open_target(&valid_id, Some(&upper_hash))
            .unwrap_err()
            .code,
        ErrorCode::RuntimeNotReady.code()
    );
    assert_eq!(
        rt.open_epub(valid_id.clone()).await.unwrap_err().code,
        ErrorCode::RuntimeNotReady.code()
    );

    // 2. Recover via repair_local_library_root -> StartupPhase::Ready
    let repaired = rt.repair_local_library_root(lib_dir).await.unwrap();
    assert_eq!(repaired.phase, StartupPhase::Ready);

    // Invalid book_id -> rejected
    assert_eq!(
        rt.validate_reader_open_target("not-a-uuid", Some(&upper_hash))
            .unwrap_err()
            .code,
        ErrorCode::BookInvalidId.code()
    );

    // Invalid hash -> rejected with BookFileInvalidHashFormat
    assert_eq!(
        rt.validate_reader_open_target(&valid_id, Some("not-a-blake3-hash"))
            .unwrap_err()
            .code,
        ErrorCode::BookFileInvalidHashFormat.code()
    );

    // Valid id + uppercase hash -> normalized lowercase
    let normalized = rt
        .validate_reader_open_target(&valid_id, Some(&upper_hash))
        .unwrap();
    assert_eq!(
        normalized.as_deref(),
        Some(upper_hash.to_lowercase().as_str())
    );
    rt.shutdown().await;
}

#[tokio::test]
async fn missing_local_book_file_returns_2105_not_found() {
    let app_root = tempfile::tempdir().unwrap();
    let config_dir = app_root.path().join("config");
    let lib_dir = app_root.path().join("library");
    let sink = Arc::new(RecordingSink::default());

    let rt = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(lib_dir.clone()),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await
    .unwrap();

    let epub_bytes = smoke_cover_epub();
    let imported = rt
        .import_stream(
            "op-missing-file",
            "MissingLocal.epub",
            Cursor::new(epub_bytes.clone()),
            None,
            None,
        )
        .await
        .unwrap();
    let book_id = imported.id;
    let epub_hash = imported.file_hash;
    let epub_content_hash = ContentHash::parse_hex(&epub_hash).unwrap();
    let container_path = rt
        .cas_store()
        .expect("cas store")
        .container_path(epub_content_hash);
    rt.shutdown().await;

    // Delete the physical 42B header-bound .book container from disk before re-opening the library.
    assert_eq!(
        fs::metadata(&container_path).unwrap().len(),
        42 + epub_bytes.len() as u64
    );
    fs::remove_file(&container_path).unwrap();

    let rt = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(lib_dir),
        AppLocale::En,
        None,
        sink,
    )
    .await
    .unwrap();

    // 1. Missing physical file returns 2105 (BookFileNotFound) on open_epub and
    //    attach_or_open_epub, while archive/restore succeed without requiring a local file.
    for err in [
        rt.open_epub(book_id.clone()).await.unwrap_err(),
        rt.attach_or_open_epub(book_id.clone(), None)
            .await
            .unwrap_err(),
    ] {
        assert_eq!(err.code, 2105);
        assert_eq!(err.code, ErrorCode::BookFileNotFound.code());
    }
    let parsed_book_id = BookId::from_uuid(Uuid::parse_str(&book_id).expect("book uuid"));
    rt.archive_books_with_cmd(
        CommandId::from_uuid(Uuid::now_v7()),
        vec![parsed_book_id],
        true,
    )
    .await
    .unwrap();
    rt.archive_books_with_cmd(
        CommandId::from_uuid(Uuid::now_v7()),
        vec![parsed_book_id],
        false,
    )
    .await
    .unwrap();

    // 2. Re-importing the physical 42B header-bound .book container restores bounded
    //    [42..42+size) ContainerPayloadReader access and allows open_epub to succeed again.
    let cas = rt.cas_store().expect("cas store");
    cas.import_payload_fsync(
        BookType::Epub,
        FileSize::try_new(epub_bytes.len() as u64).unwrap(),
        &mut Cursor::new(epub_bytes.clone()),
    )
    .unwrap();
    assert_eq!(
        fs::metadata(&container_path).unwrap().len(),
        42 + epub_bytes.len() as u64
    );
    let (header, mut payload_reader) = cas.open_payload_reader_lazy(epub_content_hash).unwrap();
    assert_eq!(header.book_type(), BookType::Epub);
    assert_eq!(header.content_hash(), epub_content_hash);
    assert_eq!(header.payload_size().as_u64(), epub_bytes.len() as u64);
    assert_eq!(
        payload_reader.payload_size().as_u64(),
        epub_bytes.len() as u64
    );
    let mut zip_magic = [0u8; 4];
    payload_reader.read_exact_at(0, &mut zip_magic).unwrap();
    assert_eq!(&zip_magic, b"PK\x03\x04");
    let opened = rt.open_epub(book_id).await.unwrap();
    assert_eq!(
        rt.read_epub_entry(opened.session_id, "mimetype")
            .await
            .unwrap()
            .as_ref(),
        b"application/epub+zip"
    );
    rt.close_epub(opened.session_id).await.unwrap();
    drop(cas);
    rt.shutdown().await;
}
