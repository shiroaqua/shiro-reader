//! Per-user `Server Projection DB` write handle, read pool, and Rule D-8(2) Gate ② pinned
//! snapshot typestate (`libraries/<user_id>/library.db`).
//!
//! Raw `toasty::Db` and `toasty::Transaction` values remain strictly private to this module:
//! - [`ProjectionWriteDb`] is single-owner (`max_pool_size = 1`), uniquely held by one
//!   `UserLibraryActor`, and begins `TransactionMode::Immediate` write transactions via `&mut self`.
//! - [`ProjectionReadPool`] opens OS-level read-only connections and enforces Gate ② ordering at
//!   compile time via [`ProjectionReadTx::pin_watermark_first`] -> [`PinnedProjectionTx`].

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use shiro_domain::{BookId, ChainHash};
use shiro_protocol::{Hlc, NonZeroServerSeq, SnapshotChunkPayload, ValidatedRuntimeConfig};
use shiro_sqlite_models::{ConnectionDrainBarrier, DbError, SqliteDriverConfig};
use shiro_sync_kernel::{
    AttrHlcMap, DomainSliceSnapshot, Footprint, StateTransitionEffect, TombstoneSet,
};
use shiro_telemetry::ProjectedWatermark;

use crate::db::projection_writeback::ServerFourPhasePlan;

/// Validated projection metadata row loaded from `ProjectionMetaRecord`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectionMetaState {
    pub watermark: ProjectedWatermark,
    pub max_hlc: Hlc,
}

/// Watermark anchor pinned by the first `ProjectionMetaRecord` `SELECT` inside a read-only
/// transaction (`Rule D-8(2)` Gate ②).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PinnedWatermarkAnchor {
    pub watermark: ProjectedWatermark,
    pub max_hlc: Hlc,
}

/// Single-owner per-user projection write DB (`libraries/<user_id>/library.db`, `max_pool_size = 1`).
/// Intentionally omits any duplication trait so only one actor can hold the write connection.
pub(crate) struct ProjectionWriteDb {
    db: toasty::Db,
    drain: Arc<ConnectionDrainBarrier>,
    db_path: PathBuf,
}

/// Exclusive `TransactionMode::Immediate` write transaction bound to [`ProjectionWriteDb`].
pub(crate) struct ProjectionWriteTx<'db> {
    tx: toasty::Transaction<'db>,
}

/// Privately encapsulated multi-connection read-only pool over `libraries/<user_id>/library.db`.
#[derive(Clone)]
pub(crate) struct ProjectionReadPool {
    db: toasty::Db,
    drain: Arc<ConnectionDrainBarrier>,
}

/// Short-lived owned read handle checked out from [`ProjectionReadPool`].
pub(crate) struct ProjectionReadHandle {
    db: toasty::Db,
}

/// Unpinned `read_only(true)` transaction; must consume `self` via [`Self::pin_watermark_first`]
/// before any snapshot export or LSM snapshot capture is permitted.
pub(crate) struct ProjectionReadTx<'db> {
    tx: toasty::Transaction<'db>,
}

/// Rule D-8(2) Gate ② Typestate: only constructible AFTER executing the pinning
/// `ProjectionMetaRecord` `SELECT` to freeze SQLite WAL snapshot `S_K`.
pub(crate) struct PinnedProjectionTx<'db> {
    tx: toasty::Transaction<'db>,
}

impl ProjectionWriteDb {
    /// Opens the per-user projection write database with `max_pool_size(1)`.
    pub(crate) async fn open(db_path: &Path, cfg: &SqliteDriverConfig) -> Result<Self, DbError> {
        let _ = (
            db_path,
            cfg,
            toasty_core::driver::operation::TransactionMode::Immediate,
        );
        todo!()
    }

    /// Begins an exclusive `TransactionMode::Immediate` write transaction.
    pub(crate) async fn begin_projection_tx(&mut self) -> Result<ProjectionWriteTx<'_>, DbError> {
        let _ = &mut self.db;
        todo!()
    }

    /// Drops the underlying write handle and returns the database path with its drain barrier for
    /// safe WAL checkpointing during actor hibernation.
    pub(crate) fn into_drain_barrier(self) -> (PathBuf, Arc<ConnectionDrainBarrier>) {
        let Self { db, drain, db_path } = self;
        drop(db);
        (db_path, drain)
    }
}

impl<'db> ProjectionWriteTx<'db> {
    /// Loads the current `(ProjectedWatermark, Hlc)` state from `ProjectionMetaRecord`.
    pub(crate) async fn load_projection_meta(&mut self) -> Result<ProjectionMetaState, DbError> {
        let _ = &mut self.tx;
        todo!()
    }

    /// Loads the chunked adjudication slice (`DomainSliceSnapshot` with 3-column `book_directory`,
    /// `AttrHlcMap`, and `TombstoneSet`) covered by `footprint`.
    pub(crate) async fn load_adjudication_slice(
        &mut self,
        footprint: &Footprint,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<(DomainSliceSnapshot, AttrHlcMap, TombstoneSet), DbError> {
        let _ = (&mut self.tx, footprint, cfg);
        todo!()
    }

    /// Applies an authoritative [`StateTransitionEffect`] using four-phase sentinel writeback
    /// chunked by [`ValidatedRuntimeConfig::relational_batch_chunk_size`].
    pub(crate) async fn apply_transition_four_phase(
        &mut self,
        before: &DomainSliceSnapshot,
        effect: &StateTransitionEffect,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<(), DbError> {
        let _ = (&mut self.tx, before, effect, cfg, ServerFourPhasePlan::plan);
        todo!()
    }

    /// Clears all `proj_models::*` tables in strict child-before-parent and leaf-to-root order
    /// and resets `ProjectionMetaRecord` to `(ServerSeq::ZERO, None, Hlc::ZERO)` (`Rule D-9(2)`).
    pub(crate) async fn clear_all_proj_tables_leaf_to_root(
        &mut self,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<(), DbError> {
        let _ = (&mut self.tx, cfg);
        todo!()
    }

    /// Advances `ProjectionMetaRecord` to `(seq, chain_hash, max_hlc)` within the active write tx.
    pub(crate) async fn update_projection_meta(
        &mut self,
        seq: NonZeroServerSeq,
        chain_hash: ChainHash,
        max_hlc: Hlc,
    ) -> Result<(), DbError> {
        let _ = (&mut self.tx, seq, chain_hash, max_hlc);
        todo!()
    }

    /// Commits the write transaction.
    pub(crate) async fn commit(self) -> Result<(), DbError> {
        let _ = self.tx;
        todo!()
    }

    /// Rolls back the write transaction.
    pub(crate) async fn rollback(self) -> Result<(), DbError> {
        let _ = self.tx;
        todo!()
    }
}

impl ProjectionReadPool {
    /// Opens a read-only connection pool sharing the per-user [`ConnectionDrainBarrier`].
    pub(crate) async fn open(
        db_path: &Path,
        cfg: &SqliteDriverConfig,
        drain: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        let _ = (db_path, cfg, drain);
        todo!()
    }

    /// Checks out a short-lived owned read handle via cheap internal handle cloning.
    pub(crate) fn checkout(&self) -> ProjectionReadHandle {
        let _ = &self.drain;
        ProjectionReadHandle {
            db: self.db.clone(),
        }
    }
}

impl ProjectionReadHandle {
    /// Begins a `read_only(true)` transaction on this checked-out handle.
    pub(crate) async fn begin_read_tx(&mut self) -> Result<ProjectionReadTx<'_>, DbError> {
        let _ = &mut self.db;
        todo!()
    }
}

impl<'db> ProjectionReadTx<'db> {
    /// Rule D-8(2) Gate ②: MUST execute single-row `ProjectionMetaRecord` `SELECT` FIRST to pin
    /// WAL snapshot `S_K` before calling `ServerLsmStore::snapshot()` or streaming chunks.
    pub(crate) async fn pin_watermark_first(
        self,
    ) -> Result<(PinnedWatermarkAnchor, PinnedProjectionTx<'db>), DbError> {
        let _ = self.tx;
        todo!()
    }
}

impl<'db> PinnedProjectionTx<'db> {
    /// Collects tombstoned book IDs (`{ B in T_K | kind == Book }`) inside the pinned WAL snapshot
    /// for intersection with `ks_book_catalog_snapshots`.
    pub(crate) async fn collect_tombstoned_book_ids(&mut self) -> Result<Vec<BookId>, DbError> {
        let _ = &mut self.tx;
        todo!()
    }

    /// Streams snapshot chunks bounded by [`ValidatedRuntimeConfig::relational_batch_chunk_size`]
    /// from the pinned WAL snapshot `S_K`.
    pub(crate) async fn export_snapshot_chunks(
        &mut self,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<Vec<SnapshotChunkPayload>, DbError> {
        let _ = (&mut self.tx, cfg);
        todo!()
    }

    /// Finishes the pinned read-only transaction and releases its SQLite WAL read-mark.
    pub(crate) async fn finish(self) -> Result<(), DbError> {
        let _ = self.tx;
        todo!()
    }
}

/// Touches `pub(crate)` projection skeleton items prior to `UserLibraryActor` wiring
/// (zero `#[allow(dead_code)]`).
pub(crate) fn verify_projection_skeleton_refs() {
    let _ = (
        ProjectionWriteDb::open,
        ProjectionWriteDb::begin_projection_tx,
        ProjectionWriteDb::into_drain_barrier,
        ProjectionWriteTx::<'static>::load_projection_meta,
        ProjectionWriteTx::<'static>::load_adjudication_slice,
        ProjectionWriteTx::<'static>::apply_transition_four_phase,
        ProjectionWriteTx::<'static>::clear_all_proj_tables_leaf_to_root,
        ProjectionWriteTx::<'static>::update_projection_meta,
        ProjectionWriteTx::<'static>::commit,
        ProjectionWriteTx::<'static>::rollback,
        ProjectionReadPool::open,
        ProjectionReadPool::checkout,
        ProjectionReadHandle::begin_read_tx,
        ProjectionReadTx::<'static>::pin_watermark_first,
        PinnedProjectionTx::<'static>::collect_tombstoned_book_ids,
        PinnedProjectionTx::<'static>::export_snapshot_chunks,
        PinnedProjectionTx::<'static>::finish,
        |state: ProjectionMetaState| (state.watermark, state.max_hlc),
        |anchor: PinnedWatermarkAnchor| (anchor.watermark, anchor.max_hlc),
        |plan: ServerFourPhasePlan| {
            (
                plan.sentinel_renames,
                plan.leaf_to_root_group_deletes,
                plan.leaf_to_root_tag_deletes,
                plan.root_to_leaf_group_inserts,
                plan.root_to_leaf_tag_inserts,
                plan.affected_live_catalog_book_ids,
            )
        },
    );
}
