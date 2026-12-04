//! Shared test fixtures for `shiro-reader-client`.
//!
//! Integration tests pull this in with `mod support;`, while library unit tests include the
//! same file through `#[path]` from `src/lib.rs` (where `shiro_reader_client_lib` resolves to
//! the crate itself), so ZIP/EPUB/SFNT builders and the recording sink live in one place.
#![allow(dead_code)]

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use flate2::{Compression, Crc, write::DeflateEncoder};
use shiro_core::application::library::{
    book::dto::{
        ArchivedItemDto, BookDetailDto, BookSummaryDto, BookmarkOutput, HighlightOutput,
    },
    group::dto::GroupTreeNodeOutput,
};
use shiro_error_catalog::ErrorEventPayload;
use shiro_reader_client_lib::{
    config::PlatformCapabilities,
    dto::{BootstrapStateDto, ImportPanelSnapshotDto, TagTreeNodeDto},
    error_sink::ErrorSink,
    library_scheduler::{
        SharedWireFrame, WireLibraryRegion, WireLibraryRegionFrame, WireSnapshotData,
    },
    runtime::ClientRuntime,
};
use tokio::{
    sync::{Notify, mpsc},
    time::Instant,
};
use uuid::Uuid;

// -----------------------------------------------------------------------------
// Paths, fixtures & platform capabilities
// -----------------------------------------------------------------------------

pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("workspace root")
        .to_path_buf()
}

/// Reads a repository fixture relative to the workspace root.
pub fn fixture_bytes(relative: &str) -> Vec<u8> {
    let path = workspace_root().join(relative);
    std::fs::read(&path).unwrap_or_else(|err| panic!("read fixture {}: {err}", path.display()))
}

pub fn smoke_cover_epub() -> Vec<u8> {
    fixture_bytes("scripts/packaging/fixtures/smoke_cover.epub")
}

pub fn smoke_pattern_pdf() -> Vec<u8> {
    fixture_bytes("scripts/packaging/fixtures/smoke_pattern.pdf")
}

pub fn sample_document_epub() -> Vec<u8> {
    fixture_bytes("crates/core/tests/samples/sample_document.epub")
}

pub fn desktop_caps(default_root: PathBuf) -> PlatformCapabilities {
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

pub fn android_caps(private_root: PathBuf) -> PlatformCapabilities {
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

// -----------------------------------------------------------------------------
// Minimal ZIP / EPUB builders
// -----------------------------------------------------------------------------

/// Compression method for a [`build_zip`] member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipMethod {
    Stored,
    Deflated,
}

/// Builds a classic (non-ZIP64) archive with UTF-8 names, writing members in the given order.
pub fn build_zip(entries: &[(&str, &[u8], ZipMethod)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for &(name, raw, method) in entries {
        let mut crc = Crc::new();
        crc.update(raw);
        let crc32 = crc.sum();
        let (method_id, payload) = match method {
            ZipMethod::Stored => (0u16, raw.to_vec()),
            ZipMethod::Deflated => {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(raw).expect("deflate zip member");
                (8u16, enc.finish().expect("finish deflate"))
            }
        };
        let lh_offset = u32::try_from(out.len()).expect("zip offset fits u32");
        let name_len = u16::try_from(name.len()).expect("zip name fits u16");
        let compressed = u32::try_from(payload.len()).expect("zip member fits u32");
        let uncompressed = u32::try_from(raw.len()).expect("zip member fits u32");

        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes());
        out.extend_from_slice(&method_id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc32.to_le_bytes());
        out.extend_from_slice(&compressed.to_le_bytes());
        out.extend_from_slice(&uncompressed.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&payload);

        cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0x0800u16.to_le_bytes());
        cd.extend_from_slice(&method_id.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&crc32.to_le_bytes());
        cd.extend_from_slice(&compressed.to_le_bytes());
        cd.extend_from_slice(&uncompressed.to_le_bytes());
        cd.extend_from_slice(&name_len.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&lh_offset.to_le_bytes());
        cd.extend_from_slice(name.as_bytes());
    }

    let count = u16::try_from(entries.len()).expect("zip entry count fits u16");
    let cd_offset = u32::try_from(out.len()).expect("central directory offset fits u32");
    let cd_size = u32::try_from(cd.len()).expect("central directory size fits u32");
    out.extend_from_slice(&cd);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// `META-INF/container.xml` pointing at `opf_path`.
pub fn epub_container_xml(opf_path: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="{opf_path}" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#
    )
    .into_bytes()
}

/// EPUB 3 package document with one XHTML chapter (`chapter1.xhtml`) and optional binary blob
/// (`blob_href`) in the manifest.
pub fn epub_package_opf(uid: &str, title: &str, blob_href: Option<&str>) -> Vec<u8> {
    let blob_item = blob_href
        .map(|href| {
            format!(r#"<item id="blob" href="{href}" media-type="application/octet-stream"/>"#)
        })
        .unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">urn:uuid:{uid}</dc:identifier>
    <dc:title>{title}</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
    {blob_item}
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#
    )
    .into_bytes()
}

pub fn xhtml_chapter(text: &str) -> Vec<u8> {
    format!(r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>{text}</p></body></html>"#)
        .into_bytes()
}

/// Builds a valid single-chapter EPUB under `OEBPS/` with a stored `mimetype` first. When
/// `blob` is provided it is stored uncompressed as `OEBPS/payload.bin` to inflate the archive.
pub fn build_minimal_epub(uid: &str, title: &str, method: ZipMethod, blob: Option<&[u8]>) -> Vec<u8> {
    let container = epub_container_xml("OEBPS/content.opf");
    let opf = epub_package_opf(uid, title, blob.map(|_| "payload.bin"));
    let chapter = xhtml_chapter(title);
    let mut entries: Vec<(&str, &[u8], ZipMethod)> = vec![
        ("mimetype", b"application/epub+zip", ZipMethod::Stored),
        ("META-INF/container.xml", &container, method),
        ("OEBPS/content.opf", &opf, method),
        ("OEBPS/chapter1.xhtml", &chapter, method),
    ];
    if let Some(blob) = blob {
        entries.push(("OEBPS/payload.bin", blob, ZipMethod::Stored));
    }
    build_zip(&entries)
}

// -----------------------------------------------------------------------------
// Minimal SFNT (TTF/OTF) font builder
// -----------------------------------------------------------------------------

pub const TTF_MAGIC: [u8; 4] = [0x00, 0x01, 0x00, 0x00];
pub const OTF_MAGIC: [u8; 4] = *b"OTTO";

/// A single `name` table record (Windows platform, Unicode BMP).
#[derive(Debug, Clone, Copy)]
pub struct SfntNameRecord<'a> {
    pub name_id: u16,
    pub language_id: u16,
    pub value: &'a str,
}

/// Builds a minimal parseable SFNT with `head`/`hhea`/`maxp` and an `en-US` family-name record.
pub fn minimal_sfnt(sfnt_magic: [u8; 4], family_name: &str) -> Vec<u8> {
    sfnt_with_names(
        sfnt_magic,
        &[SfntNameRecord {
            name_id: 1,
            language_id: 0x0409,
            value: family_name,
        }],
    )
}

/// Builds a minimal parseable SFNT whose `name` table holds exactly `records`.
pub fn sfnt_with_names(sfnt_magic: [u8; 4], records: &[SfntNameRecord<'_>]) -> Vec<u8> {
    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // major/minor
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
    head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // unitsPerEm

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[34..36].copy_from_slice(&1u16.to_be_bytes());

    let mut maxp = Vec::new();
    maxp.extend_from_slice(&0x0000_5000u32.to_be_bytes()); // version 0.5
    maxp.extend_from_slice(&1u16.to_be_bytes()); // numGlyphs = 1

    let encoded: Vec<Vec<u8>> = records
        .iter()
        .map(|record| {
            record
                .value
                .encode_utf16()
                .flat_map(|unit| unit.to_be_bytes())
                .collect()
        })
        .collect();
    let count = u16::try_from(records.len()).expect("name record count fits u16");
    let string_offset = 6 + 12 * count;
    let mut name_table = Vec::new();
    name_table.extend_from_slice(&0u16.to_be_bytes()); // format 0
    name_table.extend_from_slice(&count.to_be_bytes());
    name_table.extend_from_slice(&string_offset.to_be_bytes());
    let mut storage = Vec::new();
    for (record, bytes) in records.iter().zip(&encoded) {
        name_table.extend_from_slice(&3u16.to_be_bytes()); // platformID = Windows
        name_table.extend_from_slice(&1u16.to_be_bytes()); // encodingID = Unicode BMP
        name_table.extend_from_slice(&record.language_id.to_be_bytes());
        name_table.extend_from_slice(&record.name_id.to_be_bytes());
        name_table.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        name_table.extend_from_slice(&(storage.len() as u16).to_be_bytes());
        storage.extend_from_slice(bytes);
    }
    name_table.extend_from_slice(&storage);

    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"maxp", maxp),
        (*b"name", name_table),
    ];
    tables.sort_by_key(|(tag, _)| *tag);

    let header_len = 12 + tables.len() * 16;
    let mut out = Vec::new();
    out.extend_from_slice(&sfnt_magic);
    out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    out.extend_from_slice(&[0u8; 6]); // searchRange / entrySelector / rangeShift

    let mut directory = Vec::with_capacity(tables.len() * 16);
    let mut body = Vec::new();
    for (tag, data) in tables {
        let offset = header_len + body.len();
        directory.extend_from_slice(&tag);
        directory.extend_from_slice(&0u32.to_be_bytes()); // checksum
        directory.extend_from_slice(&(offset as u32).to_be_bytes());
        directory.extend_from_slice(&(data.len() as u32).to_be_bytes());
        body.extend_from_slice(&data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
    }
    out.extend_from_slice(&directory);
    out.extend_from_slice(&body);
    out
}

// -----------------------------------------------------------------------------
// Recording error/runtime/import sink
// -----------------------------------------------------------------------------

/// [`ErrorSink`] that records every error event, runtime state and import snapshot.
#[derive(Default)]
pub struct RecordingSink {
    errors: Mutex<Vec<ErrorEventPayload>>,
    runtime_states: Mutex<Vec<BootstrapStateDto>>,
    import_snapshots: Mutex<Vec<ImportPanelSnapshotDto>>,
    notify: Notify,
}

impl RecordingSink {
    pub fn errors(&self) -> Vec<ErrorEventPayload> {
        self.errors.lock().unwrap().clone()
    }

    pub fn error_count(&self) -> usize {
        self.errors.lock().unwrap().len()
    }

    pub fn runtime_states(&self) -> Vec<BootstrapStateDto> {
        self.runtime_states.lock().unwrap().clone()
    }

    pub fn import_snapshots(&self) -> Vec<ImportPanelSnapshotDto> {
        self.import_snapshots.lock().unwrap().clone()
    }

    pub fn clear_errors(&self) {
        self.errors.lock().unwrap().clear();
    }

    pub fn clear(&self) {
        self.errors.lock().unwrap().clear();
        self.runtime_states.lock().unwrap().clear();
        self.import_snapshots.lock().unwrap().clear();
    }

    /// Waits until a recorded import snapshot (newest first) satisfies `predicate`.
    pub async fn wait_for_import<F>(&self, timeout: Duration, mut predicate: F) -> ImportPanelSnapshotDto
    where
        F: FnMut(&ImportPanelSnapshotDto) -> bool,
    {
        let deadline = Instant::now() + timeout;
        loop {
            let notified = self.notify.notified();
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
            let _ = tokio::time::timeout(remaining, notified).await;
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

// -----------------------------------------------------------------------------
// Reactive SessionBridge test helpers
// -----------------------------------------------------------------------------

pub async fn recv_frame_timeout(
    rx: &mut mpsc::UnboundedReceiver<SharedWireFrame>,
) -> SharedWireFrame {
    tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("timed out waiting for SharedWireFrame")
        .expect("SessionBridge channel closed unexpectedly")
}

async fn probe_region_snapshot(
    runtime: &ClientRuntime,
    region: WireLibraryRegion,
) -> WireSnapshotData {
    let label = format!("test-probe-{}", Uuid::now_v7());
    let mut rx = runtime
        .library_scheduler()
        .connect_memory_channel(&label)
        .await;
    runtime
        .subscribe_library_region(&label, region)
        .await
        .expect("subscribe test probe region");
    let frame = recv_frame_timeout(&mut rx).await;
    runtime
        .library_scheduler()
        .remove_window_and_wait(&label)
        .await;
    match &*frame.0 {
        WireLibraryRegionFrame::Snapshot { data, .. } => data.clone(),
        other => panic!("expected initial Snapshot frame, got {other:?}"),
    }
}

pub async fn snapshot_bookshelf(runtime: &ClientRuntime) -> Vec<BookSummaryDto> {
    match probe_region_snapshot(runtime, WireLibraryRegion::Bookshelf).await {
        WireSnapshotData::Bookshelf(items) => items,
        other => panic!("unexpected Bookshelf snapshot payload: {other:?}"),
    }
}

pub async fn snapshot_archived_items(runtime: &ClientRuntime) -> Vec<ArchivedItemDto> {
    match probe_region_snapshot(runtime, WireLibraryRegion::ArchivedItems).await {
        WireSnapshotData::ArchivedItems(items) => items,
        other => panic!("unexpected ArchivedItems snapshot payload: {other:?}"),
    }
}

pub async fn snapshot_group_tree(runtime: &ClientRuntime) -> Vec<GroupTreeNodeOutput> {
    match probe_region_snapshot(runtime, WireLibraryRegion::GroupTree).await {
        WireSnapshotData::GroupTree(nodes) => nodes,
        other => panic!("unexpected GroupTree snapshot payload: {other:?}"),
    }
}

pub async fn snapshot_tag_tree(runtime: &ClientRuntime) -> Vec<TagTreeNodeDto> {
    match probe_region_snapshot(runtime, WireLibraryRegion::TagTree).await {
        WireSnapshotData::TagTree(nodes) => nodes,
        other => panic!("unexpected TagTree snapshot payload: {other:?}"),
    }
}

pub async fn snapshot_book_detail(
    runtime: &ClientRuntime,
    book_id: impl Into<String>,
) -> Option<Box<BookDetailDto>> {
    match probe_region_snapshot(
        runtime,
        WireLibraryRegion::BookDetail {
            book_id: book_id.into(),
        },
    )
    .await
    {
        WireSnapshotData::BookDetail(detail) => detail,
        other => panic!("unexpected BookDetail snapshot payload: {other:?}"),
    }
}

pub async fn snapshot_book_bookmarks(
    runtime: &ClientRuntime,
    book_id: impl Into<String>,
) -> Vec<BookmarkOutput> {
    match probe_region_snapshot(
        runtime,
        WireLibraryRegion::BookBookmarks {
            book_id: book_id.into(),
        },
    )
    .await
    {
        WireSnapshotData::BookBookmarks(items) => items,
        other => panic!("unexpected BookBookmarks snapshot payload: {other:?}"),
    }
}

pub async fn snapshot_book_highlights(
    runtime: &ClientRuntime,
    book_id: impl Into<String>,
) -> Vec<HighlightOutput> {
    match probe_region_snapshot(
        runtime,
        WireLibraryRegion::BookHighlights {
            book_id: book_id.into(),
        },
    )
    .await
    {
        WireSnapshotData::BookHighlights(items) => items,
        other => panic!("unexpected BookHighlights snapshot payload: {other:?}"),
    }
}
