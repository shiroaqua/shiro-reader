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

use std::{num::NonZeroUsize, path::Path, sync::Arc};

use shiro_book_container::{ContainerPayloadReader, VerifiedContainerHeader};
use shiro_domain::PageCount;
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
        let _ = (
            &self.permits,
            self.limits,
            staged_container_path,
            ContainerPayloadReader::open,
            std::marker::PhantomData::<rbook::Epub>,
        );
        todo!()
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
