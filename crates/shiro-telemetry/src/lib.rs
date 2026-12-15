//! Client and server `fjall` LSM keyspace storage engines (`L4: shiro-telemetry`).
//!
//! This crate encapsulates:
//! - Client-side `ClientLsmStore` (3 keyspaces, re-exported exclusively through
//!   `L5: shiro-client-engine` without direct `L6: apps/client/src-tauri` dependency).
//! - Server-side `ServerLsmStore` and `'static` `ServerLsmSnapshot` (10 keyspaces,
//!   including 4 LZ4-compressed telemetry streams, consumed by `L6: apps/server`).

pub mod client;
pub mod error;
pub mod keyspaces;
pub mod records;
pub mod server;
pub(crate) mod server_codec;
pub(crate) mod server_writes;

pub use client::ClientLsmStore;
pub use error::TelemetryStoreError;
pub use keyspaces::{
    KEY_SERVER_CLOCK_FLOOR_MS, KS_ACTOR_META, KS_APPLIED_COMMANDS, KS_BOOK_CATALOG_SNAPSHOTS,
    KS_BOOK_DEVICE_LATEST, KS_DEVICES, KS_EVENT_LOG, KS_LOCAL_BOOK_LATEST, KS_RAW_STREAMS,
    KS_STREAM_INTERACTION, KS_STREAM_LOCATION, KS_STREAM_PROGRESS, KS_STREAM_SENSOR,
    KS_UPLOAD_CURSORS,
};
pub use records::{
    AuthoritativeEventBatch, BookCatalogSnapshotRecord, DeviceProfileRecord, DeviceRegistration,
    ProjectedWatermark, ProjectionWakeReconcilePlan, ServerEventRecord, ServerLsmHeadState,
    ServerTelemetryIngestBatch, TelemetryIngestAck,
};
pub use server::{ServerLsmSnapshot, ServerLsmStore};
