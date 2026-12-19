//! 4-stream telemetry wire contracts and userless local telemetry layering.

use serde::{Deserialize, Serialize};
use domain::{BookId, BookProgression, NavigationLocator, Timestamp};

use crate::macros::define_uuid_id;
use crate::{
    ClientPlatform, DeviceAlias, DeviceId, DeviceModel, LocalSeq, MonotonicMillis, ProtocolError,
    SessionId, TzOffsetMinutes, UserId,
};

define_uuid_id!(RecordId);

/// Latest reading position per book (`ks_local_book_latest` and `ReadingPulse`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookLatestPosition {
    pub book_id: BookId,
    pub updated_at: Timestamp,
    pub locator: NavigationLocator,
    pub progression: BookProgression,
}

/// Cross-device latest reading position DTO for a single device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceBookProgressDto {
    pub device_id: DeviceId,
    pub device_model: DeviceModel,
    pub device_alias: Option<DeviceAlias>,
    pub platform: ClientPlatform,
    pub updated_at: Timestamp,
    pub locator: NavigationLocator,
    pub progression: BookProgression,
}

/// Four append-only telemetry streams (2 on desktop; up to 4 on Android with consent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryStreamKind {
    Progress,
    Interaction,
    Sensor,
    Location,
}

impl TelemetryStreamKind {
    /// All four stream kinds in canonical keyspace-tag order.
    pub const ALL: [Self; 4] = [Self::Progress, Self::Interaction, Self::Sensor, Self::Location];

    pub const fn keyspace_tag(self) -> u8 {
        match self {
            Self::Progress => 0,
            Self::Interaction => 1,
            Self::Sensor => 2,
            Self::Location => 3,
        }
    }

    pub const fn from_keyspace_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Progress),
            1 => Some(Self::Interaction),
            2 => Some(Self::Sensor),
            3 => Some(Self::Location),
            _ => None,
        }
    }
}

/// Client-local telemetry header omitting `UserId` for unbound `Local Workspace` capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalTelemetryHeader {
    pub record_id: RecordId,
    pub device_id: DeviceId,
    pub session_id: SessionId,
    pub book_id: BookId,
    pub wall_time_ms: Timestamp,
    pub tz_offset_min: TzOffsetMinutes,
    pub monotonic_ms: MonotonicMillis,
}

/// Wire-protocol and server-archive common telemetry header carrying a real `UserId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryCommonHeader {
    pub record_id: RecordId,
    pub user_id: UserId,
    pub device_id: DeviceId,
    pub session_id: SessionId,
    pub book_id: BookId,
    pub wall_time_ms: Timestamp,
    pub tz_offset_min: TzOffsetMinutes,
    pub monotonic_ms: MonotonicMillis,
}

impl TelemetryCommonHeader {
    /// Combines a userless [`LocalTelemetryHeader`] with an authenticated `Bound Workspace` [`UserId`].
    pub const fn from_local(local: LocalTelemetryHeader, user_id: UserId) -> Self {
        Self {
            record_id: local.record_id,
            user_id,
            device_id: local.device_id,
            session_id: local.session_id,
            book_id: local.book_id,
            wall_time_ms: local.wall_time_ms,
            tz_offset_min: local.tz_offset_min,
            monotonic_ms: local.monotonic_ms,
        }
    }
}

/// Reader rendering mode captured on progress samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReaderRenderMode {
    Paginated,
    ContinuousScroll,
    FixedPage,
}

/// Direction of a reader page-turn interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageTurnDirection {
    Forward,
    Backward,
    Jump,
}

/// Kind of user annotation interaction event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationActionKind {
    AddBookmark,
    RemoveBookmark,
    AddSpan,
    RestyleSpan,
    RemoveSpan,
}

/// Structured reader interaction event kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "detail", rename_all = "snake_case")]
pub enum InteractionEventKind {
    SessionOpen,
    SessionClose,
    FocusGained,
    FocusLost,
    PageTurn { direction: PageTurnDirection, page_delta: i32 },
    TextLookup,
    TextCopy,
    AnnotationAction { action: AnnotationActionKind },
}

/// Trigger reason for an Android location fix sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationFixTrigger {
    SessionStart,
    SignificantDisplacement,
}

/// Rule D-9(3): Closed 4-stream append-only objective telemetry payload ADT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "stream", content = "data", rename_all = "snake_case")]
pub enum TelemetryPayload {
    ProgressSample {
        locator: NavigationLocator,
        chapter_index: Option<u32>,
        progression: BookProgression,
        visible_start_offset: Option<u64>,
        visible_end_offset: Option<u64>,
        render_mode: ReaderRenderMode,
        is_closing_flush: bool,
    },
    InteractionEvent {
        kind: InteractionEventKind,
    },
    /// Android Active Reading Mode sensor aggregation window.
    SensorWindow {
        window_duration_ms: u32,
        accel_mean_mps2: [f32; 3],
        accel_variance_mps2: [f32; 3],
        step_cadence_spm: Option<f32>,
        gravity_tilt_deg: [f32; 2],
        ambient_lux: Option<f32>,
        screen_orientation_deg: u16,
        screen_brightness_norm: Option<f32>,
        battery_level_pct: Option<u8>,
        battery_charging: Option<bool>,
    },
    /// Android dual-authorized low-frequency location fix.
    LocationFix {
        latitude_deg: f64,
        longitude_deg: f64,
        accuracy_m: f32,
        altitude_m: Option<f64>,
        trigger: LocationFixTrigger,
    },
}

impl TelemetryPayload {
    pub const fn stream_kind(&self) -> TelemetryStreamKind {
        match self {
            Self::ProgressSample { .. } => TelemetryStreamKind::Progress,
            Self::InteractionEvent { .. } => TelemetryStreamKind::Interaction,
            Self::SensorWindow { .. } => TelemetryStreamKind::Sensor,
            Self::LocationFix { .. } => TelemetryStreamKind::Location,
        }
    }
}

/// Unsequenced client-local telemetry event submitted to `ClientLsmStore`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalTelemetryEvent {
    pub recorded_user_id: Option<UserId>,
    pub header: LocalTelemetryHeader,
    pub payload: TelemetryPayload,
}

impl LocalTelemetryEvent {
    pub fn new_unbound(header: LocalTelemetryHeader, payload: TelemetryPayload) -> Self {
        Self { recorded_user_id: None, header, payload }
    }

    pub fn new_bound(user_id: UserId, header: LocalTelemetryHeader, payload: TelemetryPayload) -> Self {
        Self { recorded_user_id: Some(user_id), header, payload }
    }

    pub const fn stream_kind(&self) -> TelemetryStreamKind {
        self.payload.stream_kind()
    }
}

/// Client-persisted telemetry entry in `ClientLsmStore::ks_raw_streams` (`local_seq >= 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalTelemetryRecord {
    pub local_seq: LocalSeq,
    pub recorded_user_id: Option<UserId>,
    pub header: LocalTelemetryHeader,
    pub payload: TelemetryPayload,
}

impl LocalTelemetryRecord {
    pub const fn stream_kind(&self) -> TelemetryStreamKind {
        self.payload.stream_kind()
    }

    /// Binds this local record to `bound_user_id`, rejecting cross-user mismatches.
    ///
    /// # Errors
    /// Returns [`ProtocolError::TelemetryUserMismatch`] if `recorded_user_id` differs from `bound_user_id`.
    pub fn into_wire_record(self, bound_user_id: UserId) -> Result<TelemetryRecord, ProtocolError> {
        match self.recorded_user_id {
            Some(recorded) if recorded != bound_user_id => {
                return Err(ProtocolError::TelemetryUserMismatch {
                    recorded,
                    bound: bound_user_id,
                });
            }
            Some(_) | None => {}
        }
        Ok(TelemetryRecord {
            local_seq: self.local_seq,
            header: TelemetryCommonHeader::from_local(self.header, bound_user_id),
            payload: self.payload,
        })
    }
}

/// Wire-protocol and server-archive telemetry record carrying an authenticated `UserId`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryRecord {
    pub local_seq: LocalSeq,
    pub header: TelemetryCommonHeader,
    pub payload: TelemetryPayload,
}

impl TelemetryRecord {
    pub const fn stream_kind(&self) -> TelemetryStreamKind {
        self.payload.stream_kind()
    }
}
