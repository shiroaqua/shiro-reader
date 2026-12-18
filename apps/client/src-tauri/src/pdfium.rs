use std::{
    fmt::Display,
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use flate2::{Compression, Crc, write::ZlibEncoder};
use pdfium_render::prelude::{
    PdfAction, PdfBookmark, PdfDestinationViewSettings, PdfDocument, PdfDocumentMetadataTagType,
    PdfRenderConfig, Pdfium, PdfiumError as PdfiumLibError,
};
use book_container::{ContainerIoError, ContainerPayloadReader};
use domain::{
    BookAuthor, BookDescription, BookMetadataSnapshot, BookPublishedDate, BookTitle, BookType,
    NavigationLocator, PageCount, PdfDestination as DomainPdfDestination,
};
use error_catalog::{CatalogMappedError, ErrorCode};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

const PDFIUM_QUEUE_CAPACITY: usize = 32;
const MAX_TOC_DEPTH: usize = 64;
const MAX_TOC_SIBLINGS: usize = 10_000;
const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

type CoverRenderResult = Result<Option<(Vec<u8>, &'static str)>, PdfiumError>;

static BUNDLED_PDFIUM_HANDLE: OnceLock<Option<PdfiumHandle>> = OnceLock::new();

#[derive(Debug, Error)]
pub enum PdfiumError {
    #[error("failed to bind bundled pdfium library: {detail}")]
    BindFailed { detail: String },
    #[error(transparent)]
    Container(#[from] ContainerIoError),
    #[error("pdf document parsing failed: {detail}")]
    ParseFailed { detail: String },
    #[error("pdfium worker thread terminated")]
    WorkerClosed,
}

impl CatalogMappedError for PdfiumError {
    fn error_code(&self) -> ErrorCode {
        match self {
            Self::Container(err) => err.error_code(),
            Self::BindFailed { .. } | Self::WorkerClosed => ErrorCode::RuntimeNotReady,
            Self::ParseFailed { .. } => ErrorCode::BookFileUnsupported,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfContainerMetadata {
    pub title: Option<BookTitle>,
    pub page_count: PageCount,
    pub metadata: BookMetadataSnapshot,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfTocNode {
    pub title: String,
    pub locator: Option<NavigationLocator>,
    pub children: Vec<PdfTocNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfContainerNavigation {
    pub page_count: PageCount,
    pub toc: Vec<PdfTocNode>,
}

#[derive(Debug)]
enum PdfiumRequest {
    ExtractMetadata {
        container_path: PathBuf,
        reply: oneshot::Sender<Result<PdfContainerMetadata, PdfiumError>>,
    },
    ExtractNavigation {
        container_path: PathBuf,
        reply: oneshot::Sender<Result<PdfContainerNavigation, PdfiumError>>,
    },
    RenderCover {
        container_path: PathBuf,
        max_width: u32,
        max_height: u32,
        reply: oneshot::Sender<CoverRenderResult>,
    },
}

/// Single-owner dedicated OS-thread PDFium handle (lock-free ownership).
#[derive(Debug, Clone)]
pub struct PdfiumHandle {
    tx: mpsc::Sender<PdfiumRequest>,
}

impl PdfiumHandle {
    pub fn spawn_bundled(resource_dir: Option<&Path>) -> Option<Self> {
        BUNDLED_PDFIUM_HANDLE
            .get_or_init(|| init_bundled_with(resource_dir, Self::spawn_from_path))
            .clone()
    }

    pub fn spawn_from_path(path: &Path) -> Result<Self, PdfiumError> {
        let library_path = path.to_path_buf();
        let (tx, rx) = mpsc::channel(PDFIUM_QUEUE_CAPACITY);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), PdfiumError>>(1);

        std::thread::Builder::new()
            .name("shiro-pdfium-worker".to_owned())
            .spawn(move || {
                let pdfium = match bind_path(&library_path) {
                    Ok(pdfium) => {
                        let _ = ready_tx.send(Ok(()));
                        pdfium
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(PdfiumError::BindFailed {
                            detail: err.to_string(),
                        }));
                        return;
                    }
                };
                run_pdfium_worker(pdfium, rx);
            })
            .map_err(|err| PdfiumError::BindFailed {
                detail: format!("failed to spawn pdfium worker thread: {err}"),
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self { tx }),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(PdfiumError::WorkerClosed),
        }
    }

    /// Rule G-3(4): Opens `.book` strictly via `ContainerPayloadReader::open` `[42..42+size)`.
    pub async fn extract_container_metadata(
        &self,
        container_path: PathBuf,
    ) -> Result<PdfContainerMetadata, PdfiumError> {
        self.dispatch(|reply| PdfiumRequest::ExtractMetadata { container_path, reply }).await
    }

    /// Rule G-3(4): Extracts PDF outline/navigation strictly via `ContainerPayloadReader::open`.
    pub async fn extract_container_navigation(
        &self,
        container_path: PathBuf,
    ) -> Result<PdfContainerNavigation, PdfiumError> {
        self.dispatch(|reply| PdfiumRequest::ExtractNavigation { container_path, reply }).await
    }

    /// Rule G-3(4): Renders page 0 cover PNG strictly via `ContainerPayloadReader::open`
    /// and pure safe Rust `flate2::{ZlibEncoder, Crc}` RGBA PNG chunk framing.
    pub async fn render_container_cover(
        &self,
        container_path: PathBuf,
        max_width: u32,
        max_height: u32,
    ) -> Result<Option<(Vec<u8>, &'static str)>, PdfiumError> {
        self.dispatch(|reply| PdfiumRequest::RenderCover {
            container_path,
            max_width,
            max_height,
            reply,
        })
        .await
    }

    async fn dispatch<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T, PdfiumError>>) -> PdfiumRequest,
    ) -> Result<T, PdfiumError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx.send(build(reply_tx)).await.map_err(|_| PdfiumError::WorkerClosed)?;
        reply_rx.await.map_err(|_| PdfiumError::WorkerClosed)?
    }
}

fn run_pdfium_worker(pdfium: Pdfium, mut rx: mpsc::Receiver<PdfiumRequest>) {
    while let Some(request) = rx.blocking_recv() {
        match request {
            PdfiumRequest::ExtractMetadata { container_path, reply } => {
                let _ = reply.send(extract_metadata_blocking(&pdfium, &container_path));
            }
            PdfiumRequest::ExtractNavigation { container_path, reply } => {
                let _ = reply.send(extract_navigation_blocking(&pdfium, &container_path));
            }
            PdfiumRequest::RenderCover { container_path, max_width, max_height, reply } => {
                let _ = reply.send(render_cover_blocking(&pdfium, &container_path, max_width, max_height));
            }
        }
    }
}

fn open_pdf_container<'a>(pdfium: &'a Pdfium, container_path: &Path) -> Result<PdfDocument<'a>, PdfiumError> {
    let (header, reader) = ContainerPayloadReader::open(container_path)?;
    if header.book_type() != BookType::Pdf {
        return Err(PdfiumError::ParseFailed { detail: "container book type is not PDF".to_owned() });
    }
    pdfium
        .load_pdf_from_reader(reader, None)
        .map_err(|err| PdfiumError::ParseFailed { detail: err.to_string() })
}

fn read_page_count(document: &PdfDocument<'_>) -> Result<u32, PdfiumError> {
    u32::try_from(document.pages().len())
        .map_err(|_| PdfiumError::ParseFailed { detail: "pdf document reported negative page count".to_owned() })
}

fn extract_metadata_blocking(pdfium: &Pdfium, container_path: &Path) -> Result<PdfContainerMetadata, PdfiumError> {
    let document = open_pdf_container(pdfium, container_path)?;
    let page_count = PageCount::new(read_page_count(&document)?);
    let meta = document.metadata();
    let read_tag = |tag_type: PdfDocumentMetadataTagType| -> Option<String> {
        meta.get(tag_type)
            .map(|tag| tag.value().trim().to_owned())
            .filter(|value| !value.is_empty())
    };

    let title = read_tag(PdfDocumentMetadataTagType::Title).and_then(|raw| BookTitle::parse(raw).ok());
    let authors = read_tag(PdfDocumentMetadataTagType::Author)
        .map(|raw| {
            raw.split(';')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .filter_map(|part| BookAuthor::parse(part.to_owned()).ok())
                .collect()
        })
        .unwrap_or_default();
    let description = read_tag(PdfDocumentMetadataTagType::Subject).and_then(|raw| BookDescription::parse(raw).ok());
    let published_date = read_tag(PdfDocumentMetadataTagType::CreationDate)
        .and_then(|raw| parse_pdf_published_date(&raw));

    Ok(PdfContainerMetadata {
        title,
        page_count,
        metadata: BookMetadataSnapshot {
            authors,
            published_date,
            description,
            ..BookMetadataSnapshot::default()
        },
    })
}

fn parse_pdf_published_date(raw: &str) -> Option<BookPublishedDate> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("D:")
        .or_else(|| trimmed.strip_prefix("d:"))
        .unwrap_or(trimmed);
    let digits: String = stripped
        .bytes()
        .take_while(u8::is_ascii_digit)
        .take(8)
        .map(char::from)
        .collect();
    if let (Some(year), Some(month), Some(day)) = (digits.get(0..4), digits.get(4..6), digits.get(6..8))
        && let Ok(parsed) = BookPublishedDate::parse(&format!("{year}-{month}-{day}"))
    {
        return Some(parsed);
    }
    if let (Some(year), Some(month)) = (digits.get(0..4), digits.get(4..6))
        && let Ok(parsed) = BookPublishedDate::parse(&format!("{year}-{month}"))
    {
        return Some(parsed);
    }
    digits
        .get(0..4)
        .and_then(|year| BookPublishedDate::parse(year).ok())
}

fn extract_navigation_blocking(pdfium: &Pdfium, container_path: &Path) -> Result<PdfContainerNavigation, PdfiumError> {
    let document = open_pdf_container(pdfium, container_path)?;
    let page_count_u32 = read_page_count(&document)?;
    let toc = document
        .bookmarks()
        .root()
        .map(|root| collect_bookmark_siblings(Some(root), page_count_u32, 0))
        .unwrap_or_default();
    Ok(PdfContainerNavigation { page_count: PageCount::new(page_count_u32), toc })
}

fn collect_bookmark_siblings(mut current: Option<PdfBookmark<'_>>, page_count: u32, depth: usize) -> Vec<PdfTocNode> {
    if depth >= MAX_TOC_DEPTH {
        return Vec::new();
    }
    let mut nodes = Vec::new();
    let mut visited = 0usize;
    while let Some(bookmark) = current {
        if visited >= MAX_TOC_SIBLINGS {
            break;
        }
        visited += 1;

        let title = bookmark.title().unwrap_or_default().trim().to_owned();
        let locator = bookmark
            .destination()
            .and_then(|dest| map_pdf_destination(&dest, page_count))
            .or_else(|| match bookmark.action()? {
                PdfAction::LocalDestination(local) => local
                    .destination()
                    .ok()
                    .and_then(|dest| map_pdf_destination(&dest, page_count)),
                _ => None,
            });
        let children = collect_bookmark_siblings(bookmark.first_child(), page_count, depth + 1);
        if !title.is_empty() || locator.is_some() || !children.is_empty() {
            nodes.push(PdfTocNode { title, locator, children });
        }
        current = bookmark.next_sibling();
    }
    nodes
}

fn map_pdf_destination(
    dest: &pdfium_render::prelude::PdfDestination<'_>,
    page_count: u32,
) -> Option<NavigationLocator> {
    let page_index = dest
        .page_index()
        .ok()
        .and_then(|idx| u32::try_from(idx).ok())
        .filter(|&idx| idx < page_count)?;
    let destination = match dest.view_settings().ok() {
        Some(
            PdfDestinationViewSettings::FitPageToWindow
            | PdfDestinationViewSettings::FitBoundsToWindow,
        ) => DomainPdfDestination::FitPage { page_index },
        Some(
            PdfDestinationViewSettings::FitPageHorizontallyToWindow(top)
            | PdfDestinationViewSettings::FitBoundsHorizontallyToWindow(top),
        ) => DomainPdfDestination::FitH {
            page_index,
            top: top.map(|p| p.value),
        },
        Some(PdfDestinationViewSettings::SpecificCoordinatesAndZoom(left, top, zoom)) => {
            DomainPdfDestination::Xyz {
                page_index,
                left: left.map(|p| p.value),
                top: top.map(|p| p.value),
                zoom,
            }
        }
        _ => DomainPdfDestination::PageOnly { page_index },
    };
    Some(NavigationLocator::Pdf { destination })
}

fn render_cover_blocking(
    pdfium: &Pdfium,
    container_path: &Path,
    max_width: u32,
    max_height: u32,
) -> CoverRenderResult {
    if max_width == 0 || max_height == 0 {
        return Ok(None);
    }
    let document = open_pdf_container(pdfium, container_path)?;
    if document.pages().is_empty() {
        return Ok(None);
    }
    let page = document.pages().get(0).map_err(|err| PdfiumError::ParseFailed { detail: err.to_string() })?;
    let max_width_i32 = i32::try_from(max_width).unwrap_or(i32::MAX);
    let max_height_i32 = i32::try_from(max_height).unwrap_or(i32::MAX);
    let render_config = PdfRenderConfig::new()
        .set_target_width(max_width_i32)
        .set_maximum_width(max_width_i32)
        .set_maximum_height(max_height_i32);
    let bitmap = page
        .render_with_config(&render_config)
        .map_err(|err| PdfiumError::ParseFailed { detail: err.to_string() })?;
    let width = u32::try_from(bitmap.width())
        .map_err(|_| PdfiumError::ParseFailed { detail: "rendered cover bitmap has negative width".to_owned() })?;
    let height = u32::try_from(bitmap.height())
        .map_err(|_| PdfiumError::ParseFailed { detail: "rendered cover bitmap has negative height".to_owned() })?;
    if width == 0 || height == 0 {
        return Ok(None);
    }
    Ok(Some((encode_rgba_png(width, height, &bitmap.as_rgba_bytes())?, "image/png")))
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, PdfiumError> {
    let row_len = usize::try_from(width)
        .ok()
        .filter(|&w| w > 0)
        .and_then(|w| w.checked_mul(4))
        .ok_or_else(|| PdfiumError::ParseFailed { detail: "png width must be positive and fit stride".to_owned() })?;
    let expected_len = usize::try_from(height)
        .ok()
        .filter(|&h| h > 0)
        .and_then(|h| row_len.checked_mul(h))
        .ok_or_else(|| PdfiumError::ParseFailed { detail: "png height must be positive and fit buffer".to_owned() })?;
    if rgba.len() != expected_len {
        return Err(PdfiumError::ParseFailed {
            detail: format!("png rgba buffer length mismatch: expected {expected_len}, got {}", rgba.len()),
        });
    }

    let [w0, w1, w2, w3] = width.to_be_bytes();
    let [h0, h1, h2, h3] = height.to_be_bytes();
    let ihdr = [w0, w1, w2, w3, h0, h1, h2, h3, 8, 6, 0, 0, 0];

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    for row in rgba.chunks_exact(row_len) {
        encoder
            .write_all(&[0u8])
            .and_then(|()| encoder.write_all(row))
            .map_err(|err| PdfiumError::ParseFailed { detail: format!("failed to compress png scanline: {err}") })?;
    }
    let compressed = encoder
        .finish()
        .map_err(|err| PdfiumError::ParseFailed { detail: format!("failed to finalize png zlib stream: {err}") })?;

    let mut out = Vec::with_capacity(PNG_SIGNATURE.len() + 25 + compressed.len() + 24);
    out.extend_from_slice(&PNG_SIGNATURE);
    write_png_chunk(&mut out, *b"IHDR", &ihdr)?;
    write_png_chunk(&mut out, *b"IDAT", &compressed)?;
    write_png_chunk(&mut out, *b"IEND", &[])?;
    Ok(out)
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) -> Result<(), PdfiumError> {
    let len = u32::try_from(data.len())
        .map_err(|_| PdfiumError::ParseFailed { detail: "png chunk length exceeds u32".to_owned() })?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let mut crc = Crc::new();
    crc.update(&chunk_type);
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
    Ok(())
}

#[cfg(target_os = "android")]
const ANDROID_PDFIUM_LIB_NAME: &str = "libpdfium.so";

#[cfg(target_os = "android")]
fn init_bundled_with<T, E: Display>(
    _resource_dir: Option<&Path>,
    loader: impl FnOnce(&Path) -> Result<T, E>,
) -> Option<T> {
    match loader(Path::new(ANDROID_PDFIUM_LIB_NAME)) {
        Ok(loaded) => Some(loaded),
        Err(err) => {
            warn!(path = ANDROID_PDFIUM_LIB_NAME, error = %err, "failed to load bundled Android Pdfium library");
            None
        }
    }
}

#[cfg(not(target_os = "android"))]
fn init_bundled_with<T, E: Display>(
    resource_dir: Option<&Path>,
    loader: impl FnOnce(&Path) -> Result<T, E>,
) -> Option<T> {
    let env_override = std::env::var("SHIRO_PDFIUM_PATH").ok();
    let candidates = resolve_desktop_candidates(resource_dir, env_override.as_deref());

    for (strategy, candidate) in &candidates {
        if candidate.is_file() {
            let location = std::path::absolute(candidate)
                .unwrap_or_else(|_| candidate.clone())
                .display()
                .to_string();
            return match loader(candidate) {
                Ok(loaded) => {
                    info!(strategy, path = %location, "loaded bundled Pdfium library");
                    Some(loaded)
                }
                Err(err) => {
                    warn!(strategy, path = %location, error = %err, "failed to load bundled Pdfium library");
                    None
                }
            };
        }
    }

    let expected = candidates
        .iter()
        .find(|(strategy, _)| *strategy == "bundled_resource_dir")
        .or_else(|| candidates.first())
        .map(|(_, path)| path.display().to_string())
        .unwrap_or_else(|| "native/pdfium".to_owned());

    warn!(path = %expected, "bundled Pdfium library not found");
    None
}

#[cfg(all(not(target_os = "android"), any(debug_assertions, test)))]
const DEV_STAGING_RELATIVE_PATH: Option<&str> = if cfg!(target_os = "windows") {
    Some("staging/windows-x64/native/pdfium.dll")
} else if cfg!(target_os = "linux") {
    Some("staging/linux-x64/native/libpdfium.so")
} else {
    None
};

/// Computes ordered candidate paths for the bundled desktop PDFium library.
///
/// In debug/test builds, an explicit `SHIRO_PDFIUM_PATH` override takes precedence so
/// developers and tests can supply a custom binary even when a staging copy exists.
/// In release builds, only the bundled resource directory is considered.
#[cfg(not(target_os = "android"))]
pub fn resolve_desktop_candidates(
    resource_dir: Option<&Path>,
    env_override: Option<&str>,
) -> Vec<(&'static str, PathBuf)> {
    let mut candidates = Vec::new();

    #[cfg(any(debug_assertions, test))]
    {
        if let Some(explicit_path) = env_override {
            let trimmed = explicit_path.trim();
            if !trimmed.is_empty() {
                candidates.push(("dev_env_override", PathBuf::from(trimmed)));
            }
        }
    }
    #[cfg(not(any(debug_assertions, test)))]
    let _ = env_override;

    if let Some(res_dir) = resource_dir {
        let native_dir = res_dir.join("native");
        candidates.push((
            "bundled_resource_dir",
            Pdfium::pdfium_platform_library_name_at_path(&native_dir),
        ));
    }

    #[cfg(any(debug_assertions, test))]
    if let Some(rel) = DEV_STAGING_RELATIVE_PATH {
        let staging = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
        candidates.push(("dev_staging", staging));
    }

    candidates
}

fn bind_path(path: &Path) -> Result<Pdfium, PdfiumLibError> {
    match Pdfium::bind_to_library(path) {
        Ok(bindings) => Ok(Pdfium::new(bindings)),
        Err(PdfiumLibError::PdfiumLibraryBindingsAlreadyInitialized) => Ok(Pdfium::default()),
        Err(err) => Err(err),
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use std::io::Read;

    use flate2::read::ZlibDecoder;

    use super::*;

    #[test]
    fn desktop_candidates_prioritize_dev_override_before_resource_dir() {
        let candidates = resolve_desktop_candidates(
            Some(Path::new("/app/resources")),
            Some("/custom/libpdfium.so"),
        );
        assert_eq!(candidates[0].0, "dev_env_override");
        assert_eq!(candidates[0].1, PathBuf::from("/custom/libpdfium.so"));
        assert_eq!(candidates[1].0, "bundled_resource_dir");
        assert!(candidates[1].1.starts_with("/app/resources/native"));
    }

    #[test]
    fn desktop_candidates_ignore_blank_env_override() {
        let candidates = resolve_desktop_candidates(Some(Path::new("/app/resources")), Some("   "));
        assert_eq!(candidates[0].0, "bundled_resource_dir");
        assert!(candidates[0].1.starts_with("/app/resources/native"));
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn desktop_candidates_resolve_dev_staging_relative_to_client_manifest() {
        let candidates = resolve_desktop_candidates(None, None);
        let staging = candidates
            .iter()
            .find(|(strategy, _)| *strategy == "dev_staging")
            .map(|(_, path)| path);

        #[cfg(target_os = "linux")]
        let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("staging/linux-x64/native/libpdfium.so");
        #[cfg(target_os = "windows")]
        let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("staging/windows-x64/native/pdfium.dll");

        assert_eq!(staging, Some(&expected));
    }

    #[test]
    fn encode_rgba_png_produces_valid_chunks_and_rejects_invalid_inputs() {
        let rgba: [u8; 8] = [255, 0, 0, 255, 0, 255, 0, 128];
        let png = encode_rgba_png(2, 1, &rgba).expect("png encoding should succeed");
        assert_eq!(&png[..8], &PNG_SIGNATURE);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..29], &[0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        let mut ihdr_crc = Crc::new();
        ihdr_crc.update(&png[12..29]);
        assert_eq!(&png[29..33], &ihdr_crc.sum().to_be_bytes());

        let idat_len = u32::from_be_bytes([png[33], png[34], png[35], png[36]]) as usize;
        assert_eq!(&png[37..41], b"IDAT");
        let mut raw = Vec::new();
        ZlibDecoder::new(&png[41..41 + idat_len])
            .read_to_end(&mut raw)
            .expect("zlib decode should succeed");
        assert_eq!(raw, vec![0, 255, 0, 0, 255, 0, 255, 0, 128]);
        assert_eq!(&png[45 + idat_len..], &[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);

        assert!(matches!(encode_rgba_png(0, 1, &[]), Err(PdfiumError::ParseFailed { .. })));
        assert!(matches!(encode_rgba_png(2, 2, &[0u8; 8]), Err(PdfiumError::ParseFailed { .. })));
    }

    #[test]
    fn pdfium_error_mapping_and_spawn_failure_paths() {
        assert_eq!(PdfiumError::BindFailed { detail: "x".to_owned() }.error_code(), ErrorCode::RuntimeNotReady);
        assert_eq!(PdfiumError::WorkerClosed.error_code(), ErrorCode::RuntimeNotReady);
        assert_eq!(PdfiumError::ParseFailed { detail: "x".to_owned() }.error_code(), ErrorCode::BookFileUnsupported);
        assert!(matches!(PdfiumError::from(ContainerIoError::HashMismatch), PdfiumError::Container(_)));

        let err = PdfiumHandle::spawn_from_path(Path::new("/nonexistent/libpdfium.so"))
            .expect_err("nonexistent pdfium path must fail");
        assert!(matches!(err, PdfiumError::BindFailed { .. }));
    }

    #[tokio::test]
    async fn handle_returns_worker_closed_when_receiver_dropped() {
        let (tx, rx) = mpsc::channel(PDFIUM_QUEUE_CAPACITY);
        drop(rx);
        let handle = PdfiumHandle { tx };
        let err = handle
            .extract_container_metadata(PathBuf::from("missing.book"))
            .await
            .expect_err("dropped worker channel must return WorkerClosed");
        assert!(matches!(err, PdfiumError::WorkerClosed));
    }
}
