//! L2 isomorphic wire protocol contracts for ShiroReader.
//!
//! This crate defines shared protocol primitives, Hybrid Logical Clocks (HLC),
//! 14 atomic command families and envelopes, attribute/tombstone/outbox models,
//! WebSocket/HTTP auth and CAS DTOs, 4-channel telemetry wire payloads, and
//! validated configuration duration primitives.

pub mod collections;
pub mod command;
pub mod config;
pub mod constants;
pub mod error;
pub mod hlc;
pub mod http;
pub mod identity;
mod macros;
pub mod outbox;
pub mod sync_state;
pub mod telemetry;
pub mod timeline;
pub mod types;
pub mod ws;

pub use collections::{NonEmptySet, NonEmptyVec};
pub use command::{BookMetadataFieldPatch, CommandEnvelope, CommandId, LibraryCommand};
pub use config::{DurationRange, NonZeroDuration};
pub use constants::RESERVED_TEMP_NAME_PREFIX;
pub use error::{ConfigError, ProtocolError};
pub use hlc::Hlc;
pub use http::{
    AuthTokenPairDto, CasHeadMetadata, CasUploadResponseDto, HEADER_SHIRO_BOOK_TYPE,
    HEADER_SHIRO_PAYLOAD_SIZE, HttpErrorResponseDto, LoginRequestDto, LogoutRequestDto,
    ROUTE_AUTH_LOGIN, ROUTE_AUTH_LOGOUT, ROUTE_AUTH_REFRESH, ROUTE_CAS_BLOB, ROUTE_CAS_COVER,
    ROUTE_SYNC_WS, ROUTE_SYSTEM_INFO, RefreshTokenRequestDto, SystemInfoDto,
};
pub use identity::{DeviceAlias, DeviceId, DeviceModel, ServerId, SessionId, UserId, UserName};
pub use outbox::{DepKind, OutboxStatus};
pub use sync_state::{AttrClearScope, AttrKey, RichGroupTombstone, TagTombstone, Tombstone};
pub use telemetry::{
    AnnotationActionKind, BookLatestPosition, DeviceBookProgressDto, InteractionEventKind,
    LocalTelemetryEvent, LocalTelemetryHeader, LocalTelemetryRecord, LocationFixTrigger,
    PageTurnDirection, ReaderRenderMode, RecordId, TelemetryCommonHeader, TelemetryPayload,
    TelemetryRecord, TelemetryStreamKind,
};
pub use timeline::{ChainHash, TimelineCursor};
pub use types::{
    ChunkIndex, ClientPlatform, LocalSeq, MonotonicMillis, NonZeroServerSeq, PauseEpoch,
    ProtocolVersion, PushBatchId, QueryId, ServerSeq, TzOffsetMinutes,
};
pub use ws::{
    AppliedCommandReceipt, ClientWsFrame, HistoricalCasManifestEntry, PushCommandAck, ServerWsFrame,
    SnapshotChunkPayload,
};
