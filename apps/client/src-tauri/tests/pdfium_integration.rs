//! Integration coverage that exercises [`PdfiumHandle`] with a real, staged PDFium library
//! directly against 42B-header-bound `.book` CAS containers (`ContainerPayloadReader::open`).
//!
//! When no staging directory exists the tests print a skip notice and return early.
#![cfg(test)]

use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

use pdfium_render::prelude::Pdfium;
use shiro_book_container::{CasDir, CasLayout, StagedCasFile};
use shiro_domain::{
    BookPublishedDate, BookType, FileSize, NavigationLocator, PageCount, PdfDestination,
};
use shiro_reader_client_lib::pdfium::PdfiumHandle;

const STAGING_ENV: &str = "SHIRO_PDFIUM_STAGING_DIR";
const FALLBACK_STAGING_DIR: &str =
    "/workspace/shiro-reader/apps/client/src-tauri/staging/linux-x64";
/// Dimensions of the blank placeholder cover produced when PDF rendering is unavailable.
const BLANK_COVER_DIMENSIONS: (u32, u32) = (1000, 1600);
/// Default cover bounding box matching client cover rendering limits.
const COVER_MAX_WIDTH: u32 = 2000;
const COVER_MAX_HEIGHT: u32 = 2000;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("workspace root")
        .to_path_buf()
}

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

/// Spawns the dedicated staged PDFium worker, or returns `None` (with a skip notice) when no
/// staging directory exists.
fn load_staged_pdfium(test_name: &str) -> Option<PdfiumHandle> {
    let Some(staging_dir) = locate_staging_dir() else {
        eprintln!(
            "pdfium: SKIPPING {test_name}: no staged PDFium found (set {STAGING_ENV} or stage \
             apps/client/src-tauri/staging/linux-x64/native)"
        );
        return None;
    };
    let pdfium = PdfiumHandle::spawn_bundled(Some(&staging_dir));
    assert!(
        pdfium.is_some(),
        "PdfiumHandle::spawn_bundled must succeed for staged dir {}",
        staging_dir.display()
    );
    eprintln!(
        "pdfium: spawned worker from {}",
        staging_dir.join("native").display()
    );
    pdfium
}

struct ContainerFixture {
    _tmp: tempfile::TempDir,
    container_path: PathBuf,
    payload_size: FileSize,
}

fn build_pdf_container_fixture(relative: &str) -> ContainerFixture {
    let tmp = tempfile::tempdir().expect("tempdir");
    let staging_dir = tmp.path().join("staging");
    std::fs::create_dir_all(&staging_dir).expect("create staging dir");
    let cas_dir = CasDir::open_or_create(tmp.path().join("cas"), CasLayout::Flat)
        .expect("create cas dir");
    let bytes = std::fs::read(workspace_root().join(relative))
        .unwrap_or_else(|err| panic!("read fixture {relative}: {err}"));
    let payload_size = FileSize::try_new(bytes.len() as u64).expect("non-empty pdf fixture");
    let mut reader = Cursor::new(&bytes);
    let staged = StagedCasFile::stage_from_payload(
        &staging_dir,
        BookType::Pdf,
        payload_size,
        &mut reader,
    )
    .expect("stage 42B container");
    let synced = staged.fsync_data().expect("fsync staged container");
    let token = synced
        .promote_noreplace_and_sync_dir(&cas_dir)
        .expect("promote staged container");
    let container_path = cas_dir.container_path(token.content_hash());
    assert!(
        container_path.is_file(),
        "promoted 42B container must exist at {}",
        container_path.display()
    );
    ContainerFixture {
        _tmp: tmp,
        container_path,
        payload_size,
    }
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

/// Renders and decodes page 0 of a 42B `.book` container directly via [`PdfiumHandle`].
async fn render_cover(pdfium: &PdfiumHandle, container_path: &Path, label: &str) -> DecodedPng {
    let (bytes, content_type) = pdfium
        .render_container_cover(
            container_path.to_path_buf(),
            COVER_MAX_WIDTH,
            COVER_MAX_HEIGHT,
        )
        .await
        .unwrap_or_else(|err| panic!("render_container_cover failed for {label}: {err}"))
        .unwrap_or_else(|| panic!("render_container_cover returned None for {label}"));
    assert_eq!(content_type, "image/png", "cover content type for {label}");
    let png = decode_png(&bytes);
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
        "pdfium: cover {label}: {}x{} png, {} distinct sampled colors, {non_white} non-white samples",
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
    let fixture = build_pdf_container_fixture("scripts/packaging/fixtures/smoke_pattern.pdf");
    assert!(fixture.payload_size.as_u64() > 0);

    // Cover: 300x500pt page rendered at target width 2000 capped to max height 2000.
    let png = render_cover(&pdfium, &fixture.container_path, "smoke_pattern").await;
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
    let extracted = pdfium
        .extract_container_metadata(fixture.container_path.clone())
        .await
        .expect("smoke_pattern metadata");
    eprintln!("pdfium: smoke_pattern metadata: {extracted:?}");
    assert_eq!(extracted.title, None);
    assert_eq!(extracted.page_count, PageCount::new(1));
    assert!(
        extracted.metadata.authors.is_empty(),
        "no authors expected: {:?}",
        extracted.metadata.authors
    );
    assert_eq!(extracted.metadata.description, None);

    // Navigation: no outlines, single page.
    let nav = pdfium
        .extract_container_navigation(fixture.container_path.clone())
        .await
        .expect("smoke_pattern navigation");
    eprintln!(
        "pdfium: smoke_pattern navigation: {} toc nodes, page_count={:?}",
        nav.toc.len(),
        nav.page_count
    );
    assert!(
        nav.toc.is_empty(),
        "smoke_pattern has no outline: {:?}",
        nav.toc
    );
    assert_eq!(nav.page_count, PageCount::new(1));
}

#[tokio::test]
async fn sample_document_pdf_exposes_real_metadata_cover_and_outline() {
    let Some(pdfium) = load_staged_pdfium("sample_document") else {
        return;
    };
    let fixture =
        build_pdf_container_fixture("apps/client/src-tauri/tests/samples/sample_document.pdf");
    assert!(fixture.payload_size.as_u64() > 0);

    render_cover(&pdfium, &fixture.container_path, "sample_document").await;

    // Metadata from the PDF Info dictionary (/Author, /Subject, /CreationDate) plus page count.
    let extracted = pdfium
        .extract_container_metadata(fixture.container_path.clone())
        .await
        .expect("sample_document metadata");
    eprintln!("pdfium: sample_document metadata: {extracted:?}");
    assert_eq!(extracted.page_count, PageCount::new(8));
    let authors: Vec<&str> = extracted
        .metadata
        .authors
        .iter()
        .map(|a| a.as_str())
        .collect();
    assert_eq!(authors, vec!["sample"]);
    assert_eq!(
        extracted.metadata.description.as_ref().map(|d| d.as_str()),
        Some("sample")
    );
    assert_eq!(
        extracted.metadata.published_date,
        Some(BookPublishedDate::parse("2026-05-30").expect("published date"))
    );

    // Navigation: six flat outline entries pointing at pages 3..=8 with /Fit destinations.
    let nav = pdfium
        .extract_container_navigation(fixture.container_path.clone())
        .await
        .expect("sample_document navigation");
    eprintln!(
        "pdfium: sample_document navigation: {} toc nodes, page_count={:?}",
        nav.toc.len(),
        nav.page_count
    );
    assert_eq!(nav.page_count, PageCount::new(8));
    assert_eq!(nav.toc.len(), 6, "outline entries: {:?}", nav.toc);
    for (i, node) in nav.toc.iter().enumerate() {
        let expected_page = i as u32 + 2;
        assert_eq!(node.title, "sample");
        assert!(node.children.is_empty(), "toc[{i}] expected flat outline");
        match &node.locator {
            Some(NavigationLocator::Pdf { destination }) => {
                assert_eq!(
                    *destination,
                    PdfDestination::FitPage {
                        page_index: expected_page
                    },
                    "toc[{i}] destination"
                );
            }
            other => panic!("toc[{i}] expected PDF locator, got {other:?}"),
        }
    }
}
