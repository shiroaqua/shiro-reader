//! L2 isomorphic wire protocol contracts for ShiroReader.
//!
//! This crate defines shared protocol primitives, Hybrid Logical Clocks (HLC),
//! 14 atomic command families and envelopes, attribute/tombstone/outbox models,
//! WebSocket/HTTP auth and CAS DTOs, 4-channel telemetry wire payloads, and
//! Tier P-1 validated runtime configurations.

pub mod command;
pub mod config;
pub mod constants;
pub mod error;
pub mod hlc;
pub mod http;
pub mod outbox;
pub mod sync_state;
pub mod telemetry;
pub mod timeline;
pub mod types;
pub mod ws;

pub use command::{BookMetadataFieldPatch, CommandEnvelope, LibraryCommand};
pub use config::{DurationRange, NonZeroDuration, RawRuntimeConfig, ValidatedRuntimeConfig};
pub use constants::{RESERVED_TEMP_NAME_PREFIX, TIMELINE_CHAIN_DOMAIN_TAG};
pub use error::{ConfigError, ProtocolError};
pub use hlc::Hlc;
pub use http::{
    AuthTokenPairDto, CasHeadMetadata, CasUploadResponseDto, HEADER_SHIRO_BOOK_TYPE,
    HEADER_SHIRO_PAYLOAD_SIZE, HttpErrorResponseDto, LoginRequestDto, LogoutRequestDto,
    ROUTE_AUTH_LOGIN, ROUTE_AUTH_LOGOUT, ROUTE_AUTH_REFRESH, ROUTE_CAS_BLOB, ROUTE_CAS_COVER,
    ROUTE_SYNC_WS, ROUTE_SYSTEM_INFO, RefreshTokenRequestDto, SystemInfoDto,
};
pub use outbox::{DepKind, OutboxStatus};
pub use sync_state::{AttrClearScope, AttrKey, RichGroupTombstone, TagTombstone, Tombstone};
pub use telemetry::{
    AnnotationActionKind, BookLatestPosition, DeviceBookProgressDto, InteractionEventKind,
    LocalTelemetryEvent, LocalTelemetryHeader, LocalTelemetryRecord, LocationFixTrigger,
    PageTurnDirection, ReaderRenderMode, TelemetryCommonHeader, TelemetryPayload, TelemetryRecord,
    TelemetryStreamKind,
};
pub use timeline::{TimelineCursor, compute_genesis_chain_hash, compute_next_chain_hash};
pub use types::{
    ChunkIndex, ClientPlatform, LocalSeq, MonotonicMillis, NonZeroServerSeq, PauseEpoch,
    ProtocolVersion, PushBatchId, QueryId, ServerSeq, TzOffsetMinutes,
};
pub use ws::{
    AppliedCommandReceipt, ClientWsFrame, HistoricalCasManifestEntry, PushCommandAck, ServerWsFrame,
    SnapshotChunkPayload,
};
