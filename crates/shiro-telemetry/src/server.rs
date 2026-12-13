//! Server-side authoritative `fjall` LSM engine and `'static` read-only MVCC snapshot (`L4: shiro-telemetry`).

use std::{num::NonZeroUsize, path::Path};

use fjall::{Database, Keyspace, Snapshot};
use shiro_domain::{BookId, CommandId, DeviceAlias, DeviceId, Timestamp, UserId};
use shiro_protocol::{
    AppliedCommandReceipt, DeviceBookProgressDto, NonZeroServerSeq, ServerSeq,
};

use crate::{
    AuthoritativeEventBatch, BookCatalogSnapshotRecord, DeviceProfileRecord, DeviceRegistration,
    ProjectedWatermark, ProjectionWakeReconcilePlan, ServerEventRecord, ServerLsmHeadState,
    ServerTelemetryIngestBatch, TelemetryIngestAck, TelemetryStoreError,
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
    /// Opens or creates `libraries/<user_id>/fjall/` with all 10 server keyspaces, enforcing
    /// `CompressionPolicy::all(fjall::CompressionType::Lz4)` across the 4 `ks_stream_*` keyspaces.
    pub fn open(dir: &Path, owner_user_id: UserId) -> Result<Self, TelemetryStoreError> {
        let _ = (
            dir,
            owner_user_id,
            fjall::config::CompressionPolicy::all(fjall::CompressionType::Lz4),
            shiro_crypto::compute_genesis_chain_hash,
            uuid::Uuid::as_bytes,
        );
        todo!()
    }

    /// Acquires a lock-free `'static` MVCC read-only snapshot across all read keyspaces.
    pub fn snapshot(&self) -> ServerLsmSnapshot {
        let _ = &self.db;
        todo!()
    }

    /// Rule D-9(1) Step ①: Atomically commits events, receipts, catalog snapshots, and
    /// `server_clock_floor_ms` via a single `PersistMode::SyncAll` batch.
    pub fn commit_authoritative_batch(
        &mut self,
        batch: &AuthoritativeEventBatch,
    ) -> Result<(), TelemetryStoreError> {
        let _ = (
            &self.db,
            &self.ks_event_log,
            &self.ks_applied_commands,
            &self.ks_book_catalog_snapshots,
            &self.ks_actor_meta,
            batch,
        );
        todo!()
    }

    /// Registers or refreshes a device profile in `ks_devices` while preserving any existing `device_alias`.
    pub fn upsert_device_profile(
        &mut self,
        reg: &DeviceRegistration,
    ) -> Result<DeviceProfileRecord, TelemetryStoreError> {
        let _ = (&self.ks_devices, reg);
        todo!()
    }

    /// Updates or clears a device's human-readable `device_alias`, returning `Ok(None)` if unknown.
    pub fn set_device_alias(
        &mut self,
        device_id: DeviceId,
        alias: Option<DeviceAlias>,
    ) -> Result<Option<DeviceProfileRecord>, TelemetryStoreError> {
        let _ = (&self.ks_devices, device_id, alias);
        todo!()
    }

    /// Rule D-9(3): Validates ownership, idempotently writes the 4 LZ4-compressed `ks_stream_*`
    /// keyspaces, monotonically updates `ks_book_device_latest`, and refreshes `ks_devices`.
    pub fn ingest_telemetry_batch(
        &mut self,
        batch: &ServerTelemetryIngestBatch,
    ) -> Result<TelemetryIngestAck, TelemetryStoreError> {
        let _ = (
            self.owner_user_id,
            &self.ks_stream_progress,
            &self.ks_stream_interaction,
            &self.ks_stream_sensor,
            &self.ks_stream_location,
            &self.ks_book_device_latest,
            &self.ks_devices,
            batch,
        );
        todo!()
    }

    /// §1.2.4 + Rule D-9(4): Prefix-scans `ks_book_device_latest` by `book_id` joined with `ks_devices`.
    pub fn query_book_device_progress(
        &self,
        book_id: BookId,
    ) -> Result<Vec<DeviceBookProgressDto>, TelemetryStoreError> {
        let _ = (&self.ks_book_device_latest, &self.ks_devices, book_id);
        todo!()
    }

    /// Explicitly triggers a `PersistMode::SyncAll` durability barrier without closing the store.
    pub fn flush_sync(&self) -> Result<(), TelemetryStoreError> {
        let _ = &self.db;
        todo!()
    }

    /// §1.5.2: Consumes the store on hibernation/shutdown, running a final `PersistMode::SyncAll`
    /// barrier before dropping the underlying `fjall::Database`.
    pub fn close_and_drain(self) -> Result<(), TelemetryStoreError> {
        let _ = self.db;
        todo!()
    }
}

impl ServerLsmSnapshot {
    /// Reads the consistent head cursor and persisted monotonic `server_clock_floor_ms`.
    pub fn read_head_state(&self) -> Result<ServerLsmHeadState, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_event_log, &self.ks_actor_meta);
        todo!()
    }

    /// Reads the highest authoritative `ServerSeq` in `ks_event_log` (`ServerSeq::ZERO` when empty).
    pub fn head_seq(&self) -> Result<ServerSeq, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_event_log);
        todo!()
    }

    /// Reads the persisted `server_clock_floor_ms` from `ks_actor_meta`.
    pub fn server_clock_floor(&self) -> Result<Option<Timestamp>, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_actor_meta);
        todo!()
    }

    /// Rule D-8(2) Gate ③ / Rule D-9(2): O(1) point lookup in `ks_event_log[seq]`.
    pub fn get_event(
        &self,
        seq: NonZeroServerSeq,
    ) -> Result<Option<ServerEventRecord>, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_event_log, seq);
        todo!()
    }

    /// Rule D-8(3) / Rule D-9(2): Bounded ascending scan over `(after_seq ..= end_seq_inclusive]`.
    pub fn scan_events_range(
        &self,
        after_seq: ServerSeq,
        end_seq_inclusive: ServerSeq,
        limit: NonZeroUsize,
    ) -> Result<Vec<ServerEventRecord>, TelemetryStoreError> {
        let _ = (
            &self.snapshot,
            &self.ks_event_log,
            after_seq,
            end_seq_inclusive,
            limit,
        );
        todo!()
    }

    /// Point lookup in `ks_applied_commands[command_id]` for `Push` idempotency.
    pub fn get_applied_command(
        &self,
        command_id: CommandId,
    ) -> Result<Option<AppliedCommandReceipt>, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_applied_commands, command_id);
        todo!()
    }

    /// Rule D-8(3): Builds `SnapshotBegin.reconciled_commands` strictly retaining
    /// `Accepted(server_seq <= checkpoint_seq)` and terminal `Rejected(code)`.
    pub fn collect_reconciled_commands_at_checkpoint(
        &self,
        cmd_ids: &[CommandId],
        checkpoint_seq: NonZeroServerSeq,
    ) -> Result<Vec<AppliedCommandReceipt>, TelemetryStoreError> {
        let _ = (
            &self.snapshot,
            &self.ks_applied_commands,
            cmd_ids,
            checkpoint_seq,
        );
        todo!()
    }

    /// Bounded lexicographical scan of `ks_applied_commands` starting after `after_cmd_id`.
    pub fn scan_applied_commands(
        &self,
        after_cmd_id: Option<CommandId>,
        limit: NonZeroUsize,
    ) -> Result<Vec<AppliedCommandReceipt>, TelemetryStoreError> {
        let _ = (
            &self.snapshot,
            &self.ks_applied_commands,
            after_cmd_id,
            limit,
        );
        todo!()
    }

    /// Point lookup in `ks_book_catalog_snapshots[book_id]`.
    pub fn get_book_catalog_snapshot(
        &self,
        book_id: BookId,
    ) -> Result<Option<BookCatalogSnapshotRecord>, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_book_catalog_snapshots, book_id);
        todo!()
    }

    /// Rule D-8(3): Batch intersection lookup against `ks_book_catalog_snapshots` for deleted books in `T_K`.
    pub fn get_book_catalog_snapshots_batch(
        &self,
        book_ids: &[BookId],
    ) -> Result<Vec<BookCatalogSnapshotRecord>, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_book_catalog_snapshots, book_ids);
        todo!()
    }

    /// Rule D-9(2): Reconciles a projection watermark against authoritative `ks_event_log`.
    pub fn plan_projection_wake_reconcile(
        &self,
        projected: ProjectedWatermark,
    ) -> Result<ProjectionWakeReconcilePlan, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_event_log, projected);
        todo!()
    }

    /// Point lookup in `ks_devices[device_id]`.
    pub fn get_device_profile(
        &self,
        device_id: DeviceId,
    ) -> Result<Option<DeviceProfileRecord>, TelemetryStoreError> {
        let _ = (&self.snapshot, &self.ks_devices, device_id);
        todo!()
    }

    /// Prefix-scans `ks_book_device_latest` by `book_id` joined with `ks_devices` on this snapshot.
    pub fn query_book_device_progress(
        &self,
        book_id: BookId,
    ) -> Result<Vec<DeviceBookProgressDto>, TelemetryStoreError> {
        let _ = (
            &self.snapshot,
            &self.ks_book_device_latest,
            &self.ks_devices,
            book_id,
        );
        todo!()
    }
}
