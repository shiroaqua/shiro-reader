mod support;

use std::{collections::BTreeMap, fs, io::Cursor, sync::Arc};

use futures_util::future::join_all;
use shiro_error_catalog::{AppLocale, ErrorCode};
use shiro_reader_client_lib::{
    config::PlatformCapabilities,
    dto::StartupPhase,
    reader_config::{ReaderProfilePatchDto, ReaderSurfacePreset, ReaderTypographyPatchDto},
    runtime::ClientRuntime,
};
use support::{
    RecordingSink, ZipMethod, build_zip, epub_container_xml, epub_package_opf, smoke_cover_epub,
    smoke_pattern_pdf, xhtml_chapter,
};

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
    .await;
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

    // 4. Archiving epub_book evicts active session; file-backed open remains available until purge.
    rt.archive_books(vec![epub_book.id.clone()]).await.unwrap();
    let evicted_err = rt
        .read_epub_entry(opened.session_id, "mimetype")
        .await
        .unwrap_err();
    assert_eq!(evicted_err.code, ErrorCode::ReaderSessionNotFound.code());
    let reopened_archived = rt.open_epub(epub_book.id.clone()).await.unwrap();
    rt.purge_archived_books(vec![epub_book.id.clone()])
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

    // Also verify purge_archived_books evicts any remaining active session after archive/restore check.
    let epub_again = rt
        .import_stream("op-4", "SmokePerm.epub", Cursor::new(epub_bytes), None, None)
        .await
        .unwrap();
    let perm_opened = rt.open_epub(epub_again.id.clone()).await.unwrap();
    rt.archive_books(vec![epub_again.id.clone()]).await.unwrap();
    rt.purge_archived_books(vec![epub_again.id]).await.unwrap();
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

    // Even when settings.json is corrupted (StartupFailed), reader-settings.json works and
    // persists independently across restarts.
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(config_dir.join("settings.json"), b"{ corrupted settings").unwrap();

    let rt = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(app_root.path().join("library")),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;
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
    drop(rt);

    fs::remove_file(config_dir.join("settings.json")).unwrap();
    let reloaded = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(app_root.path().join("library")),
        AppLocale::Zh,
        None,
        sink,
    )
    .await;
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
    let reset = reloaded.reset_reader_book_override(book_hash).unwrap();
    assert!(reset.book_overrides.is_empty());
    reloaded.shutdown().await;
}

#[tokio::test]
async fn validate_reader_open_target_checks_readiness_uuid_and_normalizes_hash() {
    let app_root = tempfile::tempdir().unwrap();
    let config_dir = app_root.path().join("config");
    let lib_dir = app_root.path().join("library");
    let sink = Arc::new(RecordingSink::default());

    fs::create_dir_all(&config_dir).unwrap();
    fs::write(config_dir.join("settings.json"), b"{ invalid json").unwrap();

    let rt = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(lib_dir),
        AppLocale::En,
        None,
        sink,
    )
    .await;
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

    // 2. Recover via reset_corrupted_settings -> StartupPhase::Ready
    let reset = rt.reset_corrupted_settings().await.unwrap();
    assert_eq!(reset.phase, StartupPhase::Ready);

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
async fn missing_local_book_file_distinguishes_2109_not_downloaded_vs_2105_not_found() {
    use shiro_core::{
        application::library::book::commands::BookCommand,
        domain::library::book::value_objects::BookType,
    };

    let app_root = tempfile::tempdir().unwrap();
    let config_dir = app_root.path().join("config");
    let lib_dir = app_root.path().join("library");
    let sink = Arc::new(RecordingSink::default());

    let rt = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(lib_dir),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;
    let lib = rt.debug_ready_library().expect("ready library");

    let cloud_id = uuid::Uuid::now_v7().to_string();
    let epub_bytes = smoke_cover_epub();
    let epub_hash = blake3::hash(&epub_bytes).to_hex().to_string();
    lib.book_command_service()
        .execute(BookCommand::RegisterCloud {
            id: cloud_id.clone(),
            title: "Cloud Only EPUB".to_owned(),
            file_hash: epub_hash.clone(),
            book_type: BookType::EPUB,
            file_size: epub_bytes.len() as u64,
            page_count: None,
            group_id: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .unwrap();

    // 1. Undownloaded CloudSynced book returns 2109 (BookFileNotDownloaded) on open_epub and
    //    attach_or_open_epub, while archive/restore succeed without requiring a local file.
    for err in [
        rt.open_epub(cloud_id.clone()).await.unwrap_err(),
        rt.attach_or_open_epub(cloud_id.clone(), None)
            .await
            .unwrap_err(),
    ] {
        assert_eq!(err.code, 2109);
        assert_eq!(err.code, ErrorCode::BookFileNotDownloaded.code());
    }
    rt.archive_books(vec![cloud_id.clone()]).await.unwrap();
    rt.restore_books(vec![cloud_id.clone()]).await.unwrap();

    // 2. LocalOnly book missing physical file returns 2105 (BookFileNotFound).
    let local_missing_id = uuid::Uuid::now_v7().to_string();
    let other_hash = blake3::hash(b"missing-local-epub").to_hex().to_string();
    lib.book_command_service()
        .execute(BookCommand::RegisterCloud {
            id: local_missing_id.clone(),
            title: "Broken Local EPUB".to_owned(),
            file_hash: other_hash,
            book_type: BookType::EPUB,
            file_size: 1024,
            page_count: None,
            group_id: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .unwrap();
    lib.book_command_service()
        .execute(BookCommand::MarkLocalOnly {
            id: local_missing_id.clone(),
        })
        .await
        .unwrap();

    for err in [
        rt.open_epub(local_missing_id.clone()).await.unwrap_err(),
        rt.attach_or_open_epub(local_missing_id.clone(), None)
            .await
            .unwrap_err(),
    ] {
        assert_eq!(err.code, 2105);
        assert_eq!(err.code, ErrorCode::BookFileNotFound.code());
    }

    // 3. Uploading the physical .book file flips cloud_id to downloaded so open_epub succeeds.
    lib.book_file_service()
        .upload_book_file(
            epub_hash,
            epub_bytes.len() as u64,
            Cursor::new(epub_bytes),
        )
        .await
        .unwrap();
    let opened = rt.open_epub(cloud_id).await.unwrap();
    assert_eq!(
        rt.read_epub_entry(opened.session_id, "mimetype")
            .await
            .unwrap()
            .as_ref(),
        b"application/epub+zip"
    );
    rt.close_epub(opened.session_id).await.unwrap();
    drop(lib);
    rt.shutdown().await;
}
