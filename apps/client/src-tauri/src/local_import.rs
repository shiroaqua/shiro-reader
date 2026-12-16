use std::{
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use shiro_book_container::{CommittedCasToken, compute_header_bound_hash};
use shiro_client_engine::{LocalCasStore, RegionKind, SyncEngineHandle, map_footprint_to_regions};
use shiro_domain::{
    BookId, BookMetadataSnapshot, BookTitle, BookType, CommandId, ContentHash, FileSize, PageCount,
};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{BookMetadataFieldPatch, LibraryCommand};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::{mpsc, watch},
};
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;

use crate::pdfium::PdfiumHandle;

pub(crate) const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const MAGIC_PEEK_BYTES: usize = 1024;
const ZIP_EOCD_MIN_LEN: usize = 22;
const ZIP_EOCD_MAX_TAIL: u64 = 65_557;
const ZIP_CD_HEADER_LEN: usize = 46;
const ZIP_MAX_CD_BYTES: u32 = 32 * 1024 * 1024;
const PDF_COVER_MAX_WIDTH: u32 = 480;
const PDF_COVER_MAX_HEIGHT: u32 = 720;
const PDF_FALLBACK_MAX_SCAN_BYTES: u64 = 4 * 1024 * 1024;

pub type ImportProgressCallback<'a> = &'a mut (dyn FnMut(u64) + Send);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedBookInfo {
    pub id: String,
    pub title: String,
    pub file_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileProbeStatus {
    Exists,
    Missing,
}

#[derive(Debug, Clone)]
pub(crate) struct ImportTarget {
    pub(crate) cas_store: Arc<LocalCasStore>,
    pub(crate) sync_engine: SyncEngineHandle,
    pub(crate) pdfium: Option<PdfiumHandle>,
    pub(crate) staging_dir: PathBuf,
    pub(crate) dirty_regions_tx: mpsc::Sender<Vec<RegionKind>>,
}

struct ExtractedContainerInfo {
    title: Option<BookTitle>,
    page_count: PageCount,
    metadata: BookMetadataSnapshot,
}

impl ImportTarget {
    pub(crate) fn staging_temp_dir(&self) -> PathBuf {
        self.staging_dir.clone()
    }

    pub(crate) async fn probe_file(&self, hash: ContentHash) -> Result<FileProbeStatus, ErrorCode> {
        let cas_store = Arc::clone(&self.cas_store);
        let result = tokio::task::spawn_blocking(move || cas_store.open_payload_reader_lazy(hash))
            .await
            .map_err(|_| ErrorCode::CommonInternalServerError)?;

        match result {
            Ok((_header, _reader)) => Ok(FileProbeStatus::Exists),
            Err(err) => {
                let code = err.error_code();
                if code == ErrorCode::BookFileNotFound {
                    Ok(FileProbeStatus::Missing)
                } else {
                    Err(code)
                }
            }
        }
    }

    pub(crate) async fn store_staged_file(
        &self,
        book_type: BookType,
        payload_size: FileSize,
        file: File,
        cancel: &CancellationToken,
        mut on_progress: Option<ImportProgressCallback<'_>>,
    ) -> Result<CommittedCasToken, ErrorCode> {
        if cancel.is_cancelled() {
            return Err(ErrorCode::ImportCancelled);
        }

        let std_file = file.into_std().await;
        let cas_store = Arc::clone(&self.cas_store);
        let cancel_clone = cancel.clone();
        let cancelled_flag = Arc::new(AtomicBool::new(false));
        let flag_clone = Arc::clone(&cancelled_flag);
        let (progress_tx, mut progress_rx) = watch::channel(0u64);

        let mut join_handle = tokio::task::spawn_blocking(move || {
            let mut reader = SyncCancellableProgressReader {
                inner: std_file,
                cancel: cancel_clone,
                cancelled_flag: flag_clone,
                bytes_read: 0,
                progress_tx,
            };
            cas_store.import_payload_fsync(book_type, payload_size, &mut reader)
        });

        let mut progress_open = on_progress.is_some();
        let join_res = loop {
            tokio::select! {
                res = &mut join_handle => break res,
                changed = progress_rx.changed(), if progress_open => {
                    match changed {
                        Ok(()) => {
                            let bytes = *progress_rx.borrow_and_update();
                            if let Some(cb) = on_progress.as_deref_mut() {
                                cb(bytes);
                            }
                        }
                        Err(_) => {
                            progress_open = false;
                        }
                    }
                }
            }
        };

        if progress_rx.has_changed().unwrap_or(false)
            && let Some(cb) = on_progress
        {
            let bytes = *progress_rx.borrow_and_update();
            cb(bytes);
        }

        match join_res {
            Ok(Ok(token)) => Ok(token),
            Ok(Err(_)) if cancelled_flag.load(Ordering::Relaxed) || cancel.is_cancelled() => {
                Err(ErrorCode::ImportCancelled)
            }
            Ok(Err(err)) => {
                warn!(error = %err, "failed to store staged book payload in CAS");
                Err(err.error_code())
            }
            Err(_) => Err(ErrorCode::CommonInternalServerError),
        }
    }

    async fn extract_container_info(
        &self,
        book_type: BookType,
        content_hash: ContentHash,
    ) -> Result<ExtractedContainerInfo, ErrorCode> {
        match book_type {
            BookType::Epub => {
                let cas_store = Arc::clone(&self.cas_store);
                let info = tokio::task::spawn_blocking(move || {
                    let extracted = cas_store.extract_epub_import_info(content_hash)?;
                    if let Some((ref bytes, _mime)) = extracted.cover_bytes
                        && let Err(err) = cas_store.write_cover_cache_atomic(content_hash, bytes)
                    {
                        warn!(error = %err, "failed to write epub cover cache");
                    }
                    Ok::<_, shiro_client_engine::ClientEngineError>(extracted)
                })
                .await
                .map_err(|_| ErrorCode::CommonInternalServerError)?
                .map_err(|err| {
                    warn!(error = %err, "failed to extract epub import info");
                    err.error_code()
                })?;

                Ok(ExtractedContainerInfo {
                    title: info.title,
                    page_count: info.page_count,
                    metadata: info.metadata,
                })
            }
            BookType::Pdf => {
                let Some(pdfium) = self.pdfium.clone() else {
                    let cas_store = Arc::clone(&self.cas_store);
                    let fallback_pages = tokio::task::spawn_blocking(move || {
                        extract_pdf_page_count_fallback(&cas_store, content_hash)
                    })
                    .await
                    .unwrap_or_else(|_| PageCount::new(0));
                    return Ok(ExtractedContainerInfo {
                        title: None,
                        page_count: fallback_pages,
                        metadata: BookMetadataSnapshot::default(),
                    });
                };
                let cas_store = Arc::clone(&self.cas_store);
                let container_path = cas_store.container_path(content_hash);
                let meta = pdfium
                    .extract_container_metadata(container_path.clone())
                    .await
                    .map_err(|err| {
                        warn!(error = %err, "failed to extract pdf import info");
                        err.error_code()
                    })?;
                if let Ok(Some((cover_bytes, _mime))) = pdfium
                    .render_container_cover(
                        container_path,
                        PDF_COVER_MAX_WIDTH,
                        PDF_COVER_MAX_HEIGHT,
                    )
                    .await
                {
                    let cas_for_cover = Arc::clone(&self.cas_store);
                    if let Err(err) = tokio::task::spawn_blocking(move || {
                        if let Err(write_err) =
                            cas_for_cover.write_cover_cache_atomic(content_hash, &cover_bytes)
                        {
                            warn!(error = %write_err, "failed to write pdf cover cache");
                        }
                    })
                    .await
                    {
                        warn!(error = %err, "pdf cover cache write task failed");
                    }
                }
                Ok(ExtractedContainerInfo {
                    title: meta.title,
                    page_count: meta.page_count,
                    metadata: meta.metadata,
                })
            }
        }
    }

    pub(crate) async fn add_book(
        &self,
        file_name: &str,
        book_type: BookType,
        content_hash: ContentHash,
        payload_size: FileSize,
    ) -> Result<ImportedBookInfo, ErrorCode> {
        let extracted = self.extract_container_info(book_type, content_hash).await?;
        let book_title = resolve_imported_book_title(
            file_name,
            content_hash,
            extracted.title.as_ref().map(BookTitle::as_str),
        )?;
        let title_str = book_title.as_str().to_owned();
        let book_id = BookId::from_uuid(Uuid::now_v7());
        let add_command_id = CommandId::from_uuid(Uuid::now_v7());

        let add_cmd = LibraryCommand::AddBook {
            book_id,
            file_hash: content_hash,
            book_type,
            file_size: payload_size,
            page_count: extracted.page_count,
            title: book_title,
            group_id: None,
        };

        let metadata_cmds = build_metadata_fanout_commands(book_id, extracted.metadata);
        let outcome = if metadata_cmds.is_empty() {
            self.sync_engine
                .submit_local_command(add_command_id, add_cmd)
                .await
                .map_err(|err| err.error_code())?
        } else {
            let mut fanout = Vec::with_capacity(1 + metadata_cmds.len());
            fanout.push((add_command_id, add_cmd));
            fanout.extend(metadata_cmds);
            self.sync_engine
                .submit_fanout_commands(fanout)
                .await
                .map_err(|err| err.error_code())?
        };
        let mut dirty_regions = vec![
            RegionKind::Bookshelf,
            RegionKind::ArchivedBooks,
            RegionKind::BookDetail(book_id),
        ];
        for kind in map_footprint_to_regions(&outcome.affected_footprint) {
            if matches!(kind, RegionKind::BookDetail(_)) && !dirty_regions.contains(&kind) {
                dirty_regions.push(kind);
            }
        }
        if let Err(err) = self.dirty_regions_tx.send(dirty_regions).await {
            warn!(error = %err, "failed to enqueue dirty regions after book import");
        }

        Ok(ImportedBookInfo {
            id: book_id.as_uuid().to_string(),
            title: title_str,
            file_hash: content_hash.to_hex(),
        })
    }
}

struct SyncCancellableProgressReader<R> {
    inner: R,
    cancel: CancellationToken,
    cancelled_flag: Arc<AtomicBool>,
    bytes_read: u64,
    progress_tx: watch::Sender<u64>,
}

impl<R: Read> Read for SyncCancellableProgressReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            self.cancelled_flag.store(true, Ordering::Relaxed);
            return Err(io::Error::other("import cancelled"));
        }

        let n = self.inner.read(buf)?;
        if n > 0 {
            self.bytes_read = self.bytes_read.saturating_add(n as u64);
            self.progress_tx.send_replace(self.bytes_read);
        }
        Ok(n)
    }
}

fn extract_pdf_page_count_fallback(cas_store: &LocalCasStore, hash: ContentHash) -> PageCount {
    let Ok((_header, mut reader)) = cas_store.open_payload_reader_lazy(hash) else {
        return PageCount::new(0);
    };
    let scan_len = usize::try_from(
        reader
            .payload_size()
            .as_u64()
            .min(PDF_FALLBACK_MAX_SCAN_BYTES),
    )
    .unwrap_or(0);
    if scan_len == 0 {
        return PageCount::new(0);
    }
    let mut bytes = vec![0u8; scan_len];
    if reader.read_exact_at(0, &mut bytes).is_err() {
        return PageCount::new(0);
    }
    PageCount::new(scan_pdf_page_count_bytes(&bytes))
}

fn scan_pdf_page_count_bytes(bytes: &[u8]) -> u32 {
    let mut max_pages_count = 0u32;
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes.get(idx..idx.saturating_add(6)) == Some(b"/Pages")
            && !bytes
                .get(idx.saturating_add(6))
                .is_some_and(u8::is_ascii_alphanumeric)
        {
            let window_start = idx.saturating_sub(128);
            let window_end = idx.saturating_add(256).min(bytes.len());
            if let Some(window) = bytes.get(window_start..window_end)
                && let Some(count) = find_pdf_count_in_window(window)
            {
                max_pages_count = max_pages_count.max(count);
            }
        }
        idx = idx.saturating_add(1);
    }
    if max_pages_count > 0 {
        return max_pages_count;
    }

    // Fallback: count leaf `/Type /Page` dictionaries (excluding `/Pages`).
    let mut leaf_pages = 0u32;
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes.get(pos..pos.saturating_add(5)) == Some(b"/Page")
            && !bytes
                .get(pos.saturating_add(5))
                .is_some_and(u8::is_ascii_alphanumeric)
        {
            leaf_pages = leaf_pages.saturating_add(1);
        }
        pos = pos.saturating_add(1);
    }
    leaf_pages
}

fn find_pdf_count_in_window(window: &[u8]) -> Option<u32> {
    let mut i = 0usize;
    while i < window.len() {
        if window.get(i..i.saturating_add(6)) == Some(b"/Count") {
            let mut j = i.saturating_add(6);
            while window.get(j).is_some_and(u8::is_ascii_whitespace) {
                j = j.saturating_add(1);
            }
            let start = j;
            while window.get(j).is_some_and(u8::is_ascii_digit) {
                j = j.saturating_add(1);
            }
            if j > start
                && let Some(raw_digits) = window.get(start..j)
                && let Ok(text) = std::str::from_utf8(raw_digits)
                && let Ok(parsed) = text.parse::<u32>()
                && parsed > 0
            {
                return Some(parsed);
            }
        }
        i = i.saturating_add(1);
    }
    None
}

fn build_metadata_fanout_commands(
    book_id: BookId,
    metadata: BookMetadataSnapshot,
) -> Vec<(CommandId, LibraryCommand)> {
    let mut commands = Vec::with_capacity(7);
    if let Some(subtitle) = metadata.subtitle {
        commands.push((
            CommandId::from_uuid(Uuid::now_v7()),
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Subtitle(Some(subtitle)),
            },
        ));
    }
    if !metadata.authors.is_empty() {
        commands.push((
            CommandId::from_uuid(Uuid::now_v7()),
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Authors(metadata.authors),
            },
        ));
    }
    if let Some(publisher) = metadata.publisher {
        commands.push((
            CommandId::from_uuid(Uuid::now_v7()),
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Publisher(Some(publisher)),
            },
        ));
    }
    if let Some(published_date) = metadata.published_date {
        commands.push((
            CommandId::from_uuid(Uuid::now_v7()),
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::PublishedDate(Some(published_date)),
            },
        ));
    }
    if let Some(language) = metadata.language {
        commands.push((
            CommandId::from_uuid(Uuid::now_v7()),
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Language(Some(language)),
            },
        ));
    }
    if let Some(description) = metadata.description {
        commands.push((
            CommandId::from_uuid(Uuid::now_v7()),
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Description(Some(description)),
            },
        ));
    }
    if let Some(identifier) = metadata.identifier {
        commands.push((
            CommandId::from_uuid(Uuid::now_v7()),
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Identifier(Some(identifier)),
            },
        ));
    }
    commands
}

/// Derives a clean book title from a file name (or display name), stripping `.pdf`/`.epub`.
pub fn derive_book_title(file_name: &str) -> Result<String, ErrorCode> {
    let base = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .trim();

    let stripped = strip_known_extension(base).trim();
    if stripped.is_empty() {
        return Err(ErrorCode::BookMissingTitle);
    }
    Ok(stripped.to_owned())
}

fn strip_known_extension(name: &str) -> &str {
    if let Some((stem, ext)) = name.rsplit_once('.')
        && (ext.eq_ignore_ascii_case("pdf") || ext.eq_ignore_ascii_case("epub"))
    {
        return stem;
    }
    name
}

/// Returns `true` when `file_name` looks like an opaque Android SAF document identifier
/// (e.g. `"100001"` from `msf:100001`, `"document"`, or `"book"`) without a `.pdf`/`.epub` extension.
pub fn is_opaque_book_file_name(file_name: &str) -> bool {
    let base = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .trim();
    if base.is_empty() {
        return true;
    }
    let lower = base.to_ascii_lowercase();
    if lower.ends_with(".pdf") || lower.ends_with(".epub") {
        return false;
    }
    if matches!(lower.as_str(), "book" | "document" | "file" | "download") {
        return true;
    }
    let tail = base.rsplit(':').next().unwrap_or(base).trim();
    !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit())
}

fn normalize_embedded_book_title(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    if normalized.ends_with(' ') {
        normalized.pop();
    }
    normalized
}

/// Sanitizes an embedded document title (e.g. EPUB `<dc:title>`) without applying
/// filesystem path splitting or extension stripping.
pub(crate) fn sanitize_embedded_book_title(raw: &str) -> Option<String> {
    let normalized = normalize_embedded_book_title(raw);
    BookTitle::parse(normalized).ok().map(BookTitle::into_inner)
}

/// Resolves the final book title for an imported container:
/// - Normal file names keep their filename-derived title.
/// - Opaque Android SAF identifiers (such as `"100001"`) attempt to use extracted embedded metadata
///   (e.g. EPUB `<dc:title>`) and otherwise fall back to `book-<short_hash>`.
pub(crate) fn resolve_imported_book_title(
    file_name: &str,
    content_hash: ContentHash,
    embedded_title: Option<&str>,
) -> Result<BookTitle, ErrorCode> {
    let initial = derive_book_title(file_name)?;
    if !is_opaque_book_file_name(file_name) {
        return BookTitle::parse(initial).map_err(|err| err.error_code());
    }

    if let Some(meta_title) = embedded_title
        && let Some(valid) = sanitize_embedded_book_title(meta_title)
        && let Ok(parsed) = BookTitle::parse(valid)
    {
        return Ok(parsed);
    }

    let hash_hex = content_hash.to_hex();
    let short_hash = hash_hex.get(..hash_hex.len().min(8)).unwrap_or(&hash_hex);
    BookTitle::parse(format!("book-{short_hash}")).map_err(|err| err.error_code())
}

fn read_u16_le(slice: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = slice.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(slice: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = slice.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn is_epub_zip(file: &mut std::fs::File) -> io::Result<bool> {
    let file_len = file.metadata()?.len();
    if file_len < ZIP_EOCD_MIN_LEN as u64 {
        return Ok(false);
    }

    let tail_len = file_len.min(ZIP_EOCD_MAX_TAIL);
    let tail_offset = file_len.saturating_sub(tail_len);
    file.seek(SeekFrom::Start(tail_offset))?;
    let mut tail = vec![0u8; tail_len as usize];
    file.read_exact(&mut tail)?;

    let mut eocd_pos = None;
    let max_start = tail.len().saturating_sub(ZIP_EOCD_MIN_LEN);
    for idx in (0..=max_start).rev() {
        let Some(sig) = tail.get(idx..idx + 4) else {
            continue;
        };
        if sig != b"PK\x05\x06" {
            continue;
        }
        let Some(comment_len) = read_u16_le(&tail, idx + 20) else {
            continue;
        };
        if idx + ZIP_EOCD_MIN_LEN + usize::from(comment_len) == tail.len() {
            eocd_pos = Some(idx);
            break;
        }
    }

    let Some(pos) = eocd_pos else {
        return Ok(false);
    };
    let Some(cd_size) = read_u32_le(&tail, pos + 12) else {
        return Ok(false);
    };
    let Some(cd_offset) = read_u32_le(&tail, pos + 16) else {
        return Ok(false);
    };
    if cd_size > ZIP_MAX_CD_BYTES {
        return Ok(false);
    }
    let Some(cd_end) = u64::from(cd_offset).checked_add(u64::from(cd_size)) else {
        return Ok(false);
    };
    if cd_end > file_len {
        return Ok(false);
    }

    file.seek(SeekFrom::Start(u64::from(cd_offset)))?;
    let mut cd_buf = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd_buf)?;

    let mut cursor = 0usize;
    while cursor + ZIP_CD_HEADER_LEN <= cd_buf.len() {
        let Some(sig) = cd_buf.get(cursor..cursor + 4) else {
            break;
        };
        if sig != b"PK\x01\x02" {
            break;
        }
        let Some(name_len) = read_u16_le(&cd_buf, cursor + 28) else {
            break;
        };
        let Some(extra_len) = read_u16_le(&cd_buf, cursor + 30) else {
            break;
        };
        let Some(comment_len) = read_u16_le(&cd_buf, cursor + 32) else {
            break;
        };
        let name_start = cursor + ZIP_CD_HEADER_LEN;
        let Some(name_end) = name_start.checked_add(usize::from(name_len)) else {
            break;
        };
        let Some(name_bytes) = cd_buf.get(name_start..name_end) else {
            break;
        };
        if name_bytes == b"META-INF/container.xml" {
            return Ok(true);
        }
        let Some(next) = name_end
            .checked_add(usize::from(extra_len))
            .and_then(|v| v.checked_add(usize::from(comment_len)))
        else {
            break;
        };
        cursor = next;
    }

    Ok(false)
}

pub(crate) fn detect_book_type_from_file(file: &mut std::fs::File) -> Result<BookType, ErrorCode> {
    file.seek(SeekFrom::Start(0))
        .map_err(|_| ErrorCode::CommonInternalServerError)?;
    let mut header = [0u8; MAGIC_PEEK_BYTES];
    let n = file
        .read(&mut header)
        .map_err(|_| ErrorCode::ImportReadFailed)?;
    if n == 0 {
        return Err(ErrorCode::BookFileUnsupported);
    }
    let peek = header.get(..n).ok_or(ErrorCode::BookFileUnsupported)?;

    if peek.starts_with(b"PK\x03\x04") {
        let is_epub = is_epub_zip(file).map_err(|_| ErrorCode::ImportReadFailed)?;
        return if is_epub {
            Ok(BookType::Epub)
        } else {
            Err(ErrorCode::BookFileUnsupported)
        };
    }

    if peek.windows(5).any(|window| window == b"%PDF-") {
        return Ok(BookType::Pdf);
    }

    Err(ErrorCode::BookFileUnsupported)
}

pub(crate) struct StagedBook {
    pub file: File,
    pub book_type: BookType,
    pub content_hash: ContentHash,
    pub payload_size: FileSize,
}

pub(crate) async fn stage_book<R>(
    temp_dir: &Path,
    mut reader: R,
    cancel: &CancellationToken,
    mut on_progress: Option<ImportProgressCallback<'_>>,
) -> Result<StagedBook, ErrorCode>
where
    R: AsyncRead + Unpin + Send,
{
    std::fs::create_dir_all(temp_dir).map_err(|_| ErrorCode::CommonInternalServerError)?;
    let mut file = File::from_std(
        tempfile::tempfile_in(temp_dir).map_err(|_| ErrorCode::CommonInternalServerError)?,
    );

    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut size: u64 = 0;

    loop {
        let n = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ErrorCode::ImportCancelled),
            result = reader.read(&mut buf) => result.map_err(|_| ErrorCode::ImportReadFailed)?,
        };
        if n == 0 {
            break;
        }

        size = size.saturating_add(n as u64);

        let Some(chunk) = buf.get(..n) else {
            return Err(ErrorCode::CommonInternalServerError);
        };
        file.write_all(chunk)
            .await
            .map_err(|_| ErrorCode::CommonInternalServerError)?;

        if let Some(cb) = on_progress.as_deref_mut() {
            cb(size);
        }
    }

    file.flush()
        .await
        .map_err(|_| ErrorCode::CommonInternalServerError)?;
    let std_clone = file
        .try_clone()
        .await
        .map_err(|_| ErrorCode::CommonInternalServerError)?
        .into_std()
        .await;

    let (book_type, payload_size, content_hash) = tokio::task::spawn_blocking(move || {
        let mut std_file = std_clone;
        let book_type = detect_book_type_from_file(&mut std_file)?;
        let payload_size = FileSize::try_new(size).map_err(|err| err.error_code())?;
        std_file
            .seek(SeekFrom::Start(0))
            .map_err(|_| ErrorCode::CommonInternalServerError)?;
        let content_hash = compute_header_bound_hash(book_type, payload_size, &mut std_file)
            .map_err(|err| err.error_code())?;
        Ok::<_, ErrorCode>((book_type, payload_size, content_hash))
    })
    .await
    .map_err(|_| ErrorCode::CommonInternalServerError)??;

    file.seek(SeekFrom::Start(0))
        .await
        .map_err(|_| ErrorCode::CommonInternalServerError)?;

    Ok(StagedBook {
        file,
        book_type,
        content_hash,
        payload_size,
    })
}

pub(crate) async fn import_reader_into_target<R>(
    target: &ImportTarget,
    file_name: &str,
    reader: R,
    cancel: Option<&CancellationToken>,
    on_progress: Option<ImportProgressCallback<'_>>,
) -> Result<ImportedBookInfo, ErrorCode>
where
    R: AsyncRead + Unpin + Send,
{
    let uncancelled = CancellationToken::new();
    let cancel = cancel.unwrap_or(&uncancelled);
    let _ = derive_book_title(file_name)?;
    let temp_dir = target.staging_temp_dir();
    let staged = stage_book(&temp_dir, reader, cancel, on_progress).await?;
    let StagedBook {
        file,
        book_type,
        content_hash,
        payload_size,
    } = staged;

    if cancel.is_cancelled() {
        return Err(ErrorCode::ImportCancelled);
    }

    if matches!(
        target.probe_file(content_hash).await?,
        FileProbeStatus::Missing
    ) {
        let _token = target
            .store_staged_file(book_type, payload_size, file, cancel, None)
            .await?;
    }

    if cancel.is_cancelled() {
        return Err(ErrorCode::ImportCancelled);
    }

    target
        .add_book(file_name, book_type, content_hash, payload_size)
        .await
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    #[test]
    fn derive_and_normalize_titles_handle_extensions_and_opaque_saf_names() {
        assert_eq!(
            derive_book_title("MultiChunkLocalBook.pdf").unwrap(),
            "MultiChunkLocalBook"
        );
        assert_eq!(derive_book_title("Book.EPUB").unwrap(), "Book");
        assert_eq!(derive_book_title("/tmp/dir/100001.pdf").unwrap(), "100001");
        assert_eq!(
            derive_book_title(".pdf").unwrap_err(),
            ErrorCode::BookMissingTitle
        );

        assert!(is_opaque_book_file_name("100001"));
        assert!(is_opaque_book_file_name("msf:100001"));
        assert!(is_opaque_book_file_name("document"));
        assert!(!is_opaque_book_file_name("100001.pdf"));
        assert!(!is_opaque_book_file_name("novel.epub"));

        assert_eq!(
            normalize_embedded_book_title("  Social\tPsychology,\n10/e  "),
            "Social Psychology, 10/e"
        );
    }

    #[test]
    fn resolve_imported_book_title_handles_embedded_metadata_and_hash_fallback() {
        assert_eq!(
            sanitize_embedded_book_title("  Social\tPsychology,\n10/e  ").as_deref(),
            Some("Social Psychology, 10/e")
        );

        let hash = ContentHash::from_bytes([0xab; 32]);
        let resolved_meta =
            resolve_imported_book_title("100001", hash, Some("Social Psychology, 10/e")).unwrap();
        assert_eq!(resolved_meta.as_str(), "Social Psychology, 10/e");

        let resolved_fallback = resolve_imported_book_title("100001", hash, None).unwrap();
        assert_eq!(resolved_fallback.as_str(), "book-abababab");

        let resolved_explicit =
            resolve_imported_book_title("100001.pdf", hash, Some("Ignored")).unwrap();
        assert_eq!(resolved_explicit.as_str(), "100001");
    }

    #[test]
    fn detect_book_type_accepts_pdf_and_reordered_epub() {
        use crate::test_support::{ZipMethod, build_zip};

        let container = br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;
        let opf = br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">urn:uuid:77777777-7777-7777-7777-777777777777</dc:identifier>
    <dc:title>Social Psychology, 10/e</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1" linear="yes"/></spine>
</package>"#;
        let ch1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Large leading chapter payload exceeding sixty-four bytes so mimetype appears well past the initial header slice.</p></body></html>"#;

        let reordered_epub = build_zip(&[
            ("OEBPS/ch1.xhtml", ch1, ZipMethod::Stored),
            ("META-INF/container.xml", container, ZipMethod::Stored),
            ("OEBPS/package.opf", opf, ZipMethod::Stored),
            ("mimetype", b"application/epub+zip", ZipMethod::Stored),
        ]);

        let mut epub_tmp = tempfile::tempfile().unwrap();
        epub_tmp.write_all(&reordered_epub).unwrap();
        assert_eq!(
            detect_book_type_from_file(&mut epub_tmp).unwrap(),
            BookType::Epub
        );

        let fixture_epub = include_bytes!("../../../../scripts/packaging/fixtures/smoke_cover.epub");
        let mut fixture_epub_tmp = tempfile::tempfile().unwrap();
        fixture_epub_tmp.write_all(fixture_epub).unwrap();
        assert_eq!(
            detect_book_type_from_file(&mut fixture_epub_tmp).unwrap(),
            BookType::Epub
        );

        let pdf = include_bytes!("../../../../scripts/packaging/fixtures/smoke_pattern.pdf");
        let mut pdf_tmp = tempfile::tempfile().unwrap();
        pdf_tmp.write_all(pdf).unwrap();
        assert_eq!(
            detect_book_type_from_file(&mut pdf_tmp).unwrap(),
            BookType::Pdf
        );

        let mut plain_tmp = tempfile::tempfile().unwrap();
        plain_tmp.write_all(b"plain text file").unwrap();
        assert_eq!(
            detect_book_type_from_file(&mut plain_tmp).unwrap_err(),
            ErrorCode::BookFileUnsupported
        );
    }

    #[tokio::test]
    async fn staging_streams_multi_chunk_books_and_cleans_up_temp_files() {
        const MULTI_CHUNK_BYTES: u64 = 128 * 1024 + 1;
        assert!(MULTI_CHUNK_BYTES > STREAM_CHUNK_BYTES as u64);

        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let pdf = include_bytes!("../../../../scripts/packaging/fixtures/smoke_pattern.pdf");
        let stream = |size| {
            AsyncReadExt::chain(
                Cursor::new(pdf),
                tokio::io::repeat(b' ').take(size - pdf.len() as u64),
            )
        };

        let staged = stage_book(dir.path(), stream(MULTI_CHUNK_BYTES), &cancel, None)
            .await
            .unwrap();
        assert_eq!(staged.book_type, BookType::Pdf);
        assert_eq!(staged.payload_size, FileSize::try_new(MULTI_CHUNK_BYTES).unwrap());
        drop(staged);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn cas_store_container_path_uses_42b_book_container_layout() {
        let dir = tempfile::tempdir().unwrap();
        let cas_store = Arc::new(
            LocalCasStore::open_or_create(
                dir.path().join("cas"),
                dir.path().join("staging"),
                dir.path().join("covers"),
            )
            .unwrap(),
        );
        let hash = ContentHash::from_bytes([0x11; 32]);
        let container_path = cas_store.container_path(hash);
        assert!(container_path.to_string_lossy().ends_with(".book"));
    }
}
