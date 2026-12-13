//! Control Plane WebSocket frames and Path B checkpoint payloads.
//!
//! Aligns with `§1.2.2`, `§1.2.4`, `Rule D-7`, `Rule D-8`, `Rule D-9`, and
//! `workspace_contracts.md §4.4(b)`.

use serde::{Deserialize, Serialize};
use shiro_domain::{
    BookId, BookMetadataSnapshot, BookSnapshot, BookSpanSnapshot, BookTagSnapshot, BookType,
    BookmarkSnapshot, ChainHash, CommandId, ContentHash, DeviceId, DeviceModel, FileSize,
    GroupSnapshot, ServerId, TagSnapshot, Timestamp, UserId,
};
use shiro_error_catalog::ErrorCode;

use crate::{
    AttrKey, BookLatestPosition, ChunkIndex, ClientPlatform, CommandEnvelope,
    DeviceBookProgressDto, Hlc, LocalSeq, NonZeroServerSeq, PauseEpoch, PushBatchId, QueryId,
    ServerSeq, TelemetryRecord, TelemetryStreamKind, TimelineCursor, Tombstone,
};

/// Rule G-6(1) + Rule D-5(1): deterministic per-command receipt for a `Push` batch.
///
/// `Accepted` carries the accepted [`CommandEnvelope`] verbatim to support client
/// head-matching (`server_env == head`) and chain verification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
pub enum PushCommandAck {
    Accepted {
        command_id: CommandId,
        server_seq: NonZeroServerSeq,
        chain_hash: ChainHash,
        envelope: CommandEnvelope,
    },
    Rejected {
        command_id: CommandId,
        code: ErrorCode,
    },
}

/// Rule D-8(3): in-flight command reconciliation receipt delivered in `SnapshotBegin`.
///
/// Only includes `Accepted` receipts with `seq <= K` and terminal `Rejected` receipts;
/// `Accepted` events with `seq > K` are streamed via trailing `ServerDelta` frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", content = "detail", rename_all = "snake_case")]
pub enum AppliedCommandReceipt {
    Accepted {
        command_id: CommandId,
        server_seq: NonZeroServerSeq,
    },
    Rejected {
        command_id: CommandId,
        code: ErrorCode,
    },
}

/// Rule D-8(3) + §1.5.2: background CAS backfill manifest entry for historically deleted books.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoricalCasManifestEntry {
    pub book_id: BookId,
    pub file_hash: ContentHash,
    pub book_type: BookType,
    pub file_size: FileSize,
}

/// Rule D-8(3): Path B prefix checkpoint chunk payload ADT (`S_K = (D_K, H_K, T_K)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "chunk_kind", content = "items", rename_all = "snake_case")]
pub enum SnapshotChunkPayload {
    Groups(Vec<GroupSnapshot>),
    Tags(Vec<TagSnapshot>),
    Books(Vec<BookSnapshot>),
    BookMetadata(Vec<(BookId, BookMetadataSnapshot)>),
    BookTags(Vec<BookTagSnapshot>),
    Bookmarks(Vec<BookmarkSnapshot>),
    BookSpans(Vec<BookSpanSnapshot>),
    AttrHlcs(Vec<(AttrKey, Hlc)>),
    Tombstones(Vec<Tombstone>),
}

/// Client-to-server WebSocket control frames on `/sync/ws`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum ClientWsFrame {
    /// Phase 1: short-lived Bearer JWT authentication and device identity declaration.
    Authenticate {
        access_token: String,
        device_id: DeviceId,
        device_model: DeviceModel,
        platform: ClientPlatform,
    },
    /// Phase 2 (`§1.2.2` + `Rule D-8(2)`): catch-up subscription with instance anchor,
    /// local timeline cursor, and unacknowledged `ever_sent` command IDs.
    Subscribe {
        server_id: ServerId,
        after_seq: ServerSeq,
        after_event_id: Option<CommandId>,
        after_chain_hash: Option<ChainHash>,
        ever_sent_cmd_ids: Vec<CommandId>,
    },
    /// Phase 4: push a topologically ordered batch of drift-checked command envelopes.
    Push {
        batch_id: PushBatchId,
        envelopes: Vec<CommandEnvelope>,
    },
    /// Rule D-7(3)/(5) + Rule D-9(3): sent after Clock-Heal re-stamp commits to lift
    /// server-side `drift_paused` once `pause_epoch` matches the active session epoch.
    ResumePush {
        pause_epoch: PauseEpoch,
    },
    /// Dual-mode keepalive (Idle UI Mode); refreshes server `last_inbound_at`.
    Ping {
        client_wall_ms: Timestamp,
    },
    /// Dual-mode keepalive (Active Reading Mode); replaces `Ping` and reports latest
    /// reading positions along with batched raw telemetry records.
    ReadingPulse {
        client_wall_ms: Timestamp,
        latest_positions: Vec<BookLatestPosition>,
        telemetry_batch: Vec<TelemetryRecord>,
    },
    /// §1.4.1 + Rule D-9(3): standalone telemetry backfill frame for post-bind or
    /// post-reconnect cursor catch-up.
    TelemetryBatch {
        client_wall_ms: Timestamp,
        records: Vec<TelemetryRecord>,
    },
    /// §1.2.4 + Rule D-9(4): short-timeout cross-device progress query on book open.
    QueryBookProgressList {
        query_id: QueryId,
        book_id: BookId,
    },
}

/// Server-to-client WebSocket control frames on `/sync/ws`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum ServerWsFrame {
    /// Authentication succeeded with authoritative server clock and instance anchor.
    AuthOk {
        server_id: ServerId,
        user_id: UserId,
        server_now_ms: Timestamp,
    },
    /// Authentication failed with a cataloged wire error code.
    AuthError {
        code: ErrorCode,
    },
    /// Path A incremental delta or Path B trailing delta carrying the accepted envelope.
    ServerDelta {
        server_seq: NonZeroServerSeq,
        event_id: CommandId,
        chain_hash: ChainHash,
        envelope: CommandEnvelope,
        server_now_ms: Timestamp,
    },
    /// Rule D-8(3): Path B prefix checkpoint begin frame (`K >= 1`).
    SnapshotBegin {
        checkpoint_seq: NonZeroServerSeq,
        event_id_k: CommandId,
        chain_hash_k: ChainHash,
        max_hlc_k: Hlc,
        reconciled_commands: Vec<AppliedCommandReceipt>,
        historical_cas_manifests: Vec<HistoricalCasManifestEntry>,
        server_now_ms: Timestamp,
    },
    /// Path B streamed checkpoint chunk (`D_K`, `H_K`, or `T_K`).
    SnapshotChunk {
        chunk_index: ChunkIndex,
        payload: SnapshotChunkPayload,
    },
    /// Rule D-5(4): Path B checkpoint completion frame committing `BaseSyncMetaRecord`.
    SnapshotEnd {
        checkpoint_seq: NonZeroServerSeq,
        event_id_k: CommandId,
        chain_hash_k: ChainHash,
    },
    /// Catch-up barrier carrying a strongly typed [`TimelineCursor`].
    CaughtUp {
        head_cursor: TimelineCursor,
        server_now_ms: Timestamp,
    },
    /// Deterministic per-command receipts for a client `Push` batch.
    PushAck {
        batch_id: PushBatchId,
        results: Vec<PushCommandAck>,
        server_now_ms: Timestamp,
    },
    /// Rule D-7(3)/(4): server drift circuit-breaker barrier with typed [`PauseEpoch`].
    ClockDriftPaused {
        pause_epoch: PauseEpoch,
        server_now_ms: Timestamp,
    },
    /// Idle UI Mode keepalive response carrying authoritative server wall time.
    Pong {
        server_now_ms: Timestamp,
    },
    /// Active Reading Mode keepalive and telemetry acknowledgment advancing upload cursors.
    ReadingPulseAck {
        acked_cursors: Vec<(TelemetryStreamKind, LocalSeq)>,
        server_now_ms: Timestamp,
    },
    /// §1.2.4 + Rule D-9(4): cross-device progress comparison reply correlated by [`QueryId`].
    BookProgressListReply {
        query_id: QueryId,
        book_id: BookId,
        device_positions: Vec<DeviceBookProgressDto>,
    },
    /// Hard protocol error (e.g. `SubscribeBudgetExceeded`, `DeviceFenced`, `TimelineDiverged`).
    ProtocolError {
        code: ErrorCode,
        fatal: bool,
    },
}
