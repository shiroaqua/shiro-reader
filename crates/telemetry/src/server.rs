//! Server-side authoritative `fjall` LSM engine and `'static` read-only MVCC snapshot (`L4: telemetry`).

use std::{collections::BTreeSet, num::NonZeroUsize, ops::Bound, path::Path};

use fjall::{Database, Keyspace, PersistMode, Readable, Snapshot};
use domain::{BookId, Timestamp};
use protocol::{CommandId, DeviceAlias, DeviceId, UserId};
use protocol::{
    AppliedCommandReceipt, DeviceBookProgressDto, NonZeroServerSeq, ServerSeq, TimelineCursor,
};

use crate::{
    AuthoritativeEventBatch, BookCatalogSnapshotRecord, DeviceProfileRecord, DeviceRegistration,
    ProjectedWatermark, ProjectionWakeReconcilePlan, ServerEventRecord, ServerLsmHeadState,
    ServerTelemetryIngestBatch, TelemetryIngestAck, TelemetryStoreError,
    keyspaces::{
        KEY_SERVER_CLOCK_FLOOR_MS, KS_ACTOR_META, KS_APPLIED_COMMANDS, KS_BOOK_CATALOG_SNAPSHOTS,
        KS_BOOK_DEVICE_LATEST, KS_DEVICES, KS_EVENT_LOG, KS_STREAM_INTERACTION, KS_STREAM_LOCATION,
        KS_STREAM_PROGRESS, KS_STREAM_SENSOR,
    },
    server_codec, server_writes,
};

/// §1.5.2 + 附录 B.3: Per-user authoritative server `fjall` LSM engine (STRICTLY non-`Clone`,
/// exclusively owned by a single `UserLibraryActor`).
pub struct ServerLsmStore {
    owner_user_id: UserId,
    db: Database,
    ks_event_log: Keyspace,
    ks_applied_commands: Keyspace,
    ks_book_catalog_snapshots: Keyspace,
    ks_actor_meta: Keyspace,
    ks_devices: Keyspace,
    ks_book_device_latest: Keyspace,
    ks_stream_progress: Keyspace,
    ks_stream_interaction: Keyspace,
    ks_stream_sensor: Keyspace,
    ks_stream_location: Keyspace,
}

/// Rule D-8(2) Gate ② + Rule D-9(2): `'static` read-only MVCC snapshot across server LSM
/// keyspaces (zero write APIs).
pub struct ServerLsmSnapshot {
    snapshot: Snapshot,
    ks_event_log: Keyspace,
    ks_applied_commands: Keyspace,
    ks_book_catalog_snapshots: Keyspace,
    ks_actor_meta: Keyspace,
    ks_devices: Keyspace,
    ks_book_device_latest: Keyspace,
}

impl ServerLsmStore {
    /// Opens or creates `users/<user_id>/lsm/` with all 10 server keyspaces, enforcing
    /// `CompressionPolicy::all(fjall::CompressionType::Lz4)` across the 4 `ks_stream_*` keyspaces.
    pub fn open(dir: &Path, owner_user_id: UserId) -> Result<Self, TelemetryStoreError> {
        let db = Database::builder(dir).open()?;
        Ok(Self {
            owner_user_id,
            ks_event_log: server_codec::open_lz4_keyspace(&db, KS_EVENT_LOG)?,
            ks_applied_commands: server_codec::open_lz4_keyspace(&db, KS_APPLIED_COMMANDS)?,
            ks_book_catalog_snapshots: server_codec::open_lz4_keyspace(
                &db,
                KS_BOOK_CATALOG_SNAPSHOTS,
            )?,
            ks_actor_meta: server_codec::open_lz4_keyspace(&db, KS_ACTOR_META)?,
            ks_devices: server_codec::open_lz4_keyspace(&db, KS_DEVICES)?,
            ks_book_device_latest: server_codec::open_lz4_keyspace(&db, KS_BOOK_DEVICE_LATEST)?,
            ks_stream_progress: server_codec::open_lz4_keyspace(&db, KS_STREAM_PROGRESS)?,
            ks_stream_interaction: server_codec::open_lz4_keyspace(&db, KS_STREAM_INTERACTION)?,
            ks_stream_sensor: server_codec::open_lz4_keyspace(&db, KS_STREAM_SENSOR)?,
            ks_stream_location: server_codec::open_lz4_keyspace(&db, KS_STREAM_LOCATION)?,
            db,
        })
    }

    /// Acquires a lock-free `'static` MVCC read-only snapshot across all read keyspaces.
    pub fn snapshot(&self) -> ServerLsmSnapshot {
        ServerLsmSnapshot {
            snapshot: self.db.snapshot(),
            ks_event_log: self.ks_event_log.clone(),
            ks_applied_commands: self.ks_applied_commands.clone(),
            ks_book_catalog_snapshots: self.ks_book_catalog_snapshots.clone(),
            ks_actor_meta: self.ks_actor_meta.clone(),
            ks_devices: self.ks_devices.clone(),
            ks_book_device_latest: self.ks_book_device_latest.clone(),
        }
    }

    /// Rule D-9(1) Step ①: Atomically commits events, receipts, catalog snapshots, and
    /// `server_clock_floor_ms` via a single `PersistMode::SyncAll` batch.
    pub fn commit_authoritative_batch(
        &mut self,
        batch: &AuthoritativeEventBatch,
    ) -> Result<(), TelemetryStoreError> {
        server_writes::commit_authoritative_batch_impl(
            &self.db,
            &self.ks_event_log,
            &self.ks_applied_commands,
            &self.ks_book_catalog_snapshots,
            &self.ks_actor_meta,
            batch,
        )
    }

    /// Registers or refreshes a device profile in `ks_devices` while preserving any existing `device_alias`.
    pub fn upsert_device_profile(
        &mut self,
        reg: &DeviceRegistration,
    ) -> Result<DeviceProfileRecord, TelemetryStoreError> {
        server_writes::upsert_device_profile_impl(&self.ks_devices, &self.db, reg)
    }

    /// Updates or clears a device's human-readable `device_alias`, returning `Ok(None)` if unknown.
    pub fn set_device_alias(
        &mut self,
        device_id: DeviceId,
        alias: Option<DeviceAlias>,
    ) -> Result<Option<DeviceProfileRecord>, TelemetryStoreError> {
        server_writes::set_device_alias_impl(&self.ks_devices, &self.db, device_id, alias)
    }

    /// Rule D-9(3): Validates ownership, idempotently writes the 4 LZ4-compressed `ks_stream_*`
    /// keyspaces, monotonically updates `ks_book_device_latest`, and refreshes `ks_devices`.
    pub fn ingest_telemetry_batch(
        &mut self,
        batch: &ServerTelemetryIngestBatch,
    ) -> Result<TelemetryIngestAck, TelemetryStoreError> {
        let ks = server_writes::TelemetryKeyspaces {
            progress: &self.ks_stream_progress,
            interaction: &self.ks_stream_interaction,
            sensor: &self.ks_stream_sensor,
            location: &self.ks_stream_location,
            book_device_latest: &self.ks_book_device_latest,
            devices: &self.ks_devices,
        };
        server_writes::ingest_telemetry_batch_impl(&self.db, self.owner_user_id, &ks, batch)
    }

    /// §1.2.4 + Rule D-9(4): Prefix-scans `ks_book_device_latest` by `book_id` joined with `ks_devices`.
    pub fn query_book_device_progress(
        &self,
        book_id: BookId,
    ) -> Result<Vec<DeviceBookProgressDto>, TelemetryStoreError> {
        self.snapshot().query_book_device_progress(book_id)
    }

    /// Explicitly triggers a `PersistMode::SyncAll` durability barrier without closing the store.
    pub fn flush_sync(&self) -> Result<(), TelemetryStoreError> {
        self.db.persist(PersistMode::SyncAll)?;
        Ok(())
    }

    /// §1.5.2: Consumes the store on hibernation/shutdown, running a final `PersistMode::SyncAll`
    /// barrier before dropping the underlying `fjall::Database`.
    pub fn close_and_drain(self) -> Result<(), TelemetryStoreError> {
        self.flush_sync()
    }
}

impl ServerLsmSnapshot {
    /// Reads the consistent head cursor and persisted monotonic `server_clock_floor_ms`.
    pub fn read_head_state(&self) -> Result<ServerLsmHeadState, TelemetryStoreError> {
        let head_cursor = match self.snapshot.iter(&self.ks_event_log).next_back() {
            Some(guard) => {
                let (raw_key, raw_val) = guard.into_inner()?;
                let ev = decode_event_entry(raw_key.as_ref(), raw_val.as_ref())?;
                TimelineCursor::At {
                    server_seq: ev.server_seq,
                    event_id: ev.event_id,
                    chain_hash: ev.chain_hash,
                }
            }
            None => TimelineCursor::Genesis,
        };
        let server_clock_floor_ms = self.server_clock_floor()?;
        Ok(ServerLsmHeadState {
            head_cursor,
            server_clock_floor_ms,
        })
    }

    /// Reads the highest authoritative `ServerSeq` in `ks_event_log` (`ServerSeq::ZERO` when empty).
    pub fn head_seq(&self) -> Result<ServerSeq, TelemetryStoreError> {
        match self.snapshot.iter(&self.ks_event_log).next_back() {
            Some(guard) => {
                let seq = server_codec::decode_event_seq_key(guard.key()?.as_ref())?;
                Ok(ServerSeq::new(seq.get()))
            }
            None => Ok(ServerSeq::ZERO),
        }
    }

    /// Reads the persisted `server_clock_floor_ms` from `ks_actor_meta`.
    pub fn server_clock_floor(&self) -> Result<Option<Timestamp>, TelemetryStoreError> {
        self.snapshot
            .get(&self.ks_actor_meta, KEY_SERVER_CLOCK_FLOOR_MS)?
            .map(|bytes| server_codec::decode_timestamp_be(bytes.as_ref()))
            .transpose()
    }

    /// Rule D-8(2) Gate ③ / Rule D-9(2): O(1) point lookup in `ks_event_log[seq]`.
    pub fn get_event(
        &self,
        seq: NonZeroServerSeq,
    ) -> Result<Option<ServerEventRecord>, TelemetryStoreError> {
        let key = server_codec::encode_event_seq_key(seq.get());
        self.snapshot
            .get(&self.ks_event_log, key)?
            .map(|bytes| server_codec::decode_json(KS_EVENT_LOG, bytes.as_ref()))
            .transpose()
    }

    /// Rule D-8(3) / Rule D-9(2): Bounded ascending scan over `(after_seq ..= end_seq_inclusive]`.
    pub fn scan_events_range(
        &self,
        after_seq: ServerSeq,
        end_seq_inclusive: ServerSeq,
        limit: NonZeroUsize,
    ) -> Result<Vec<ServerEventRecord>, TelemetryStoreError> {
        if after_seq.as_u64() >= end_seq_inclusive.as_u64() {
            return Ok(Vec::new());
        }
        let Some(start_seq) = after_seq.as_u64().checked_add(1) else {
            return Ok(Vec::new());
        };
        let start_key = server_codec::encode_event_seq_key(start_seq);
        let end_key = server_codec::encode_event_seq_key(end_seq_inclusive.as_u64());
        let mut events = Vec::new();
        for guard in self
            .snapshot
            .range(&self.ks_event_log, start_key..=end_key)
            .take(limit.get())
        {
            let (raw_key, raw_val) = guard.into_inner()?;
            events.push(decode_event_entry(raw_key.as_ref(), raw_val.as_ref())?);
        }
        Ok(events)
    }

    /// Point lookup in `ks_applied_commands[command_id]` for `Push` idempotency.
    pub fn get_applied_command(
        &self,
        command_id: CommandId,
    ) -> Result<Option<AppliedCommandReceipt>, TelemetryStoreError> {
        self.snapshot
            .get(&self.ks_applied_commands, command_id.into_inner().as_bytes())?
            .map(|bytes| server_codec::decode_json(KS_APPLIED_COMMANDS, bytes.as_ref()))
            .transpose()
    }

    /// Rule D-8(3): Builds `SnapshotBegin.reconciled_commands` strictly retaining
    /// `Accepted(server_seq <= checkpoint_seq)` and terminal `Rejected(code)`.
    pub fn collect_reconciled_commands_at_checkpoint(
        &self,
        cmd_ids: &[CommandId],
        checkpoint_seq: NonZeroServerSeq,
    ) -> Result<Vec<AppliedCommandReceipt>, TelemetryStoreError> {
        let mut seen = BTreeSet::new();
        let mut reconciled = Vec::new();
        for &cmd_id in cmd_ids {
            if !seen.insert(cmd_id) {
                continue;
            }
            let Some(receipt) = self.get_applied_command(cmd_id)? else {
                continue;
            };
            match receipt {
                AppliedCommandReceipt::Rejected { .. } => reconciled.push(receipt),
                AppliedCommandReceipt::Accepted { server_seq, .. }
                    if server_seq.get() <= checkpoint_seq.get() =>
                {
                    reconciled.push(receipt);
                }
                AppliedCommandReceipt::Accepted { .. } => {}
            }
        }
        Ok(reconciled)
    }

    /// Bounded lexicographical scan of `ks_applied_commands` starting after `after_cmd_id`.
    pub fn scan_applied_commands(
        &self,
        after_cmd_id: Option<CommandId>,
        limit: NonZeroUsize,
    ) -> Result<Vec<AppliedCommandReceipt>, TelemetryStoreError> {
        let start = match after_cmd_id {
            Some(cmd_id) => Bound::Excluded(*cmd_id.into_inner().as_bytes()),
            None => Bound::Unbounded,
        };
        let end: Bound<[u8; 16]> = Bound::Unbounded;
        let mut receipts = Vec::new();
        for guard in self
            .snapshot
            .range(&self.ks_applied_commands, (start, end))
            .take(limit.get())
        {
            let raw_val = guard.value()?;
            receipts.push(server_codec::decode_json(
                KS_APPLIED_COMMANDS,
                raw_val.as_ref(),
            )?);
        }
        Ok(receipts)
    }

    /// Point lookup in `ks_book_catalog_snapshots[book_id]`.
    pub fn get_book_catalog_snapshot(
        &self,
        book_id: BookId,
    ) -> Result<Option<BookCatalogSnapshotRecord>, TelemetryStoreError> {
        self.snapshot
            .get(&self.ks_book_catalog_snapshots, book_id.into_inner().as_bytes())?
            .map(|bytes| server_codec::decode_json(KS_BOOK_CATALOG_SNAPSHOTS, bytes.as_ref()))
            .transpose()
    }

    /// Rule D-8(3): Batch intersection lookup against `ks_book_catalog_snapshots` for deleted books in `T_K`.
    pub fn get_book_catalog_snapshots_batch(
        &self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookCatalogSnapshotRecord>, TelemetryStoreError> {
        let mut seen = BTreeSet::new();
        let mut records = Vec::new();
        for &book_id in book_ids {
            if !seen.insert(book_id) {
                continue;
            }
            if let Some(record) = self.get_book_catalog_snapshot(book_id)? {
                records.push(record);
            }
        }
        Ok(records)
    }

    /// Rule D-9(2): Reconciles a projection watermark against authoritative `ks_event_log`.
    pub fn plan_projection_wake_reconcile(
        &self,
        projected: ProjectedWatermark,
    ) -> Result<ProjectionWakeReconcilePlan, TelemetryStoreError> {
        let head_state = self.read_head_state()?;
        let head_seq = head_state.head_cursor.server_seq();
        match projected {
            ProjectedWatermark::Genesis => match head_seq.try_into_non_zero() {
                None => Ok(ProjectionWakeReconcilePlan::UpToDate {
                    head_cursor: TimelineCursor::Genesis,
                }),
                Some(target_head_seq) => Ok(ProjectionWakeReconcilePlan::CatchUpReplay {
                    from_after_seq: ServerSeq::ZERO,
                    target_head_seq,
                }),
            },
            ProjectedWatermark::At {
                projected_seq,
                projected_chain_hash,
            } => {
                if projected_seq.get() > head_seq.as_u64() {
                    return Ok(ProjectionWakeReconcilePlan::FullRebuildRequired {
                        target_head_seq: head_seq,
                    });
                }
                let Some(ev) = self.get_event(projected_seq)? else {
                    return Ok(ProjectionWakeReconcilePlan::FullRebuildRequired {
                        target_head_seq: head_seq,
                    });
                };
                if ev.chain_hash != projected_chain_hash {
                    return Ok(ProjectionWakeReconcilePlan::FullRebuildRequired {
                        target_head_seq: head_seq,
                    });
                }
                if projected_seq.get() == head_seq.as_u64() {
                    return Ok(ProjectionWakeReconcilePlan::UpToDate {
                        head_cursor: head_state.head_cursor,
                    });
                }
                match head_seq.try_into_non_zero() {
                    Some(target_head_seq) => Ok(ProjectionWakeReconcilePlan::CatchUpReplay {
                        from_after_seq: ServerSeq::new(projected_seq.get()),
                        target_head_seq,
                    }),
                    None => Ok(ProjectionWakeReconcilePlan::FullRebuildRequired {
                        target_head_seq: head_seq,
                    }),
                }
            }
        }
    }

    /// Point lookup in `ks_devices[device_id]`.
    pub fn get_device_profile(
        &self,
        device_id: DeviceId,
    ) -> Result<Option<DeviceProfileRecord>, TelemetryStoreError> {
        self.snapshot
            .get(&self.ks_devices, device_id.into_inner().as_bytes())?
            .map(|bytes| server_codec::decode_json(KS_DEVICES, bytes.as_ref()))
            .transpose()
    }

    /// Prefix-scans `ks_book_device_latest` by `book_id` joined with `ks_devices` on this snapshot.
    pub fn query_book_device_progress(
        &self,
        book_id: BookId,
    ) -> Result<Vec<DeviceBookProgressDto>, TelemetryStoreError> {
        server_writes::query_book_device_progress_impl(
            &self.snapshot,
            &self.ks_book_device_latest,
            &self.ks_devices,
            book_id,
        )
    }
}

fn decode_event_entry(
    raw_key: &[u8],
    raw_val: &[u8],
) -> Result<ServerEventRecord, TelemetryStoreError> {
    let key_seq = server_codec::decode_event_seq_key(raw_key)?;
    let ev: ServerEventRecord = server_codec::decode_json(KS_EVENT_LOG, raw_val)?;
    if ev.server_seq != key_seq {
        return Err(TelemetryStoreError::CorruptedEntry {
            keyspace: KS_EVENT_LOG,
            reason: format!(
                "event seq mismatch: key={}, payload={}",
                key_seq.get(),
                ev.server_seq.get()
            ),
        });
    }
    Ok(ev)
}
