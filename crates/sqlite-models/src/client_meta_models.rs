//! Client-only synchronization metadata Toasty models.

use uuid::Uuid;

use crate::scalars::{
    DbBookId, DbBookType, DbCanonicalEnvelope, DbChainHash, DbCommandId, DbContentHash, DbDepKind,
    DbFileSize, DbHlc, DbLocalSeq, DbOutboxStatusTag, DbServerId, DbServerSeq, DbTimestamp,
};

/// Singleton base-snapshot synchronization metadata (`base_sync_meta`).
#[derive(Debug, toasty::Model)]
#[table = "base_sync_meta"]
pub struct BaseSyncMetaRecord {
    #[key]
    pub singleton_id: u32,
    pub server_id: Option<DbServerId>,
    pub base_seq: DbServerSeq,
    pub base_event_id: Option<DbCommandId>,
    pub base_chain_hash: Option<DbChainHash>,
    pub base_max_hlc: DbHlc,
}

/// Pending local command waiting in the client outbox (`pending_outbox`).
#[derive(Debug, toasty::Model)]
#[table = "pending_outbox"]
pub struct PendingOutboxRecord {
    #[key]
    pub command_id: DbCommandId,
    #[unique]
    pub local_seq: DbLocalSeq,
    #[index]
    pub status_tag: DbOutboxStatusTag,
    pub ever_sent: bool,
    pub push_batch_id: Option<Uuid>,
    pub pending_blobs_json: Option<String>,
    pub unmet_parent_count: Option<u64>,
    pub envelope: DbCanonicalEnvelope,
    pub hlc: DbHlc,
    pub created_at: DbTimestamp,
}

/// Directed causal or ordering dependency edge between pending outbox commands (`outbox_deps`).
#[derive(Debug, toasty::Model)]
#[table = "outbox_deps"]
#[key(parent_cmd_id, child_cmd_id)]
pub struct OutboxDepRecord {
    pub parent_cmd_id: DbCommandId,
    #[index]
    pub child_cmd_id: DbCommandId,
    pub dep_kind: DbDepKind,
}

/// Persisted hard-rejected command awaiting user inspection (`conflict_inbox`).
#[derive(Debug, toasty::Model)]
#[table = "conflict_inbox"]
pub struct ConflictInboxRecord {
    #[key]
    pub command_id: DbCommandId,
    pub error_code: String,
    pub envelope: DbCanonicalEnvelope,
    pub detected_at: DbTimestamp,
}

/// Singleton local synchronization runtime state (`sync_state`).
#[derive(Debug, toasty::Model)]
#[table = "sync_state"]
pub struct SyncStateRecord {
    #[key]
    pub singleton_id: u32,
    pub hlc_watermark: DbHlc,
    pub clock_drift_paused: bool,
    pub pending_server_pause_epoch: Option<u64>,
    pub next_local_seq: DbLocalSeq,
}

/// Historical CAS asset queued for deferred fetch/upload (`pending_historical_cas`).
#[derive(Debug, toasty::Model)]
#[table = "pending_historical_cas"]
pub struct PendingHistoricalCasRecord {
    #[key]
    pub book_id: DbBookId,
    #[index]
    pub file_hash: DbContentHash,
    pub book_type: DbBookType,
    pub file_size: DbFileSize,
}
