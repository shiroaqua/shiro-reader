use std::{
    collections::HashMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use flate2::Crc;
use shiro_error_catalog::{AppLocale, ErrorCode, ErrorEventPayload};
use shiro_reader_client_lib::{
    config::{AppTheme, ConfigStore, PlatformCapabilities},
    dto::{
        BootstrapStateDto, ImportActiveStage, ImportPanelSnapshotDto, ImportSessionStatsDto,
        ImportTaskStatusDto, UpdateSettingsRequest,
    },
    error_sink::ErrorSink,
    import_manager::{
        BoxedImportReader, EnqueueImportItem, ImportSourceLocator, ImportSourceOpener,
        OpenImportSourceFuture,
    },
    runtime::ClientRuntime,
};
use tokio::{
    io::AsyncWriteExt,
    sync::{Barrier, Notify},
    time::Instant,
};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("workspace root")
        .to_path_buf()
}

fn desktop_caps(default_root: PathBuf) -> PlatformCapabilities {
    PlatformCapabilities {
        can_pick_library_dir: true,
        can_configure_log_level: true,
        can_import_books: true,
        retain_completed_imports: false,
        default_library_root: default_root,
        cover_url_base: "http://shiro-cover.localhost/book/".to_owned(),
        font_url_base: "shiro-font://localhost/font/".to_owned(),
        can_enumerate_system_fonts: true,
    }
}

fn android_caps(private_root: PathBuf) -> PlatformCapabilities {
    PlatformCapabilities {
        can_pick_library_dir: false,
        can_configure_log_level: false,
        can_import_books: true,
        retain_completed_imports: true,
        default_library_root: private_root,
        cover_url_base: "http://shiro-cover.localhost/book/".to_owned(),
        font_url_base: "http://shiro-font.localhost/font/".to_owned(),
        can_enumerate_system_fonts: false,
    }
}

fn unsupported_platform_caps(private_root: PathBuf) -> PlatformCapabilities {
    PlatformCapabilities {
        can_pick_library_dir: false,
        can_configure_log_level: false,
        can_import_books: false,
        retain_completed_imports: false,
        default_library_root: private_root,
        cover_url_base: "http://shiro-cover.localhost/book/".to_owned(),
        font_url_base: "shiro-font://localhost/font/".to_owned(),
        can_enumerate_system_fonts: true,
    }
}

fn sample_epub_bytes() -> Vec<u8> {
    fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub"))
        .expect("sample_document.epub")
}

fn sample_pdf_bytes() -> Vec<u8> {
    fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_pattern.pdf"))
        .expect("smoke_pattern.pdf")
}

/// Builds a valid uncompressed EPUB of arbitrary size so `store_staged_file` performs many
/// cooperative `tokio::fs` chunk reads/writes during `ImportActiveStage::Finalizing`.
fn build_stored_epub(uid: &str, blob_bytes: usize) -> Vec<u8> {
    let container_xml = br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#
        .to_vec();
    let content_opf = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">urn:uuid:{uid}</dc:identifier>
    <dc:title>Single Flight {uid}</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
    <item id="blob" href="payload.bin" media-type="application/octet-stream"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#
    )
    .into_bytes();
    let chapter1 =
        br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Single-flight test</p></body></html>"#
            .to_vec();
    let mut payload = vec![0x5Au8; blob_bytes];
    for (idx, byte) in uid.as_bytes().iter().enumerate() {
        if idx < payload.len() {
            payload[idx] = *byte;
        }
    }

    let entries: [(&str, &[u8]); 5] = [
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", &container_xml),
        ("OEBPS/content.opf", &content_opf),
        ("OEBPS/chapter1.xhtml", &chapter1),
        ("OEBPS/payload.bin", &payload),
    ];

    let mut out = Vec::with_capacity(blob_bytes + 4096);
    let mut cd = Vec::new();
    for (name, raw) in entries {
        let mut crc = Crc::new();
        crc.update(raw);
        let crc32 = crc.sum();
        let size = raw.len() as u32;
        let lh_offset = out.len() as u32;

        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc32.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(raw);

        cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0x0800u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&crc32.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&lh_offset.to_le_bytes());
        cd.extend_from_slice(name.as_bytes());
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[derive(Default)]
struct RecordingSink {
    errors: Mutex<Vec<ErrorEventPayload>>,
    import_snapshots: Mutex<Vec<ImportPanelSnapshotDto>>,
    runtime_states: Mutex<Vec<BootstrapStateDto>>,
    notify: Notify,
}

impl RecordingSink {
    fn errors(&self) -> Vec<ErrorEventPayload> {
        self.errors.lock().unwrap().clone()
    }

    fn import_snapshots(&self) -> Vec<ImportPanelSnapshotDto> {
        self.import_snapshots.lock().unwrap().clone()
    }

    fn clear_errors(&self) {
        self.errors.lock().unwrap().clear();
    }

    async fn wait_for_import<F>(&self, timeout: Duration, mut predicate: F) -> ImportPanelSnapshotDto
    where
        F: FnMut(&ImportPanelSnapshotDto) -> bool,
    {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(found) = self
                .import_snapshots
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|snap| predicate(snap))
                .cloned()
            {
                return found;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let latest = self.import_snapshots.lock().unwrap().last().cloned();
                panic!("timed out waiting for import snapshot condition; latest={latest:?}");
            }
            let _ = tokio::time::timeout(remaining, self.notify.notified()).await;
        }
    }
}

impl ErrorSink for RecordingSink {
    fn emit_error(&self, event: &ErrorEventPayload) {
        self.errors.lock().unwrap().push(event.clone());
        self.notify.notify_waiters();
    }

    fn emit_runtime_state(&self, state: &BootstrapStateDto) {
        self.runtime_states.lock().unwrap().push(state.clone());
        self.notify.notify_waiters();
    }

    fn emit_import_state(&self, snapshot: &ImportPanelSnapshotDto) {
        self.import_snapshots.lock().unwrap().push(snapshot.clone());
        self.notify.notify_waiters();
    }
}

fn assert_stats_invariant(snap: &ImportPanelSnapshotDto) {
    assert_eq!(
        snap.stats.total,
        snap.stats.remaining + snap.stats.succeeded + snap.stats.failed,
        "stats invariant violated: {snap:?}"
    );
    assert!(
        snap.stats.active <= snap.stats.remaining,
        "active > remaining: {snap:?}"
    );
}

struct BarrierOpener {
    barrier: Arc<Barrier>,
    gated_uris: Vec<String>,
    payloads: HashMap<String, Vec<u8>>,
    release_notify: Option<Arc<Notify>>,
    opened_count: Arc<AtomicUsize>,
}

impl ImportSourceOpener for BarrierOpener {
    fn open_source(&self, locator: &ImportSourceLocator) -> OpenImportSourceFuture {
        let uri = match locator {
            ImportSourceLocator::Uri(u) => u.clone(),
            ImportSourceLocator::Path(p) => p.display().to_string(),
        };
        let is_gated = self.gated_uris.iter().any(|u| u == &uri);
        let barrier = Arc::clone(&self.barrier);
        let release = self.release_notify.clone();
        let bytes = self.payloads.get(&uri).cloned();
        let opened_count = Arc::clone(&self.opened_count);

        Box::pin(async move {
            opened_count.fetch_add(1, Ordering::SeqCst);
            if is_gated {
                barrier.wait().await;
                if let Some(notify) = release {
                    notify.notified().await;
                }
            }
            let data = bytes.ok_or(ErrorCode::ImportReadFailed)?;
            let len = data.len() as u64;
            Ok((Box::pin(Cursor::new(data)) as BoxedImportReader, Some(len)))
        })
    }
}

#[tokio::test]
async fn parallel_multi_thread_execution_and_lock_free_append_while_running() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("lib");
    let sink = Arc::new(RecordingSink::default());

    let epub = sample_epub_bytes();
    let pdf = sample_pdf_bytes();
    let mut payloads = HashMap::new();
    payloads.insert("mem://book1".to_owned(), epub.clone());
    payloads.insert("mem://book2".to_owned(), pdf.clone());
    payloads.insert("mem://book3".to_owned(), epub.clone());

    let release = Arc::new(Notify::new());
    let opener = Arc::new(BarrierOpener {
        // Barrier of 2 proves both workers execute concurrently (serial execution would deadlock!).
        barrier: Arc::new(Barrier::new(2)),
        gated_uris: vec!["mem://book1".to_owned(), "mem://book2".to_owned()],
        payloads,
        release_notify: Some(Arc::clone(&release)),
        opened_count: Arc::new(AtomicUsize::new(0)),
    });

    let runtime = ClientRuntime::initialize_with_source_opener(
        &config_dir,
        desktop_caps(lib_root),
        AppLocale::En,
        None,
        sink.clone(),
        opener.clone(),
    )
    .await;

    // Enqueue 2 books that synchronize at a 2-party Barrier before pausing on `release`.
    let snap1 = runtime
        .import_enqueue(vec![
            EnqueueImportItem {
                file_name: "Book One.epub".to_owned(),
                total_bytes: Some(epub.len() as u64),
                locator: ImportSourceLocator::Uri("mem://book1".to_owned()),
            },
            EnqueueImportItem {
                file_name: "Book Two.pdf".to_owned(),
                total_bytes: Some(pdf.len() as u64),
                locator: ImportSourceLocator::Uri("mem://book2".to_owned()),
            },
        ])
        .await
        .unwrap();
    assert!(snap1.visible);
    assert_eq!(snap1.stats.total, 2);
    assert_eq!(snap1.stats.active, 2);
    assert_stats_invariant(&snap1);

    // Wait until both workers have passed the Barrier and entered open_source concurrently.
    tokio::time::timeout(Duration::from_secs(3), async {
        while opener.opened_count.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("both workers reached opener concurrently");

    // While book1 & book2 are active, appending book3 must succeed immediately without blocking!
    let t0 = Instant::now();
    let snap2 = runtime
        .import_enqueue(vec![EnqueueImportItem {
            file_name: "Book Three.epub".to_owned(),
            total_bytes: Some(epub.len() as u64),
            locator: ImportSourceLocator::Uri("mem://book3".to_owned()),
        }])
        .await
        .unwrap();
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "enqueue while active must be non-blocking"
    );
    assert_eq!(snap2.stats.total, 3);
    assert_stats_invariant(&snap2);

    // Release the paused workers and wait for all 3 to succeed and auto-dismiss after 1s.
    release.notify_waiters();
    let done = sink
        .wait_for_import(Duration::from_secs(5), |s| s.completed_counter == 3)
        .await;
    assert_stats_invariant(&done);
    assert_eq!(done.stats.succeeded, 3);

    // After ~1000ms auto-dismiss, panel hides and stats reset while completed_counter stays 3!
    let hidden = sink
        .wait_for_import(Duration::from_secs(3), |s| {
            !s.visible && s.completed_counter == 3
        })
        .await;
    assert_eq!(hidden.completed_counter, 3);
    assert_eq!(hidden.stats.total, 0);
    assert_eq!(hidden.stats.succeeded, 0);
    assert!(hidden.tasks.is_empty());

    let books = runtime.list_books().await.unwrap();
    assert_eq!(books.len(), 3);
    // Verify revision monotonicity across every emitted snapshot.
    let snaps = sink.import_snapshots();
    for pair in snaps.windows(2) {
        assert!(pair[1].revision > pair[0].revision);
        assert_stats_invariant(&pair[1]);
    }
    assert!(sink.errors().is_empty());
}

#[tokio::test]
async fn dynamic_concurrency_scaling_and_settings_persistence_survives_theme_update() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("lib");
    let sink = Arc::new(RecordingSink::default());

    let epub = sample_epub_bytes();
    let mut payloads = HashMap::new();
    for i in 1..=3 {
        payloads.insert(format!("mem://scale{i}"), epub.clone());
    }
    let opener = Arc::new(BarrierOpener {
        // Barrier of 3 can ONLY finish once concurrency scales up from 1 -> 3!
        barrier: Arc::new(Barrier::new(3)),
        gated_uris: vec![
            "mem://scale1".to_owned(),
            "mem://scale2".to_owned(),
            "mem://scale3".to_owned(),
        ],
        payloads,
        release_notify: None,
        opened_count: Arc::new(AtomicUsize::new(0)),
    });

    let runtime = ClientRuntime::initialize_with_source_opener(
        &config_dir,
        desktop_caps(lib_root.clone()),
        AppLocale::En,
        None,
        sink.clone(),
        opener,
    )
    .await;

    // Scale down to 1 before enqueuing 3 tasks.
    let s1 = runtime.set_import_concurrency(1).await.unwrap();
    assert_eq!(s1.concurrency, 1);

    let enqueued = runtime
        .import_enqueue(
            (1..=3)
                .map(|i| EnqueueImportItem {
                    file_name: format!("Scale {i}.epub"),
                    total_bytes: Some(epub.len() as u64),
                    locator: ImportSourceLocator::Uri(format!("mem://scale{i}")),
                })
                .collect(),
        )
        .await
        .unwrap();
    assert_eq!(enqueued.stats.active, 1);
    assert_eq!(enqueued.stats.remaining, 3);

    // Dynamically scale up to 3 while running -> remaining 2 start immediately and pass Barrier(3)!
    let s3 = runtime.set_import_concurrency(3).await.unwrap();
    assert_eq!(s3.concurrency, 3);
    assert_eq!(s3.stats.active, 3);

    sink.wait_for_import(Duration::from_secs(5), |s| s.completed_counter == 3)
        .await;

    // Changing theme must NOT overwrite import_concurrency ("importConcurrency") in settings.json!
    runtime.set_theme(AppTheme::Green).unwrap();
    let raw_json: serde_json::Value =
        serde_json::from_slice(&fs::read(config_dir.join("settings.json")).unwrap()).unwrap();
    assert_eq!(raw_json["importConcurrency"], 3);
    assert_eq!(
        ConfigStore::new(&config_dir)
            .load()
            .unwrap()
            .unwrap()
            .import_concurrency,
        3
    );
    runtime.shutdown().await;

    // Reload runtime and verify import_concurrency == 3 persisted cleanly.
    let reloaded = ClientRuntime::initialize(
        &config_dir,
        desktop_caps(lib_root),
        AppLocale::En,
        None,
        Arc::new(RecordingSink::default()),
    )
    .await;
    assert_eq!(reloaded.import_snapshot().concurrency, 3);
    reloaded.shutdown().await;
}

#[tokio::test]
async fn local_single_flight_coalesces_duplicate_hashes_and_supports_leader_cancel_takeover() {
    #[derive(Clone)]
    struct StreamGateSpec {
        data: Arc<Vec<u8>>,
        eof_barrier: Option<Arc<Barrier>>,
        eof_gate: Option<Arc<Notify>>,
    }

    struct GatedSingleFlightOpener {
        specs: HashMap<String, StreamGateSpec>,
    }

    impl ImportSourceOpener for GatedSingleFlightOpener {
        fn open_source(&self, locator: &ImportSourceLocator) -> OpenImportSourceFuture {
            let uri = match locator {
                ImportSourceLocator::Uri(u) => u.clone(),
                ImportSourceLocator::Path(p) => p.display().to_string(),
            };
            let spec = self.specs.get(&uri).cloned();
            Box::pin(async move {
                let spec = spec.ok_or(ErrorCode::ImportReadFailed)?;
                let len = spec.data.len() as u64;
                // Small 1 KiB pipe ensures almost all staging bytes are flushed to disk before
                // pausing right before EOF.
                let (mut writer, reader) = tokio::io::duplex(1024);
                tokio::spawn(async move {
                    for chunk in spec.data.chunks(64 * 1024) {
                        if writer.write_all(chunk).await.is_err() {
                            return;
                        }
                    }
                    let _ = writer.flush().await;
                    if let Some(barrier) = spec.eof_barrier {
                        barrier.wait().await;
                    }
                    if let Some(gate) = spec.eof_gate {
                        gate.notified().await;
                    }
                    drop(writer);
                });
                Ok((Box::pin(reader) as BoxedImportReader, Some(len)))
            })
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("lib");
    let sink = Arc::new(RecordingSink::default());

    let coalesced_epub = Arc::new(build_stored_epub("coalesced-batch", 2 * 1024 * 1024));
    let takeover_epub = Arc::new(build_stored_epub("leader-takeover", 12 * 1024 * 1024));

    let coalesce_barrier = Arc::new(Barrier::new(3));
    let takeover_staged_barrier = Arc::new(Barrier::new(2));
    let follower_eof_gate = Arc::new(Notify::new());

    let mut specs = HashMap::new();
    for i in 1..=3 {
        specs.insert(
            format!("mem://coalesce-{i}.epub"),
            StreamGateSpec {
                data: Arc::clone(&coalesced_epub),
                eof_barrier: Some(Arc::clone(&coalesce_barrier)),
                eof_gate: None,
            },
        );
    }
    specs.insert(
        "mem://takeover-leader.epub".to_owned(),
        StreamGateSpec {
            data: Arc::clone(&takeover_epub),
            eof_barrier: Some(Arc::clone(&takeover_staged_barrier)),
            eof_gate: None,
        },
    );
    specs.insert(
        "mem://takeover-follower.epub".to_owned(),
        StreamGateSpec {
            data: Arc::clone(&takeover_epub),
            eof_barrier: Some(Arc::clone(&takeover_staged_barrier)),
            eof_gate: Some(Arc::clone(&follower_eof_gate)),
        },
    );

    let runtime = ClientRuntime::initialize_with_source_opener(
        &config_dir,
        desktop_caps(lib_root),
        AppLocale::En,
        None,
        sink.clone(),
        Arc::new(GatedSingleFlightOpener { specs }),
    )
    .await;

    // Part 1: 3 identical imports finish Staging together at a 3-party barrier and coalesce onto
    // a single local storage flight without triggering BookFileImportConflict.
    runtime
        .import_enqueue(
            (1..=3)
                .map(|i| EnqueueImportItem {
                    file_name: format!("Coalesced Copy {i}.epub"),
                    total_bytes: Some(coalesced_epub.len() as u64),
                    locator: ImportSourceLocator::Uri(format!("mem://coalesce-{i}.epub")),
                })
                .collect(),
        )
        .await
        .unwrap();

    let coalesced_done = sink
        .wait_for_import(Duration::from_secs(10), |s| {
            s.completed_counter == 3 && s.stats.remaining == 0
        })
        .await;
    assert_eq!(coalesced_done.stats.failed, 0);
    assert!(sink.errors().is_empty());

    let books_after_part1 = runtime.list_books().await.unwrap();
    assert_eq!(books_after_part1.len(), 3);
    assert!(
        books_after_part1
            .windows(2)
            .all(|pair| pair[0].file_hash == pair[1].file_hash),
        "all 3 coalesced books must reference the single stored file hash"
    );

    // Part 2: Leader cancellation triggers follower takeover cleanly in local mode.
    let enqueued_takeover = runtime
        .import_enqueue(vec![
            EnqueueImportItem {
                file_name: "Takeover Leader.epub".to_owned(),
                total_bytes: Some(takeover_epub.len() as u64),
                locator: ImportSourceLocator::Uri("mem://takeover-leader.epub".to_owned()),
            },
            EnqueueImportItem {
                file_name: "Takeover Follower.epub".to_owned(),
                total_bytes: Some(takeover_epub.len() as u64),
                locator: ImportSourceLocator::Uri("mem://takeover-follower.epub".to_owned()),
            },
        ])
        .await
        .unwrap();

    let leader_id = enqueued_takeover
        .tasks
        .iter()
        .find(|t| t.file_name == "Takeover Leader.epub")
        .expect("leader task")
        .id;
    let follower_id = enqueued_takeover
        .tasks
        .iter()
        .find(|t| t.file_name == "Takeover Follower.epub")
        .expect("follower task")
        .id;

    // Wait for Leader to finish Staging and enter FlightRole::Leader (ImportActiveStage::Finalizing).
    sink.wait_for_import(Duration::from_secs(10), |s| {
        s.tasks.iter().any(|t| {
            t.id == leader_id
                && matches!(
                    t.status,
                    ImportTaskStatusDto::Active {
                        stage: ImportActiveStage::Staging,
                        ..
                    }
                )
        }) || s.tasks.iter().any(|t| {
            t.id == leader_id
                && matches!(
                    t.status,
                    ImportTaskStatusDto::Active {
                        stage: ImportActiveStage::Finalizing,
                        ..
                    }
                )
        })
    })
    .await;

    sink.wait_for_import(Duration::from_secs(10), |s| {
        s.tasks.iter().any(|t| {
            t.id == leader_id
                && matches!(
                    t.status,
                    ImportTaskStatusDto::Active {
                        stage: ImportActiveStage::Finalizing,
                        ..
                    }
                )
        })
    })
    .await;

    // Release Follower's final EOF so it immediately joins Leader's flight in Finalizing.
    follower_eof_gate.notify_waiters();
    sink.wait_for_import(Duration::from_secs(10), |s| {
        s.tasks.iter().any(|t| {
            t.id == follower_id
                && matches!(
                    t.status,
                    ImportTaskStatusDto::Active {
                        stage: ImportActiveStage::Finalizing,
                        ..
                    }
                )
        })
    })
    .await;

    // Cancel Leader while Follower is attached to the active flight -> Follower must take over!
    let _ = runtime.import_cancel_task(leader_id).await;

    let takeover_done = sink
        .wait_for_import(Duration::from_secs(10), |s| {
            s.completed_counter == 4 && s.stats.remaining == 0
        })
        .await;
    assert_eq!(takeover_done.stats.failed, 0);
    assert!(sink.errors().is_empty());

    let final_books = runtime.list_books().await.unwrap();
    assert_eq!(final_books.len(), 4);
    assert!(
        !final_books.iter().any(|b| b.title == "Takeover Leader"),
        "cancelled leader must not create a book record"
    );
    let follower_book = final_books
        .iter()
        .find(|b| b.title == "Takeover Follower")
        .expect("follower takeover created book");
    let opened = runtime.open_epub(follower_book.id.clone()).await.unwrap();
    assert_eq!(opened.file_size, takeover_epub.len() as u64);
    runtime.close_epub(opened.session_id).await.unwrap();
    runtime.shutdown().await;
}

#[tokio::test]
async fn shutdown_drains_active_imports_and_checkpoints_sqlite_wal_cleanly() {
    struct StalledOpener {
        entered: Arc<Notify>,
    }

    impl ImportSourceOpener for StalledOpener {
        fn open_source(&self, _locator: &ImportSourceLocator) -> OpenImportSourceFuture {
            let entered = Arc::clone(&self.entered);
            Box::pin(async move {
                let (mut writer, reader) = tokio::io::duplex(64);
                let _ = writer.write_all(b"%PDF-1.4\n").await;
                entered.notify_one();
                // Keep writer alive inside a background task so reader stalls until cancelled.
                tokio::spawn(async move {
                    let _hold = writer;
                    futures_util::future::pending::<()>().await;
                });
                Ok((Box::pin(reader) as BoxedImportReader, Some(1024)))
            })
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("lib");
    let entered = Arc::new(Notify::new());

    let runtime = ClientRuntime::initialize_with_source_opener(
        &config_dir,
        desktop_caps(lib_root.clone()),
        AppLocale::En,
        None,
        Arc::new(RecordingSink::default()),
        Arc::new(StalledOpener {
            entered: Arc::clone(&entered),
        }),
    )
    .await;

    runtime
        .import_enqueue(vec![EnqueueImportItem {
            file_name: "Stalled.pdf".to_owned(),
            total_bytes: Some(1024),
            locator: ImportSourceLocator::Uri("mem://stalled".to_owned()),
        }])
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .expect("worker entered stalled read");

    // Shutdown must abort & drain the stalled worker, drop Arc<LocalLibrary>, and checkpoint WAL.
    tokio::time::timeout(Duration::from_secs(3), runtime.shutdown())
        .await
        .expect("shutdown completes promptly");

    let wal_path = lib_root.join("library.db-wal");
    if wal_path.exists() {
        assert_eq!(
            fs::metadata(&wal_path).unwrap().len(),
            0,
            "SQLite WAL must be cleanly truncated after shutdown"
        );
    }
    let temp_dir = lib_root.join("books").join(".temp");
    if temp_dir.exists() {
        assert_eq!(
            fs::read_dir(&temp_dir).unwrap().count(),
            0,
            "staged temp files must be cleaned up when worker is aborted"
        );
    }
}

#[tokio::test]
async fn empty_directory_mobile_block_error_relocalization_and_retry_without_global_toast_spam() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Unsupported platform (can_import_books = false) blocks import enqueue with ImportNotSupportedOnPlatform (3030).
    let mobile_sink = Arc::new(RecordingSink::default());
    let mobile_rt = ClientRuntime::initialize(
        tmp.path().join("mobile_cfg"),
        unsupported_platform_caps(tmp.path().join("mobile_lib")),
        AppLocale::En,
        None,
        mobile_sink.clone(),
    )
    .await;
    assert!(!mobile_rt.bootstrap_state().can_import_books);

    let err = mobile_rt
        .import_enqueue_paths(vec![tmp.path().join("any.epub")])
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ImportNotSupportedOnPlatform.code());
    assert_eq!(mobile_sink.errors().len(), 1);

    // 2. Desktop: empty directory -> ImportNoSupportedBooksFound (3031) emits global toast.
    let desk_sink = Arc::new(RecordingSink::default());
    let desk_rt = ClientRuntime::initialize(
        tmp.path().join("desk_cfg"),
        desktop_caps(tmp.path().join("desk_lib")),
        AppLocale::En,
        None,
        desk_sink.clone(),
    )
    .await;
    assert!(desk_rt.bootstrap_state().can_import_books);

    let empty_dir = tmp.path().join("empty_books");
    fs::create_dir_all(&empty_dir).unwrap();
    fs::write(empty_dir.join("notes.txt"), b"not a book").unwrap();
    let dir_err = desk_rt
        .import_enqueue_paths(vec![empty_dir])
        .await
        .unwrap_err();
    assert_eq!(dir_err.code, ErrorCode::ImportNoSupportedBooksFound.code());
    assert_eq!(desk_sink.errors().len(), 1);

    // 3. Per-task failure (corrupt file) stays inline inside ImportPanel (NO global toast!),
    //    relocalizes on set_locale & update_settings, and succeeds on retry once fixed!
    desk_sink.clear_errors();
    let fixable_path = tmp.path().join("Fixable.epub");
    fs::write(&fixable_path, b"corrupt bytes").unwrap();

    desk_rt
        .import_enqueue_paths(vec![fixable_path.clone()])
        .await
        .unwrap();

    let failed_snap = desk_sink
        .wait_for_import(Duration::from_secs(3), |s| s.stats.failed == 1)
        .await;
    assert!(
        desk_sink.errors().is_empty(),
        "per-task failures must NOT flood global shiro://error alerts"
    );
    assert!(failed_snap.has_dismissible_errors);
    let task_id = failed_snap.tasks[0].id;
    let en_msg = match &failed_snap.tasks[0].status {
        ImportTaskStatusDto::Failed { error } => error.message.clone(),
        other => panic!("expected Failed status, got {other:?}"),
    };
    assert_eq!(
        en_msg,
        ErrorCode::BookFileUnsupported.localize(AppLocale::En)
    );

    // Switch locale to Zh via set_locale -> failed task message relocalizes in-place!
    desk_rt.set_locale(AppLocale::Zh).unwrap();
    let zh_snap = desk_sink
        .wait_for_import(Duration::from_secs(2), |s| {
            matches!(
                s.tasks.first().map(|t| &t.status),
                Some(ImportTaskStatusDto::Failed { error }) if error.locale == AppLocale::Zh
            )
        })
        .await;
    if let ImportTaskStatusDto::Failed { error } = &zh_snap.tasks[0].status {
        assert_eq!(
            error.message,
            ErrorCode::BookFileUnsupported.localize(AppLocale::Zh)
        );
    }

    // Switch back to En via update_settings -> relocalizes again!
    desk_rt
        .update_settings(UpdateSettingsRequest {
            locale: Some(AppLocale::En),
            local_library_root: None,
        })
        .await
        .unwrap();
    desk_sink
        .wait_for_import(Duration::from_secs(2), |s| {
            matches!(
                s.tasks.first().map(|t| &t.status),
                Some(ImportTaskStatusDto::Failed { error }) if error.locale == AppLocale::En
            )
        })
        .await;

    // Fix the file on disk and retry without re-picking!
    fs::write(&fixable_path, sample_epub_bytes()).unwrap();
    desk_rt.import_retry_task(task_id).await.unwrap();
    let retried_ok = desk_sink
        .wait_for_import(Duration::from_secs(5), |s| s.completed_counter == 1)
        .await;
    assert_eq!(retried_ok.stats.failed, 0);
    assert_eq!(retried_ok.stats.succeeded, 1);
}

#[tokio::test]
async fn android_retains_completed_results_clears_explicitly_and_drops_prior_succeeded_on_new_enqueue()
{
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("lib");
    let sink = Arc::new(RecordingSink::default());

    let runtime = ClientRuntime::initialize(
        &config_dir,
        android_caps(lib_root),
        AppLocale::En,
        None,
        sink.clone(),
    )
    .await;
    assert!(runtime.bootstrap_state().can_import_books);

    let ok_1 = tmp.path().join("Retained Book 1.epub");
    let bad_1 = tmp.path().join("Retained Bad 1.epub");
    fs::write(&ok_1, sample_epub_bytes()).unwrap();
    fs::write(&bad_1, b"not valid epub").unwrap();

    runtime
        .import_enqueue_paths(vec![ok_1, bad_1])
        .await
        .unwrap();

    let done = sink
        .wait_for_import(Duration::from_secs(5), |s| {
            s.stats.remaining == 0 && s.stats.succeeded == 1 && s.stats.failed == 1
        })
        .await;
    assert!(done.visible);
    assert_eq!(done.tasks.len(), 2);

    // Wait past desktop's 1_000ms auto_dismiss_delay: Android must still retain both tasks.
    tokio::time::sleep(Duration::from_millis(1_150)).await;
    let still_retained = runtime.import_snapshot();
    assert!(still_retained.visible);
    assert_eq!(still_retained.tasks.len(), 2);
    assert_eq!(still_retained.stats.succeeded, 1);
    assert_eq!(still_retained.stats.failed, 1);

    // Enqueuing a new batch after completion clears prior Succeeded tasks while keeping un-dismissed Failed tasks.
    let ok_2 = tmp.path().join("Retained Book 2.pdf");
    fs::write(&ok_2, sample_pdf_bytes()).unwrap();
    runtime.import_enqueue_paths(vec![ok_2]).await.unwrap();

    let second_done = sink
        .wait_for_import(Duration::from_secs(5), |s| {
            s.stats.remaining == 0 && s.completed_counter == 2
        })
        .await;
    assert!(second_done.visible);
    assert_eq!(second_done.stats.succeeded, 1);
    assert_eq!(second_done.stats.failed, 1);
    assert_eq!(second_done.tasks.len(), 2);
    assert!(second_done.tasks.iter().any(|t| {
        t.file_name == "Retained Book 2.pdf"
            && matches!(t.status, ImportTaskStatusDto::Succeeded { .. })
    }));
    assert!(second_done.tasks.iter().any(|t| {
        t.file_name == "Retained Bad 1.epub"
            && matches!(t.status, ImportTaskStatusDto::Failed { .. })
    }));

    // Explicit clear resets everything and hides the panel.
    let cleared = runtime.import_clear_completed().await;
    assert!(!cleared.visible);
    assert!(cleared.tasks.is_empty());
    assert_eq!(cleared.stats, ImportSessionStatsDto::default());
}

#[tokio::test]
async fn import_clear_completed_is_noop_while_active() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("lib");
    let sink = Arc::new(RecordingSink::default());

    let mut payloads = HashMap::new();
    payloads.insert("mem://gated.epub".to_owned(), sample_epub_bytes());
    let opener = Arc::new(BarrierOpener {
        barrier: Arc::new(Barrier::new(2)),
        gated_uris: vec!["mem://gated.epub".to_owned()],
        payloads,
        release_notify: None,
        opened_count: Arc::new(AtomicUsize::new(0)),
    });

    let runtime = ClientRuntime::initialize_with_source_opener(
        &config_dir,
        android_caps(lib_root),
        AppLocale::En,
        None,
        sink.clone(),
        opener.clone(),
    )
    .await;

    runtime
        .import_enqueue(vec![EnqueueImportItem {
            file_name: "Gated.epub".to_owned(),
            total_bytes: None,
            locator: ImportSourceLocator::Uri("mem://gated.epub".to_owned()),
        }])
        .await
        .unwrap();

    let active_snap = sink
        .wait_for_import(Duration::from_secs(3), |s| s.stats.remaining == 1)
        .await;
    assert!(active_snap.visible);

    // Calling import_clear_completed while active must be a no-op.
    let unchanged = runtime.import_clear_completed().await;
    assert!(unchanged.visible);
    assert_eq!(unchanged.stats.remaining, 1);

    opener.barrier.wait().await;
    sink.wait_for_import(Duration::from_secs(5), |s| {
        s.stats.remaining == 0 && s.stats.succeeded == 1
    })
    .await;
    let cleared = runtime.import_clear_completed().await;
    assert!(!cleared.visible);
    assert!(cleared.tasks.is_empty());
}
