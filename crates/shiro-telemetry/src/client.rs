//! Client single-workspace `fjall` LSM storage engine (`L4: shiro-telemetry`).
//!
//! Enforces single ownership (`ClientLsmStore` is strictly non-`Clone`) and
//! offline-safe local telemetry storage using `LocalTelemetryEvent` and
//! `LocalTelemetryRecord` without synthesizing a placeholder `UserId`.

use std::{num::NonZeroUsize, path::Path};

use fjall::{Database, Keyspace};
use shiro_domain::BookId;
use shiro_protocol::{
    BookLatestPosition, LocalSeq, LocalTelemetryEvent, LocalTelemetryRecord, TelemetryStreamKind,
};

use crate::TelemetryStoreError;

/// §1.4.5 + 附录 B.3: Client single-workspace `fjall` LSM engine (strictly non-`Clone`).
pub struct ClientLsmStore {
    db: Database,
    ks_local_book_latest: Keyspace,
    ks_raw_streams: Keyspace,
    ks_upload_cursors: Keyspace,
    next_seq_by_stream: [LocalSeq; 4],
}

impl ClientLsmStore {
    /// Open or create the `fjall` database and its 3 client keyspaces under `dir`,
    /// recovering the next monotonic `LocalSeq` per telemetry stream.
    pub fn open(dir: &Path) -> Result<Self, TelemetryStoreError> {
        let _ = dir;
        todo!()
    }

    /// §1.2.4: Point-read the local latest reading position for `book_id` without network I/O.
    pub fn get_local_book_latest(
        &self,
        book_id: BookId,
    ) -> Result<Option<BookLatestPosition>, TelemetryStoreError> {
        let _ = (&self.ks_local_book_latest, book_id);
        todo!()
    }

    /// Monotonically upsert the local latest reading position for a book; returns `Ok(true)` if
    /// written or `Ok(false)` if skipped due to an older timestamp.
    pub fn upsert_local_book_latest_monotonic(
        &mut self,
        pos: &BookLatestPosition,
    ) -> Result<bool, TelemetryStoreError> {
        let _ = (&self.ks_local_book_latest, pos);
        todo!()
    }

    /// Append a single raw local telemetry event to `ks_raw_streams` with a strictly increasing
    /// `LocalSeq`, atomically updating `ks_local_book_latest` for progress samples.
    pub fn append_raw_event(
        &mut self,
        event: LocalTelemetryEvent,
    ) -> Result<LocalTelemetryRecord, TelemetryStoreError> {
        let _ = (&self.ks_raw_streams, &mut self.next_seq_by_stream, event);
        todo!()
    }

    /// Atomically append a batch of raw local telemetry events to `ks_raw_streams`, updating
    /// `ks_local_book_latest` and optionally enforcing `PersistMode::SyncAll`.
    pub fn append_raw_batch(
        &mut self,
        events: Vec<LocalTelemetryEvent>,
        sync_all: bool,
    ) -> Result<Vec<LocalTelemetryRecord>, TelemetryStoreError> {
        let _ = (&self.db, &self.ks_raw_streams, events, sync_all);
        todo!()
    }

    /// Read raw local telemetry records for `stream_kind` with `local_seq > after_seq` in
    /// ascending order, bounded by `limit`.
    pub fn read_stream_after(
        &self,
        stream_kind: TelemetryStreamKind,
        after_seq: LocalSeq,
        limit: NonZeroUsize,
    ) -> Result<Vec<LocalTelemetryRecord>, TelemetryStoreError> {
        let _ = (&self.ks_raw_streams, stream_kind, after_seq, limit);
        todo!()
    }

    /// Read pending unacknowledged raw telemetry records across all 4 streams beyond their
    /// respective `ks_upload_cursors`, capped at `max_total_records`.
    pub fn read_pending_upload_batch(
        &self,
        max_total_records: NonZeroUsize,
    ) -> Result<Vec<LocalTelemetryRecord>, TelemetryStoreError> {
        let _ = (
            &self.ks_raw_streams,
            &self.ks_upload_cursors,
            max_total_records,
        );
        todo!()
    }

    /// Read the highest acknowledged upload `LocalSeq` for `stream_kind` (`LocalSeq::ZERO` if
    /// unset).
    pub fn get_upload_cursor(
        &self,
        stream_kind: TelemetryStreamKind,
    ) -> Result<LocalSeq, TelemetryStoreError> {
        let _ = (&self.ks_upload_cursors, stream_kind);
        todo!()
    }

    /// Read a snapshot of the acknowledged upload cursors for all 4 telemetry streams.
    pub fn get_all_upload_cursors(
        &self,
    ) -> Result<[(TelemetryStreamKind, LocalSeq); 4], TelemetryStoreError> {
        let _ = &self.ks_upload_cursors;
        todo!()
    }

    /// Monotonically advance `ks_upload_cursors` from acknowledged server cursors in a single
    /// batch without ever regressing an existing cursor.
    pub fn advance_upload_cursors(
        &mut self,
        acked_cursors: &[(TelemetryStreamKind, LocalSeq)],
    ) -> Result<(), TelemetryStoreError> {
        let _ = (&self.db, &self.ks_upload_cursors, acked_cursors);
        todo!()
    }

    /// Trigger an explicit `PersistMode::SyncAll` durability barrier without closing the store.
    pub fn flush_sync(&self) -> Result<(), TelemetryStoreError> {
        let _ = (&self.db, fjall::PersistMode::SyncAll);
        todo!()
    }

    /// Consume the store handle, execute a final `PersistMode::SyncAll` barrier, and release the
    /// underlying `fjall::Database` before workspace switch, logout, or migration.
    pub fn close_and_drain(self) -> Result<(), TelemetryStoreError> {
        let _ = (
            self.db,
            self.ks_local_book_latest,
            self.ks_raw_streams,
            self.ks_upload_cursors,
            self.next_seq_by_stream,
        );
        todo!()
    }
}
