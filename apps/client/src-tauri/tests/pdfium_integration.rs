//! Integration coverage that exercises the client runtime with a real, staged PDFium library.
//!
//! Every other client test runs with `pdfium: None`, which silently falls back to blank covers and
//! empty PDF metadata/navigation. These tests load the bundled PDFium from the staging directory
//! (prepared by CI / packaging scripts) and assert on real rendering, metadata, and outline output.
//! When no staging directory exists the tests print a skip notice and return early.

mod support;

use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use pdfium_render::prelude::Pdfium;
use shiro_core::application::library::book::dto::{BookAnchorDto, PdfDestDto};
use shiro_error_catalog::AppLocale;
use shiro_reader_client_lib::{
    config::PlatformCapabilities, cover::handle_cover_request, error_sink::NoopErrorSink,
    local_import::ImportedBookInfo, runtime::ClientRuntime,
};
use support::{snapshot_book_detail, workspace_root};

const STAGING_ENV: &str = "SHIRO_PDFIUM_STAGING_DIR";
const FALLBACK_STAGING_DIR: &str =
    "/workspace/shiro-reader/apps/client/src-tauri/staging/linux-x64";
/// Dimensions of the blank placeholder cover produced when PDF rendering is unavailable.
const BLANK_COVER_DIMENSIONS: (u32, u32) = (1000, 1600);

/// Returns the first staging directory containing `native/<platform pdfium library>`.
fn locate_staging_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(dir) = std::env::var(STAGING_ENV)
        && !dir.trim().is_empty()
    {
        candidates.push(PathBuf::from(dir.trim()));
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("staging/linux-x64"));
    candidates.push(PathBuf::from(FALLBACK_STAGING_DIR));

    candidates
        .into_iter()
        .find(|dir| Pdfium::pdfium_platform_library_name_at_path(&dir.join("native")).is_file())
}

/// Loads staged PDFium, or returns `None` (with a skip notice) when no staging exists.
fn load_staged_pdfium(test_name: &str) -> Option<Arc<Mutex<Pdfium>>> {
    let Some(staging_dir) = locate_staging_dir() else {
        eprintln!(
            "pdfium: SKIPPING {test_name}: no staged PDFium found (set {STAGING_ENV} or stage \
             apps/client/src-tauri/staging/linux-x64/native)"
        );
        return None;
    };
    let pdfium = shiro_core::infrastructure::pdfium::load_bundled_pdfium(Some(&staging_dir));
    assert!(
        pdfium.is_some(),
        "load_bundled_pdfium must succeed for staged dir {}",
        staging_dir.display()
    );
    eprintln!(
        "pdfium: loaded from {}",
        staging_dir.join("native").display()
    );
    pdfium
}

struct Harness {
    _tmp: tempfile::TempDir,
    runtime: Arc<ClientRuntime>,
}

async fn start_runtime(pdfium: Arc<Mutex<Pdfium>>) -> Harness {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_dir = tmp.path().join("config");
    let lib_root = tmp.path().join("library");
    let runtime = ClientRuntime::initialize(
        &config_dir,
        PlatformCapabilities::current_host(lib_root),
        AppLocale::En,
        Some(pdfium),
        Arc::new(NoopErrorSink),
    )
    .await;
    Harness { _tmp: tmp, runtime }
}

async fn import_fixture(
    runtime: &ClientRuntime,
    relative: &str,
    file_name: &str,
) -> (ImportedBookInfo, u64) {
    let bytes = std::fs::read(workspace_root().join(relative))
        .unwrap_or_else(|err| panic!("read fixture {relative}: {err}"));
    let size = bytes.len() as u64;
    let book = runtime
        .import_stream(
            &format!("op-pdfium-{file_name}"),
            file_name,
            Cursor::new(bytes),
            None,
            None,
        )
        .await
        .unwrap_or_else(|err| panic!("import {file_name}: {err:?}"));
    let desc = runtime
        .get_book_file_descriptor(&book.id)
        .await
        .expect("file descriptor");
    assert_eq!(
        desc.book_type.as_str(),
        "PDF",
        "imported book type for {file_name}"
    );
    (book, size)
}

// -----------------------------------------------------------------------------
// Minimal PNG decoder (8-bit, non-interlaced) so we can inspect real pixels without
// adding an `image` dependency to the client crate.
// -----------------------------------------------------------------------------

struct DecodedPng {
    width: u32,
    height: u32,
    channels: usize,
    pixels: Vec<u8>,
}

impl DecodedPng {
    /// Returns the RGB value at (x, y), expanding grayscale as needed.
    fn rgb(&self, x: u32, y: u32) -> [u8; 3] {
        let idx = (y as usize * self.width as usize + x as usize) * self.channels;
        let px = &self.pixels[idx..idx + self.channels];
        match self.channels {
            1 | 2 => [px[0], px[0], px[0]],
            _ => [px[0], px[1], px[2]],
        }
    }

    /// Samples the pixel at a point given in PDF page space (origin bottom-left).
    fn rgb_at_page_point(&self, page_w: f32, page_h: f32, px: f32, py: f32) -> [u8; 3] {
        let x = ((px / page_w) * self.width as f32) as u32;
        let y = (((page_h - py) / page_h) * self.height as f32) as u32;
        self.rgb(x.min(self.width - 1), y.min(self.height - 1))
    }
}

fn decode_png(bytes: &[u8]) -> DecodedPng {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    assert!(bytes.starts_with(SIGNATURE), "cover is not a PNG");

    let mut pos = SIGNATURE.len();
    let mut header = None;
    let mut idat = Vec::new();
    while pos + 8 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let data = &bytes[pos + 8..pos + 8 + len];
        match kind {
            b"IHDR" => header = Some(data.to_vec()),
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        pos += 12 + len;
    }

    let header = header.expect("PNG IHDR chunk");
    let width = u32::from_be_bytes(header[0..4].try_into().unwrap());
    let height = u32::from_be_bytes(header[4..8].try_into().unwrap());
    let (bit_depth, color_type, interlace) = (header[8], header[9], header[12]);
    assert_eq!(bit_depth, 8, "unsupported PNG bit depth");
    assert_eq!(interlace, 0, "unsupported interlaced PNG");
    let channels = match color_type {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        other => panic!("unsupported PNG color type {other}"),
    };

    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(idat.as_slice())
        .read_to_end(&mut raw)
        .expect("inflate PNG IDAT");

    let stride = width as usize * channels;
    assert_eq!(raw.len(), (stride + 1) * height as usize, "PNG data length");
    let mut pixels = vec![0u8; stride * height as usize];
    for row in 0..height as usize {
        let filter = raw[row * (stride + 1)];
        let src = &raw[row * (stride + 1) + 1..(row + 1) * (stride + 1)];
        let (done, rest) = pixels.split_at_mut(row * stride);
        let prev = if row == 0 {
            None
        } else {
            Some(&done[(row - 1) * stride..])
        };
        let cur = &mut rest[..stride];
        for i in 0..stride {
            let a = if i >= channels {
                cur[i - channels] as i16
            } else {
                0
            };
            let b = prev.map_or(0, |p| p[i] as i16);
            let c = if i >= channels {
                prev.map_or(0, |p| p[i - channels] as i16)
            } else {
                0
            };
            let predictor = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                other => panic!("invalid PNG filter type {other}"),
            };
            cur[i] = src[i].wrapping_add(predictor as u8);
        }
    }

    DecodedPng {
        width,
        height,
        channels,
        pixels,
    }
}

/// Fetches and decodes the cover through the real `shiro-cover` protocol handler.
async fn fetch_cover(runtime: &ClientRuntime, book_id: &str) -> DecodedPng {
    let response = handle_cover_request(runtime, &format!("/book/{book_id}")).await;
    assert_eq!(response.status(), 200, "cover status for {book_id}");
    let content_type = response
        .headers()
        .get("Content-Type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert_eq!(
        content_type, "image/png",
        "cover content type for {book_id}"
    );
    let png = decode_png(response.body());
    assert_ne!(
        (png.width, png.height),
        BLANK_COVER_DIMENSIONS,
        "cover must be rendered by PDFium, not the blank placeholder"
    );

    let first = png.rgb(0, 0);
    let mut distinct_colors = std::collections::HashSet::new();
    let mut non_white = 0usize;
    for y in (0..png.height).step_by(4) {
        for x in (0..png.width).step_by(4) {
            let rgb = png.rgb(x, y);
            distinct_colors.insert(rgb);
            if rgb != [255, 255, 255] {
                non_white += 1;
            }
        }
    }
    assert!(
        distinct_colors.len() > 1 && distinct_colors.iter().any(|c| *c != first),
        "cover pixels must not be uniform"
    );
    assert!(non_white > 0, "cover must not be entirely white");
    eprintln!(
        "pdfium: cover {book_id}: {}x{} png, {} distinct sampled colors, {non_white} non-white samples",
        png.width,
        png.height,
        distinct_colors.len()
    );
    png
}

fn assert_color_near(actual: [u8; 3], expected: [u8; 3], what: &str) {
    let close = actual
        .iter()
        .zip(expected.iter())
        .all(|(a, e)| (i16::from(*a) - i16::from(*e)).abs() <= 6);
    assert!(close, "{what}: expected ~{expected:?}, got {actual:?}");
}

#[tokio::test]
async fn smoke_pattern_pdf_renders_real_cover_with_metadata_and_flat_navigation() {
    let Some(pdfium) = load_staged_pdfium("smoke_pattern") else {
        return;
    };
    let harness = start_runtime(pdfium).await;
    let runtime = &harness.runtime;
    let (book, size) = import_fixture(
        runtime,
        "scripts/packaging/fixtures/smoke_pattern.pdf",
        "smoke_pattern.pdf",
    )
    .await;
    assert_eq!(book.title, "smoke_pattern");
    let id = book.id;

    // Cover: 300x500pt page rendered at target width 2000 capped to max height 2000.
    let png = fetch_cover(runtime, &id).await;
    assert_eq!(
        (png.width, png.height),
        (1200, 2000),
        "rendered cover dimensions"
    );
    let (w, h) = (300.0, 500.0);
    assert_color_near(
        png.rgb_at_page_point(w, h, 10.0, 10.0),
        [255, 255, 255],
        "page margin",
    );
    assert_color_near(
        png.rgb_at_page_point(w, h, 50.0, 250.0),
        [31, 97, 224],
        "blue rect",
    );
    assert_color_near(
        png.rgb_at_page_point(w, h, 100.0, 250.0),
        [235, 64, 56],
        "red rect",
    );
    assert_color_near(
        png.rgb_at_page_point(w, h, 150.0, 250.0),
        [250, 204, 38],
        "yellow rect",
    );

    // Metadata: the fixture has no Info dictionary, only a single page.
    let detail = snapshot_book_detail(runtime, id.clone())
        .await
        .expect("book detail snapshot");
    let meta = detail.metadata;
    eprintln!("pdfium: smoke_pattern metadata: {meta:?}");
    assert_eq!(meta.book_id, id);
    assert_eq!(meta.book_type, "PDF");
    assert_eq!(meta.file_size, size);
    assert_eq!(meta.page_count, Some(1));
    assert!(
        meta.authors.is_empty(),
        "no authors expected: {:?}",
        meta.authors
    );
    assert_eq!(meta.description, None);

    // Navigation: no outlines, one linear unit per page.
    let nav = runtime
        .get_book_navigation(id.clone())
        .await
        .expect("navigation");
    eprintln!(
        "pdfium: smoke_pattern navigation: {} toc nodes, {} units",
        nav.toc.len(),
        nav.linear_units.len()
    );
    assert!(
        nav.toc.is_empty(),
        "smoke_pattern has no outline: {:?}",
        nav.toc
    );
    assert_eq!(nav.linear_units.len(), 1);
    assert_eq!(nav.total_weight, 1);
}

#[tokio::test]
async fn sample_document_pdf_exposes_real_metadata_cover_and_outline() {
    let Some(pdfium) = load_staged_pdfium("sample_document") else {
        return;
    };
    let harness = start_runtime(pdfium).await;
    let runtime = &harness.runtime;
    let (book, size) = import_fixture(
        runtime,
        "crates/core/tests/samples/sample_document.pdf",
        "sample_document.pdf",
    )
    .await;
    assert_eq!(book.title, "sample_document");
    let id = book.id;

    fetch_cover(runtime, &id).await;

    // Metadata from the PDF Info dictionary (/Author, /Subject, /CreationDate) plus page count.
    let detail = snapshot_book_detail(runtime, id.clone())
        .await
        .expect("book detail snapshot");
    let meta = detail.metadata;
    eprintln!("pdfium: sample_document metadata: {meta:?}");
    assert_eq!(meta.book_id, id);
    assert_eq!(meta.book_type, "PDF");
    assert_eq!(meta.file_size, size);
    assert_eq!(meta.page_count, Some(8));
    assert_eq!(meta.authors, vec!["sample".to_owned()]);
    assert_eq!(meta.description.as_deref(), Some("sample"));
    assert_eq!(meta.published_date.as_deref(), Some("2026-05-30"));

    // Navigation: six flat outline entries pointing at pages 3..=8 with /Fit destinations.
    let nav = runtime
        .get_book_navigation(id.clone())
        .await
        .expect("navigation");
    eprintln!(
        "pdfium: sample_document navigation: {} toc nodes, {} units",
        nav.toc.len(),
        nav.linear_units.len()
    );
    assert_eq!(nav.linear_units.len(), 8);
    assert_eq!(nav.total_weight, 8);
    assert!(nav.linear_units.iter().all(|unit| unit.is_linear));
    assert_eq!(nav.toc.len(), 6, "outline entries: {:?}", nav.toc);
    for (i, node) in nav.toc.iter().enumerate() {
        let expected_page = i as u32 + 2;
        assert_eq!(node.title, "sample");
        assert_eq!(node.depth, 0);
        assert_eq!(node.parent, None);
        assert_eq!(node.unit_index, Some(expected_page), "toc[{i}] unit index");
        match &node.locator {
            Some(BookAnchorDto::Pdf { page_index, target }) => {
                assert_eq!(*page_index, expected_page, "toc[{i}] page index");
                assert_eq!(*target, PdfDestDto::FitPage, "toc[{i}] destination");
            }
            other => panic!("toc[{i}] expected PDF locator, got {other:?}"),
        }
    }
}
