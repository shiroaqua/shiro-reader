use std::collections::BTreeMap;

use shiro_domain::{
    BookId, BookTitle, CommandId, GroupId, GroupSnapshot, ServerId, TagSnapshot, Timestamp,
};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    CommandEnvelope, DepKind, HistoricalCasManifestEntry, Hlc, LocalSeq, OutboxStatus,
    PauseEpoch, SnapshotChunkPayload, TimelineCursor, ValidatedRuntimeConfig,
};
use shiro_sqlite_models::DbError;
use shiro_sync_kernel::{
    AttrHlcMap, DomainSliceSnapshot, Footprint, StateTransitionEffect, TombstoneSet,
};

pub type ClientSliceBundle = (DomainSliceSnapshot, AttrHlcMap, TombstoneSet);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaseSyncMetaState {
    pub server_id: Option<ServerId>,
    pub cursor: TimelineCursor,
    pub base_max_hlc: Hlc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncRuntimeMetaState {
    pub hlc_watermark: Hlc,
    pub clock_drift_paused: bool,
    pub pending_server_pause_epoch: Option<PauseEpoch>,
    pub next_local_seq: LocalSeq,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PersistedOutboxRow {
    pub command_id: CommandId,
    pub local_seq: LocalSeq,
    pub status: OutboxStatus,
    pub ever_sent: bool,
    pub hlc: Hlc,
    pub created_at: Timestamp,
    pub envelope: CommandEnvelope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersistedOutboxDep {
    pub parent_cmd_id: CommandId,
    pub child_cmd_id: CommandId,
    pub dep_kind: DepKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PersistedConflictInboxEntry {
    pub command_id: CommandId,
    pub error_code: ErrorCode,
    pub envelope: CommandEnvelope,
    pub detected_at: Timestamp,
}

/// Strictly read-only view over `base_*` tables (ZERO insert/update/delete/clear methods).
pub struct BaseReadView<'tx, 'db> {
    tx: &'tx mut toasty::Transaction<'db>,
}

/// Write Path A/B view over `work_*`, outbox, conflict_inbox, sync_state, and pending_historical_cas (NEVER touches `base_*`).
pub struct WorkWriteView<'tx, 'db> {
    tx: &'tx mut toasty::Transaction<'db>,
}

/// Write Path B (`pub(crate)` ONLY) view over `base_*` and `base_sync_meta`.
pub(crate) struct BaseWriteView<'tx, 'db> {
    tx: &'tx mut toasty::Transaction<'db>,
}

impl<'tx, 'db> BaseReadView<'tx, 'db> {
    pub(crate) fn new(tx: &'tx mut toasty::Transaction<'db>) -> Self { Self { tx } }
    pub async fn load_sync_meta(&mut self) -> Result<BaseSyncMetaState, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn load_base_slice(&mut self, footprint: &Footprint, cfg: &ValidatedRuntimeConfig) -> Result<ClientSliceBundle, DbError> { let _ = (&mut self.tx, footprint, cfg); todo!() }
    pub async fn load_base_book_directory(&mut self) -> Result<BTreeMap<BookId, (Option<GroupId>, BookTitle)>, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn load_base_group_tree(&mut self) -> Result<Vec<GroupSnapshot>, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn load_base_tag_tree(&mut self) -> Result<Vec<TagSnapshot>, DbError> { let _ = &mut self.tx; todo!() }
}

impl<'tx, 'db> WorkWriteView<'tx, 'db> {
    pub(crate) fn new(tx: &'tx mut toasty::Transaction<'db>) -> Self { Self { tx } }
    pub async fn load_work_slice(&mut self, footprint: &Footprint, cfg: &ValidatedRuntimeConfig) -> Result<ClientSliceBundle, DbError> { let _ = (&mut self.tx, footprint, cfg); todo!() }
    pub async fn load_work_book_directory(&mut self) -> Result<BTreeMap<BookId, (Option<GroupId>, BookTitle)>, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn load_work_group_tree(&mut self) -> Result<Vec<GroupSnapshot>, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn load_work_tag_tree(&mut self) -> Result<Vec<TagSnapshot>, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn load_sync_state(&mut self) -> Result<SyncRuntimeMetaState, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn save_sync_state(&mut self, state: &SyncRuntimeMetaState) -> Result<(), DbError> { let _ = (&mut self.tx, state); todo!() }
    pub async fn load_all_outbox_rows(&mut self) -> Result<Vec<PersistedOutboxRow>, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn load_all_outbox_deps(&mut self) -> Result<Vec<PersistedOutboxDep>, DbError> { let _ = &mut self.tx; todo!() }
    pub async fn upsert_outbox_row(&mut self, row: &PersistedOutboxRow) -> Result<(), DbError> { let _ = (&mut self.tx, row); todo!() }
    pub async fn delete_outbox_rows_chunked(&mut self, command_ids: &[CommandId], cfg: &ValidatedRuntimeConfig) -> Result<(), DbError> { let _ = (&mut self.tx, command_ids, cfg); todo!() }
    pub async fn replace_outbox_deps(&mut self, child_cmd_id: CommandId, deps: &[PersistedOutboxDep]) -> Result<(), DbError> { let _ = (&mut self.tx, child_cmd_id, deps); todo!() }
    pub async fn upsert_conflict_inbox_entries(&mut self, entries: &[PersistedConflictInboxEntry]) -> Result<(), DbError> { let _ = (&mut self.tx, entries); todo!() }
    pub async fn upsert_pending_historical_cas(&mut self, entries: &[HistoricalCasManifestEntry], cfg: &ValidatedRuntimeConfig) -> Result<(), DbError> { let _ = (&mut self.tx, entries, cfg); todo!() }
    pub async fn remove_pending_historical_cas(&mut self, book_id: BookId) -> Result<(), DbError> { let _ = (&mut self.tx, book_id); todo!() }
    pub async fn apply_work_slice_mutation_four_phase(&mut self, before: &DomainSliceSnapshot, effect: &StateTransitionEffect, cfg: &ValidatedRuntimeConfig) -> Result<(), DbError> { let _ = (&mut self.tx, before, effect, cfg); todo!() }
    pub async fn clear_and_reset_work_from_snapshot_chunked(&mut self, chunks: &[SnapshotChunkPayload], cfg: &ValidatedRuntimeConfig) -> Result<(), DbError> { let _ = (&mut self.tx, chunks, cfg); todo!() }
}

impl<'tx, 'db> BaseWriteView<'tx, 'db> {
    pub(crate) fn new(tx: &'tx mut toasty::Transaction<'db>) -> Self { Self { tx } }
    pub(crate) async fn update_sync_meta(&mut self, meta: &BaseSyncMetaState) -> Result<(), DbError> { let _ = (&mut self.tx, meta); todo!() }
    pub(crate) async fn apply_base_slice_mutation_four_phase(&mut self, before: &DomainSliceSnapshot, effect: &StateTransitionEffect, cfg: &ValidatedRuntimeConfig) -> Result<(), DbError> { let _ = (&mut self.tx, before, effect, cfg); todo!() }
    pub(crate) async fn replace_base_from_checkpoint_chunked(&mut self, chunks: &[SnapshotChunkPayload], cfg: &ValidatedRuntimeConfig) -> Result<(), DbError> { let _ = (&mut self.tx, chunks, cfg); todo!() }
}
