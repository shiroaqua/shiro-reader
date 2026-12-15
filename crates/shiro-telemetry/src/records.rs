//! Server-side LSM payload records and wake reconciliation ADTs (`L4 -> L6`).

use serde::{Deserialize, Serialize};
use shiro_domain::{
    BookAuthor, BookId, BookLanguage, BookTitle, BookType, ChainHash, CommandId, ContentHash,
    DeviceAlias, DeviceId, DeviceModel, Timestamp,
};
use shiro_protocol::{
    AppliedCommandReceipt, BookLatestPosition, ClientPlatform, CommandEnvelope, LocalSeq,
    NonZeroServerSeq, ServerSeq, TelemetryRecord, TelemetryStreamKind, TimelineCursor,
};

use crate::TelemetryStoreError;

/// Permanent append-only authoritative event record stored in `ks_event_log`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerEventRecord {
    pub server_seq: NonZeroServerSeq,
    pub event_id: CommandId,
    pub chain_hash: ChainHash,
    pub envelope: CommandEnvelope,
}

/// Permanent minimal catalog snapshot stored in `ks_book_catalog_snapshots`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookCatalogSnapshotRecord {
    pub book_id: BookId,
    pub file_hash: ContentHash,
    pub title_snapshot: BookTitle,
    pub authors_snapshot: Vec<BookAuthor>,
    pub book_type: BookType,
    pub language: Option<BookLanguage>,
}

/// Atomic step-1 `SyncAll` persistence batch committed to `ServerLsmStore`.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthoritativeEventBatch {
    pub appended_events: Vec<ServerEventRecord>,
    pub applied_receipts: Vec<AppliedCommandReceipt>,
    pub catalog_snapshot_upserts: Vec<BookCatalogSnapshotRecord>,
    pub server_clock_floor_ms: Timestamp,
}

/// Consistent head cursor and monotonic server clock floor from `ServerLsmSnapshot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerLsmHeadState {
    pub head_cursor: TimelineCursor,
    pub server_clock_floor_ms: Option<Timestamp>,
}

/// Validated projection watermark anchor read from `Server Projection DB` (`projection_meta`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectedWatermark {
    Genesis,
    At {
        projected_seq: NonZeroServerSeq,
        projected_chain_hash: ChainHash,
    },
}

impl ProjectedWatermark {
    /// Validates `(projected_seq == 0 && hash.is_none()) || (projected_seq > 0 && hash.is_some())`;
    /// returns `Err(TelemetryStoreError)` on illegal combinations so wake reconciliation can trigger full rebuild.
    pub fn try_from_meta(
        projected_seq: ServerSeq,
        projected_chain_hash: Option<ChainHash>,
    ) -> Result<Self, TelemetryStoreError> {
        match (projected_seq.try_into_non_zero(), projected_chain_hash) {
            (None, None) => Ok(Self::Genesis),
            (Some(projected_seq), Some(projected_chain_hash)) => Ok(Self::At {
                projected_seq,
                projected_chain_hash,
            }),
            (None, Some(_)) | (Some(_), None) => {
                Err(TelemetryStoreError::InvalidProjectedWatermark)
            }
        }
    }
}

/// Deterministic wake-reconciliation plan comparing projection watermark against authoritative `ks_event_log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionWakeReconcilePlan {
    UpToDate {
        head_cursor: TimelineCursor,
    },
    CatchUpReplay {
        from_after_seq: ServerSeq,
        target_head_seq: NonZeroServerSeq,
    },
    FullRebuildRequired {
        target_head_seq: ServerSeq,
    },
}

/// Per-device profile persisted in `ks_devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceProfileRecord {
    pub device_id: DeviceId,
    pub device_model: DeviceModel,
    pub platform: ClientPlatform,
    pub last_active_at: Timestamp,
    pub device_alias: Option<DeviceAlias>,
}

/// Input payload for registering or refreshing a device profile while preserving `device_alias`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRegistration {
    pub device_id: DeviceId,
    pub device_model: DeviceModel,
    pub platform: ClientPlatform,
    pub active_at: Timestamp,
}

/// Server-side telemetry ingest batch for `ReadingPulse` / `TelemetryBatch`.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerTelemetryIngestBatch {
    pub device_id: DeviceId,
    pub received_at: Timestamp,
    pub latest_positions: Vec<BookLatestPosition>,
    pub records: Vec<TelemetryRecord>,
}

/// Per-stream highest ingested `LocalSeq` acknowledgment returned after telemetry ingestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryIngestAck {
    pub acked_cursors: Vec<(TelemetryStreamKind, LocalSeq)>,
}
