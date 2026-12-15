//! Dual-limit EPUB decompression sink ([`BoundedSink`]) and bounded in-process `rbook` validation
//! pool ([`EpubParserPool`]).
//!
//! Enforces `§1.5.4`, `Rule G-3(4)`, `附录 B.1`, and `workspace_contracts.md §4.8`:
//! - Staged `.book` containers are opened strictly through [`ContainerPayloadReader::open`] over
//!   the bounded `[42 .. 42 + payload_size)` payload slice rather than physical file offset 0.
//! - Decompression enforces independent per-entry and whole-book byte ceilings via
//!   [`BoundedSink`] using checked arithmetic, rejecting ZIP bombs with
//!   [`ServerError::CasPolicyRejected`] (`403 Forbidden`).
//! - Structural or CRC-32 validation failures during eager full-spine traversal map to
//!   [`ServerError::CasCorruptBook`] (`422 Unprocessable Entity`).
//! - Parsing concurrency is bounded in-process by a [`tokio::sync::Semaphore`] sized from
//!   [`EpubIngestionLimits::max_concurrent_parses`].

use std::{
    collections::HashSet,
    io::{self, Write},
    num::NonZeroUsize,
    path::Path,
    sync::Arc,
};

use rbook::epub::manifest::EpubManifestEntry;
use shiro_book_container::{ContainerPayloadReader, VerifiedContainerHeader};
use shiro_domain::{BookType, PageCount};
use tokio::sync::Semaphore;

use crate::{EpubIngestionLimits, ServerError};

/// `§1.5.4` + `workspace_contracts.md §4.8`: Dual-limit decompression sink blocking ZIP bombs
/// (`403 CasPolicyRejected`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedSink {
    entry_limit: NonZeroUsize,
    total_limit: NonZeroUsize,
    entry_written: usize,
    total_written: usize,
}

impl BoundedSink {
    /// Creates a new sink with independent per-entry and whole-book byte ceilings.
    #[must_use]
    pub const fn new(entry_limit: NonZeroUsize, total_limit: NonZeroUsize) -> Self {
        Self {
            entry_limit,
            total_limit,
            entry_written: 0,
            total_written: 0,
        }
    }

    /// Resets the per-entry byte counter before decompressing the next ZIP archive entry while
    /// preserving the cumulative whole-book byte count.
    pub fn begin_next_entry(&mut self) {
        self.entry_written = 0;
    }

    /// Accounts for a decompressed `chunk`, rejecting any single-entry or whole-book ceiling
    /// breach (or arithmetic overflow) with [`ServerError::CasPolicyRejected`] without mutating
    /// counters on failure.
    pub fn write_checked(&mut self, chunk: &[u8]) -> Result<(), ServerError> {
        let next_entry = self.entry_written.checked_add(chunk.len()).ok_or_else(|| {
            ServerError::CasPolicyRejected {
                detail: format!(
                    "EPUB entry decompressed size overflow (entry_limit={})",
                    self.entry_limit.get()
                ),
            }
        })?;
        if next_entry > self.entry_limit.get() {
            return Err(ServerError::CasPolicyRejected {
                detail: format!(
                    "EPUB entry decompressed size {next_entry} exceeds limit {}",
                    self.entry_limit.get()
                ),
            });
        }

        let next_total = self.total_written.checked_add(chunk.len()).ok_or_else(|| {
            ServerError::CasPolicyRejected {
                detail: format!(
                    "EPUB total decompressed size overflow (total_limit={})",
                    self.total_limit.get()
                ),
            }
        })?;
        if next_total > self.total_limit.get() {
            return Err(ServerError::CasPolicyRejected {
                detail: format!(
                    "EPUB total decompressed size {next_total} exceeds limit {}",
                    self.total_limit.get()
                ),
            });
        }

        self.entry_written = next_entry;
        self.total_written = next_total;
        Ok(())
    }

    #[must_use]
    pub const fn entry_limit(&self) -> NonZeroUsize {
        self.entry_limit
    }

    #[must_use]
    pub const fn total_limit(&self) -> NonZeroUsize {
        self.total_limit
    }

    #[must_use]
    pub const fn entry_written(&self) -> usize {
        self.entry_written
    }

    #[must_use]
    pub const fn total_written(&self) -> usize {
        self.total_written
    }
}

/// Output of a validated EPUB ingestion pass before CAS promotion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpubValidationResult {
    pub header: VerifiedContainerHeader,
    pub page_count: PageCount,
    pub cover_bytes: Option<(Vec<u8>, &'static str)>,
}

/// Bounded in-process `spawn_blocking` EPUB validation & cover extraction pool
/// (`rbook` `strict(false)`).
#[derive(Debug, Clone)]
pub struct EpubParserPool {
    limits: EpubIngestionLimits,
    permits: Arc<Semaphore>,
}

impl EpubParserPool {
    /// Creates a parser pool whose concurrent `spawn_blocking` tasks are capped by
    /// `limits.max_concurrent_parses`.
    #[must_use]
    pub fn new(limits: EpubIngestionLimits) -> Self {
        let permits = Arc::new(Semaphore::new(limits.max_concurrent_parses.get()));
        Self { limits, permits }
    }

    #[must_use]
    pub const fn limits(&self) -> EpubIngestionLimits {
        self.limits
    }

    /// `Rule G-3(4)` + `§1.5.4`: Validates a staged `.book` EPUB via `[42..42+size)`
    /// [`ContainerPayloadReader`] with eager full-spine CRC verification and dual-limit
    /// [`BoundedSink`].
    pub async fn validate_and_extract(
        &self,
        staged_container_path: &Path,
    ) -> Result<EpubValidationResult, ServerError> {
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| ServerError::ActorChannelClosed {
                actor: "epub_parser_pool",
            })?;
        let path = staged_container_path.to_path_buf();
        let limits = self.limits;

        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            validate_and_extract_blocking(&path, limits)
        })
        .await
        .map_err(|err| ServerError::Io {
            stage: "epub_parser_pool_join",
            source: io::Error::other(format!("EPUB parser worker task failed: {err}")),
        })?
    }
}

/// Private [`Write`] adapter over [`BoundedSink`] so `rbook`'s streaming `copy_bytes` enforces
/// per-entry and whole-book ceilings directly on decompressed chunks without adding a public
/// trait impl on [`BoundedSink`].
struct LimitTrackingWriter<'a> {
    sink: &'a mut BoundedSink,
    capture: Option<&'a mut Vec<u8>>,
    policy_violation: Option<String>,
}

impl Write for LimitTrackingWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Err(err) = self.sink.write_checked(buf) {
            let detail = match err {
                ServerError::CasPolicyRejected { detail } => detail,
                other => other.to_string(),
            };
            self.policy_violation = Some(detail.clone());
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, detail));
        }
        if let Some(target) = self.capture.as_deref_mut() {
            target.extend_from_slice(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn validate_and_extract_blocking(
    staged_container_path: &Path,
    limits: EpubIngestionLimits,
) -> Result<EpubValidationResult, ServerError> {
    let (header, reader) = ContainerPayloadReader::open(staged_container_path)?;
    if header.book_type() != BookType::Epub {
        return Err(ServerError::CasCorruptBook {
            detail: format!(
                "expected EPUB container header, got {:?}",
                header.book_type()
            ),
        });
    }

    let epub = rbook::Epub::options()
        .strict(false)
        .read(reader)
        .map_err(|err| ServerError::CasCorruptBook {
            detail: format!("failed to parse EPUB container payload: {err}"),
        })?;

    let spine = epub.spine();
    if spine.is_empty() {
        return Err(ServerError::CasCorruptBook {
            detail: "EPUB spine contains no entries".to_owned(),
        });
    }
    let page_count = u32::try_from(spine.len())
        .map(PageCount::new)
        .map_err(|_| ServerError::CasCorruptBook {
            detail: format!("EPUB spine length {} exceeds u32 range", spine.len()),
        })?;

    let cover_target = epub.manifest().cover_image().and_then(|cover| {
        canonical_cover_mime(cover.media_type()).map(|mime| (cover.index(), mime))
    });

    let mut sink = BoundedSink::new(limits.max_entry_bytes, limits.max_total_bytes);
    let mut validated_indices = HashSet::with_capacity(epub.manifest().len());
    let mut cover_bytes: Option<(Vec<u8>, &'static str)> = None;

    // 1. Eager full-spine validation in reading order (rejects dangling spine idrefs).
    for spine_entry in spine.iter() {
        let Some(manifest_entry) = spine_entry.manifest_entry() else {
            return Err(ServerError::CasCorruptBook {
                detail: format!(
                    "missing manifest entry for spine item '{}'",
                    spine_entry.idref()
                ),
            });
        };
        validate_entry_once(
            &manifest_entry,
            &mut sink,
            &mut validated_indices,
            cover_target,
            &mut cover_bytes,
        )?;
    }

    // 2. Eager validation of all remaining manifest entries (stylesheets, images, cover, etc.)
    // without double-counting entries already validated via the spine.
    for manifest_entry in epub.manifest().iter() {
        validate_entry_once(
            &manifest_entry,
            &mut sink,
            &mut validated_indices,
            cover_target,
            &mut cover_bytes,
        )?;
    }

    Ok(EpubValidationResult {
        header,
        page_count,
        cover_bytes,
    })
}

fn validate_entry_once(
    entry: &EpubManifestEntry<'_>,
    sink: &mut BoundedSink,
    validated_indices: &mut HashSet<usize>,
    cover_target: Option<(usize, &'static str)>,
    cover_bytes: &mut Option<(Vec<u8>, &'static str)>,
) -> Result<(), ServerError> {
    if !validated_indices.insert(entry.index()) {
        return Ok(());
    }
    match cover_target {
        Some((cover_idx, cover_mime)) if entry.index() == cover_idx => {
            let mut buf = Vec::new();
            stream_entry_through_sink(entry, sink, Some(&mut buf))?;
            if !buf.is_empty() {
                *cover_bytes = Some((buf, cover_mime));
            }
        }
        _ => {
            stream_entry_through_sink(entry, sink, None)?;
        }
    }
    Ok(())
}

fn stream_entry_through_sink(
    entry: &EpubManifestEntry<'_>,
    sink: &mut BoundedSink,
    capture: Option<&mut Vec<u8>>,
) -> Result<(), ServerError> {
    sink.begin_next_entry();
    let mut writer = LimitTrackingWriter {
        sink,
        capture,
        policy_violation: None,
    };
    let copy_result = entry.copy_bytes(&mut writer);
    if let Some(detail) = writer.policy_violation {
        return Err(ServerError::CasPolicyRejected { detail });
    }
    copy_result.map_err(|err| ServerError::CasCorruptBook {
        detail: format!(
            "failed to decompress or verify EPUB entry '{}' (href '{}'): {err}",
            entry.id(),
            entry.href()
        ),
    })?;
    Ok(())
}

fn canonical_cover_mime(media_type: &str) -> Option<&'static str> {
    let base = match media_type.split_once(';') {
        Some((head, _)) => head.trim(),
        None => media_type.trim(),
    };
    if base.eq_ignore_ascii_case("image/jpeg") || base.eq_ignore_ascii_case("image/jpg") {
        Some("image/jpeg")
    } else if base.eq_ignore_ascii_case("image/png") {
        Some("image/png")
    } else if base.eq_ignore_ascii_case("image/webp") {
        Some("image/webp")
    } else if base.eq_ignore_ascii_case("image/gif") {
        Some("image/gif")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nz(value: usize) -> Result<NonZeroUsize, &'static str> {
        NonZeroUsize::new(value).ok_or("expected non-zero usize")
    }

    #[test]
    fn bounded_sink_tracks_entry_and_total_and_resets_entry_counter() -> Result<(), &'static str> {
        let mut sink = BoundedSink::new(nz(4)?, nz(7)?);
        assert_eq!(sink.entry_limit().get(), 4);
        assert_eq!(sink.total_limit().get(), 7);
        assert_eq!(sink.entry_written(), 0);
        assert_eq!(sink.total_written(), 0);

        assert!(sink.write_checked(&[1, 2, 3, 4]).is_ok());
        assert_eq!(sink.entry_written(), 4);
        assert_eq!(sink.total_written(), 4);

        sink.begin_next_entry();
        assert_eq!(sink.entry_written(), 0);
        assert_eq!(sink.total_written(), 4);

        assert!(sink.write_checked(&[5, 6, 7]).is_ok());
        assert_eq!(sink.entry_written(), 3);
        assert_eq!(sink.total_written(), 7);
        Ok(())
    }

    #[test]
    fn bounded_sink_rejects_entry_limit_without_mutating_counters() -> Result<(), &'static str> {
        let mut sink = BoundedSink::new(nz(4)?, nz(16)?);
        assert!(sink.write_checked(&[1, 2, 3]).is_ok());

        let err = sink.write_checked(&[4, 5]);
        assert!(matches!(err, Err(ServerError::CasPolicyRejected { .. })));
        assert_eq!(sink.entry_written(), 3);
        assert_eq!(sink.total_written(), 3);
        Ok(())
    }

    #[test]
    fn bounded_sink_rejects_total_limit_across_entries() -> Result<(), &'static str> {
        let mut sink = BoundedSink::new(nz(4)?, nz(6)?);
        assert!(sink.write_checked(&[1, 2, 3, 4]).is_ok());
        sink.begin_next_entry();

        let err = sink.write_checked(&[5, 6, 7]);
        assert!(matches!(err, Err(ServerError::CasPolicyRejected { .. })));
        assert_eq!(sink.entry_written(), 0);
        assert_eq!(sink.total_written(), 4);
        Ok(())
    }

    #[test]
    fn bounded_sink_checked_add_blocks_usize_overflow() {
        let mut sink = BoundedSink {
            entry_limit: NonZeroUsize::MAX,
            total_limit: NonZeroUsize::MAX,
            entry_written: usize::MAX,
            total_written: usize::MAX,
        };
        let err = sink.write_checked(&[1]);
        assert!(matches!(err, Err(ServerError::CasPolicyRejected { .. })));
        assert_eq!(sink.entry_written(), usize::MAX);
        assert_eq!(sink.total_written(), usize::MAX);
    }

    #[test]
    fn epub_parser_pool_sizes_semaphore_from_limits() -> Result<(), &'static str> {
        let limits = EpubIngestionLimits {
            max_entry_bytes: nz(1024)?,
            max_total_bytes: nz(4096)?,
            max_concurrent_parses: nz(3)?,
        };
        let pool = EpubParserPool::new(limits);
        assert_eq!(pool.limits(), limits);
        assert_eq!(pool.permits.available_permits(), 3);
        Ok(())
    }
}
