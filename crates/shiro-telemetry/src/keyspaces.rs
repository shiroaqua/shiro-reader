//! Physical `fjall` keyspace name constants and fixed metadata keys (`L4: shiro-telemetry`).
//!
//! Single source of truth for all 13 `fjall` keyspace names across `ClientLsmStore` (3)
//! and `ServerLsmStore` (10), preventing scattered hardcoded keyspace string literals.

// ClientLsmStore (3 keyspaces)
pub const KS_LOCAL_BOOK_LATEST: &str = "ks_local_book_latest";
pub const KS_RAW_STREAMS: &str = "ks_raw_streams";
pub const KS_UPLOAD_CURSORS: &str = "ks_upload_cursors";

// ServerLsmStore (10 keyspaces)
pub const KS_EVENT_LOG: &str = "ks_event_log";
pub const KS_APPLIED_COMMANDS: &str = "ks_applied_commands";
pub const KS_BOOK_CATALOG_SNAPSHOTS: &str = "ks_book_catalog_snapshots";
pub const KS_ACTOR_META: &str = "ks_actor_meta";
pub const KS_DEVICES: &str = "ks_devices";
pub const KS_BOOK_DEVICE_LATEST: &str = "ks_book_device_latest";
pub const KS_STREAM_PROGRESS: &str = "ks_stream_progress";
pub const KS_STREAM_INTERACTION: &str = "ks_stream_interaction";
pub const KS_STREAM_SENSOR: &str = "ks_stream_sensor";
pub const KS_STREAM_LOCATION: &str = "ks_stream_location";

/// Fixed metadata key in `ks_actor_meta` for the monotonic server clock floor.
pub const KEY_SERVER_CLOCK_FLOOR_MS: &[u8] = b"server_clock_floor_ms";
