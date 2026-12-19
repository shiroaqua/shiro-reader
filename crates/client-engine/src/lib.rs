//! Headless client storage, Causal DAG, Scoped Rebase, scheduler, and sync engine (`L5: client-engine`).
//!
//! Strictly zero Tauri/UI dependencies and zero `Db*` / `*_models::*` ORM leakage to `L6: apps/client/src-tauri`.

// Closed L5 -> L6 re-export whitelist (exact 9 non-ORM symbols).
pub use sqlite_models::{
    BookAuthorsView, ConnectionDrainBarrier, DbError, DrainedSqlitePath, SqliteDriverConfig,
    WalCheckpointReport, run_wal_checkpoint,
};
pub use telemetry::{ClientLsmStore, TelemetryStoreError};

pub mod cas;
pub mod config;
pub mod dag;
pub mod db;
pub mod error;
pub mod eviction;
pub mod rebase;
pub mod scheduler;
pub mod sync;
pub mod workspace;

pub use cas::{ExtractedEpubImportInfo, LocalCasRegistry, LocalCasStore};
pub use config::ClientRuntimeConfig;
pub use dag::{
    CausalEvictionPlan, DepExtractionContext, DependencyExtractionResult, FlatCausalDag,
    OutboxEdge, OutboxEntryMeta, ReadyPushCandidates,
};
pub use db::{
    BaseReadView, BaseSyncMetaState, ClientSliceBundle, ClientWriteDb, LocalWriteTx,
    PersistedConflictInboxEntry, PersistedOutboxDep, PersistedOutboxRow, SyncRuntimeMetaState,
    WorkWriteView,
};
pub use error::ClientEngineError;
pub use eviction::{
    BookEvictionHandler, BookEvictionNotice, BookEvictionReason, BookEvictionReceiver,
};
pub use rebase::{
    ClockHealOutcome, FourPhaseWritePlan, InMemoryTopologyView, InboundServerDelta,
    MonotonicServerClockAnchor, PreSendDriftDecision, RebaseOutcome, RebasePath,
    SentinelStagedRow, StagedCheckpointBundle, evaluate_pre_send_drift_gate,
    execute_local_work_replay,
};
pub use scheduler::{
    ClientNotificationEvent, CrossDeviceProgressPrompt, LibrarySchedulerActor,
    LibrarySchedulerHandle, RegionBatchDiffPayload, RegionFrame, RegionKind,
    RegionSnapshotPayload, RegionSubscription, RegionSubscriptionId, map_footprint_to_regions,
};
pub use sync::{
    CasHeadProbeOutcome, CasUploadOutcome, CatchUpPath, ContentPlaneClient, ContentPlaneLimits,
    KeepaliveMode, LiveBookAssetRequirement, SyncConnectionSnapshot, SyncEngineActor,
    SyncEngineBootstrap, SyncEngineHandle, WsSyncPhase,
};
pub use workspace::{
    WorkspaceClonePlan, WorkspaceHandle, WorkspaceState, flush_book_close_or_eviction_tail,
    open_book_instant_resume, record_local_telemetry_event,
};
