//! Client single-workspace `fjall` LSM storage engine (`L4: shiro-telemetry`).
//!
//! Enforces single ownership (`ClientLsmStore` is strictly non-`Clone`) and
//! offline-safe local telemetry storage using `LocalTelemetryEvent` and
//! `LocalTelemetryRecord` without synthesizing a placeholder `UserId`.

use std::{
    collections::{HashMap, hash_map::Entry},
    num::NonZeroUsize,
    path::Path,
};

use fjall::{Database, Keyspace, KeyspaceCreateOptions, PersistMode};
use shiro_domain::{BookId, Timestamp};
use shiro_protocol::{
    BookLatestPosition, LocalSeq, LocalTelemetryEvent, LocalTelemetryRecord, TelemetryPayload,
    TelemetryStreamKind,
};

use crate::{
    TelemetryStoreError,
    keyspaces::{KS_LOCAL_BOOK_LATEST, KS_RAW_STREAMS, KS_UPLOAD_CURSORS},
};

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
        let db = Database::builder(dir).open()?;
        let ks_local_book_latest = open_lz4_keyspace(&db, KS_LOCAL_BOOK_LATEST)?;
        let ks_raw_streams = open_lz4_keyspace(&db, KS_RAW_STREAMS)?;
        let ks_upload_cursors = open_lz4_keyspace(&db, KS_UPLOAD_CURSORS)?;

        let mut next_seq_by_stream = [LocalSeq::ZERO; 4];
        for stream_kind in TelemetryStreamKind::ALL {
            if let Some(guard) = ks_raw_streams.prefix([stream_kind.keyspace_tag()]).next_back() {
                let key = guard.key()?;
                *stream_slot(&mut next_seq_by_stream, stream_kind) =
                    decode_raw_stream_seq(stream_kind, &key)?;
            }
        }

        Ok(Self {
            db,
            ks_local_book_latest,
            ks_raw_streams,
            ks_upload_cursors,
            next_seq_by_stream,
        })
    }

    /// §1.2.4: Point-read the local latest reading position for `book_id` without network I/O.
    pub fn get_local_book_latest(
        &self,
        book_id: BookId,
    ) -> Result<Option<BookLatestPosition>, TelemetryStoreError> {
        let Some(bytes) = self.ks_local_book_latest.get(book_id.as_uuid().as_bytes())? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    /// Monotonically upsert the local latest reading position for a book; returns `Ok(true)` if
    /// written or `Ok(false)` if skipped due to an older timestamp.
    pub fn upsert_local_book_latest_monotonic(
        &mut self,
        pos: &BookLatestPosition,
    ) -> Result<bool, TelemetryStoreError> {
        if self
            .get_local_book_latest(pos.book_id)?
            .is_some_and(|existing| pos.updated_at < existing.updated_at)
        {
            return Ok(false);
        }
        let value = serde_json::to_vec(pos)?;
        self.ks_local_book_latest
            .insert(pos.book_id.as_uuid().as_bytes().as_slice(), value)?;
        Ok(true)
    }

    /// Append a single raw local telemetry event to `ks_raw_streams` with a strictly increasing
    /// `LocalSeq`, atomically updating `ks_local_book_latest` for progress samples.
    pub fn append_raw_event(
        &mut self,
        event: LocalTelemetryEvent,
    ) -> Result<LocalTelemetryRecord, TelemetryStoreError> {
        let mut persisted = self.append_raw_batch(vec![event], false)?;
        persisted
            .pop()
            .ok_or_else(|| TelemetryStoreError::CorruptedEntry {
                keyspace: KS_RAW_STREAMS,
                reason: "single-event batch returned no record".to_owned(),
            })
    }

    /// Atomically append a batch of raw local telemetry events to `ks_raw_streams`, updating
    /// `ks_local_book_latest` and optionally enforcing `PersistMode::SyncAll`.
    pub fn append_raw_batch(
        &mut self,
        events: Vec<LocalTelemetryEvent>,
        sync_all: bool,
    ) -> Result<Vec<LocalTelemetryRecord>, TelemetryStoreError> {
        if events.is_empty() {
            if sync_all {
                self.flush_sync()?;
            }
            return Ok(Vec::new());
        }

        let mut staged_seq = self.next_seq_by_stream;
        let mut persisted = Vec::with_capacity(events.len());
        let mut latest_by_book: HashMap<BookId, (Option<Timestamp>, Option<BookLatestPosition>)> =
            HashMap::new();
        let mut wb = self.db.batch().durability(sync_all.then_some(PersistMode::SyncAll));

        for event in events {
            let stream_kind = event.stream_kind();
            let seq_slot = stream_slot(&mut staged_seq, stream_kind);
            let next_raw = seq_slot
                .as_u64()
                .checked_add(1)
                .ok_or(TelemetryStoreError::LocalSeqOverflow)?;
            let local_seq = LocalSeq::new(next_raw);
            *seq_slot = local_seq;

            if let TelemetryPayload::ProgressSample { locator, progression, .. } = &event.payload {
                let book_id = event.header.book_id;
                let entry = match latest_by_book.entry(book_id) {
                    Entry::Occupied(occ) => occ.into_mut(),
                    Entry::Vacant(vac) => {
                        let existing_ts =
                            self.get_local_book_latest(book_id)?.map(|pos| pos.updated_at);
                        vac.insert((existing_ts, None))
                    }
                };
                if entry.0.is_none_or(|ts| event.header.wall_time_ms > ts) {
                    entry.0 = Some(event.header.wall_time_ms);
                    entry.1 = Some(BookLatestPosition {
                        book_id,
                        updated_at: event.header.wall_time_ms,
                        locator: locator.clone(),
                        progression: *progression,
                    });
                }
            }

            let record = LocalTelemetryRecord {
                local_seq,
                recorded_user_id: event.recorded_user_id,
                header: event.header,
                payload: event.payload,
            };
            let key = encode_raw_stream_key(stream_kind, local_seq);
            wb.insert(&self.ks_raw_streams, key.as_slice(), serde_json::to_vec(&record)?);
            persisted.push(record);
        }

        for (book_id, (_, maybe_pos)) in latest_by_book {
            if let Some(pos) = maybe_pos {
                wb.insert(
                    &self.ks_local_book_latest,
                    book_id.as_uuid().as_bytes().as_slice(),
                    serde_json::to_vec(&pos)?,
                );
            }
        }

        wb.commit()?;
        self.next_seq_by_stream = staged_seq;
        Ok(persisted)
    }

    /// Read raw local telemetry records for `stream_kind` with `local_seq > after_seq` in
    /// ascending order, bounded by `limit`.
    pub fn read_stream_after(
        &self,
        stream_kind: TelemetryStreamKind,
        after_seq: LocalSeq,
        limit: NonZeroUsize,
    ) -> Result<Vec<LocalTelemetryRecord>, TelemetryStoreError> {
        let Some(start_raw) = after_seq.as_u64().checked_add(1) else {
            return Ok(Vec::new());
        };
        let start_key = encode_raw_stream_key(stream_kind, LocalSeq::new(start_raw));
        let end_key = encode_raw_stream_key(stream_kind, LocalSeq::new(u64::MAX));
        let cap = limit.get();
        let mut records = Vec::with_capacity(cap.min(64));

        for guard in self.ks_raw_streams.range(start_key.as_slice()..=end_key.as_slice()) {
            let (key, value) = guard.into_inner()?;
            let key_seq = decode_raw_stream_seq(stream_kind, &key)?;
            if key_seq <= after_seq {
                continue;
            }
            let record: LocalTelemetryRecord = serde_json::from_slice(&value)?;
            if record.local_seq != key_seq || record.stream_kind() != stream_kind {
                return Err(TelemetryStoreError::CorruptedEntry {
                    keyspace: KS_RAW_STREAMS,
                    reason: format!("record metadata mismatch at seq {}", key_seq.as_u64()),
                });
            }
            records.push(record);
            if records.len() >= cap {
                break;
            }
        }
        Ok(records)
    }

    /// Read pending unacknowledged raw telemetry records across all 4 streams beyond their
    /// respective `ks_upload_cursors`, capped at `max_total_records`.
    pub fn read_pending_upload_batch(
        &self,
        max_total_records: NonZeroUsize,
    ) -> Result<Vec<LocalTelemetryRecord>, TelemetryStoreError> {
        let cap = max_total_records.get();
        let mut pending = Vec::with_capacity(cap.min(64));
        for stream_kind in TelemetryStreamKind::ALL {
            let Some(remaining) = NonZeroUsize::new(cap.saturating_sub(pending.len())) else {
                break;
            };
            let cursor = self.get_upload_cursor(stream_kind)?;
            let mut records = self.read_stream_after(stream_kind, cursor, remaining)?;
            pending.append(&mut records);
        }
        Ok(pending)
    }

    /// Read the highest acknowledged upload `LocalSeq` for `stream_kind` (`LocalSeq::ZERO` if
    /// unset).
    pub fn get_upload_cursor(
        &self,
        stream_kind: TelemetryStreamKind,
    ) -> Result<LocalSeq, TelemetryStoreError> {
        let Some(bytes) = self.ks_upload_cursors.get([stream_kind.keyspace_tag()])? else {
            return Ok(LocalSeq::ZERO);
        };
        decode_cursor_seq(&bytes)
    }

    /// Read a snapshot of the acknowledged upload cursors for all 4 telemetry streams.
    pub fn get_all_upload_cursors(
        &self,
    ) -> Result<[(TelemetryStreamKind, LocalSeq); 4], TelemetryStoreError> {
        use TelemetryStreamKind as K;
        Ok([
            (K::Progress, self.get_upload_cursor(K::Progress)?),
            (K::Interaction, self.get_upload_cursor(K::Interaction)?),
            (K::Sensor, self.get_upload_cursor(K::Sensor)?),
            (K::Location, self.get_upload_cursor(K::Location)?),
        ])
    }

    /// Monotonically advance `ks_upload_cursors` from acknowledged server cursors in a single
    /// batch without ever regressing an existing cursor.
    pub fn advance_upload_cursors(
        &mut self,
        acked_cursors: &[(TelemetryStreamKind, LocalSeq)],
    ) -> Result<(), TelemetryStoreError> {
        if acked_cursors.is_empty() {
            return Ok(());
        }

        let mut merged: [Option<LocalSeq>; 4] = [None; 4];
        for &(stream_kind, acked_seq) in acked_cursors {
            let slot = stream_slot(&mut merged, stream_kind);
            *slot = Some(slot.map_or(acked_seq, |prev| prev.max(acked_seq)));
        }

        let mut wb = self.db.batch();
        for stream_kind in TelemetryStreamKind::ALL {
            let Some(acked_seq) = *stream_slot(&mut merged, stream_kind) else {
                continue;
            };
            let current = self.get_upload_cursor(stream_kind)?;
            let next = current.max(acked_seq);
            if next > current {
                wb.insert(
                    &self.ks_upload_cursors,
                    [stream_kind.keyspace_tag()].as_slice(),
                    next.as_u64().to_be_bytes().as_slice(),
                );
            }
        }
        wb.commit()?;
        Ok(())
    }

    /// Trigger an explicit `PersistMode::SyncAll` durability barrier without closing the store.
    pub fn flush_sync(&self) -> Result<(), TelemetryStoreError> {
        self.db.persist(PersistMode::SyncAll)?;
        Ok(())
    }

    /// Consume the store handle, execute a final `PersistMode::SyncAll` barrier, and release the
    /// underlying `fjall::Database` before workspace switch, logout, or migration.
    pub fn close_and_drain(self) -> Result<(), TelemetryStoreError> {
        self.db.persist(PersistMode::SyncAll)?;
        drop(self);
        Ok(())
    }
}

fn open_lz4_keyspace(db: &Database, name: &str) -> Result<Keyspace, TelemetryStoreError> {
    Ok(db.keyspace(name, || {
        KeyspaceCreateOptions::default().data_block_compression_policy(
            fjall::config::CompressionPolicy::all(fjall::CompressionType::Lz4),
        )
    })?)
}

fn stream_slot<T>(slots: &mut [T; 4], kind: TelemetryStreamKind) -> &mut T {
    let [progress, interaction, sensor, location] = slots;
    match kind {
        TelemetryStreamKind::Progress => progress,
        TelemetryStreamKind::Interaction => interaction,
        TelemetryStreamKind::Sensor => sensor,
        TelemetryStreamKind::Location => location,
    }
}

fn encode_raw_stream_key(stream_kind: TelemetryStreamKind, seq: LocalSeq) -> [u8; 9] {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = seq.as_u64().to_be_bytes();
    [stream_kind.keyspace_tag(), b0, b1, b2, b3, b4, b5, b6, b7]
}

fn decode_raw_stream_seq(
    expected_kind: TelemetryStreamKind,
    key: &[u8],
) -> Result<LocalSeq, TelemetryStoreError> {
    let [tag, b0, b1, b2, b3, b4, b5, b6, b7] =
        <[u8; 9]>::try_from(key).map_err(|_| TelemetryStoreError::CorruptedEntry {
            keyspace: KS_RAW_STREAMS,
            reason: format!("expected 9-byte raw stream key, got {} bytes", key.len()),
        })?;
    if tag != expected_kind.keyspace_tag() {
        return Err(TelemetryStoreError::CorruptedEntry {
            keyspace: KS_RAW_STREAMS,
            reason: format!(
                "stream tag mismatch: expected {}, got {tag}",
                expected_kind.keyspace_tag()
            ),
        });
    }
    Ok(LocalSeq::new(u64::from_be_bytes([b0, b1, b2, b3, b4, b5, b6, b7])))
}

fn decode_cursor_seq(bytes: &[u8]) -> Result<LocalSeq, TelemetryStoreError> {
    let raw = <[u8; 8]>::try_from(bytes).map_err(|_| TelemetryStoreError::CorruptedEntry {
        keyspace: KS_UPLOAD_CURSORS,
        reason: format!("expected 8-byte upload cursor, got {} bytes", bytes.len()),
    })?;
    Ok(LocalSeq::new(u64::from_be_bytes(raw)))
}
