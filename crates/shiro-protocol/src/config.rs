//! Tier P-1 validated runtime configuration contracts for ShiroReader.
//!
//! All 15 tunable runtime and scheduling parameters from Appendix C.1 are parsed
//! once at the boundary from [`RawRuntimeConfig`] into an immutable
//! [`ValidatedRuntimeConfig`] with private fields and read-only getters.

use std::{num::NonZeroUsize, time::Duration};

use serde::{Deserialize, Serialize};

use crate::ConfigError;

/// Strictly positive [`Duration`] newtype (`> Duration::ZERO`).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NonZeroDuration(Duration);

impl NonZeroDuration {
    /// Validates that `d` is strictly greater than [`Duration::ZERO`].
    pub fn try_new(d: Duration) -> Result<Self, ConfigError> {
        if d.is_zero() {
            return Err(ConfigError::ZeroPositiveDuration);
        }
        Ok(Self(d))
    }

    /// Returns the underlying strictly positive [`Duration`].
    pub const fn get(self) -> Duration {
        self.0
    }
}

/// Closed positive duration interval guaranteeing `Duration::ZERO < min <= max`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DurationRange {
    min: NonZeroDuration,
    max: NonZeroDuration,
}

impl DurationRange {
    /// Validates that both bounds are strictly positive and `min <= max`.
    pub fn try_new(min: Duration, max: Duration) -> Result<Self, ConfigError> {
        let min = NonZeroDuration::try_new(min)?;
        let max = NonZeroDuration::try_new(max)?;
        if min > max {
            return Err(ConfigError::InvalidDurationRange {
                min: min.get(),
                max: max.get(),
            });
        }
        Ok(Self { min, max })
    }

    /// Returns the inclusive lower bound of the duration range.
    pub const fn min(self) -> NonZeroDuration {
        self.min
    }

    /// Returns the inclusive upper bound of the duration range.
    pub const fn max(self) -> NonZeroDuration {
        self.max
    }
}

/// Unvalidated external deserialization carrier for Tier P-1 runtime parameters.
///
/// Only permitted at startup and configuration-loading boundaries; core modules
/// must accept [`ValidatedRuntimeConfig`] instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawRuntimeConfig {
    pub ui_diff_coalesce_window_ms: u64,
    pub idle_keepalive_min_ms: u64,
    pub idle_keepalive_max_ms: u64,
    pub active_reading_pulse_min_ms: u64,
    pub active_reading_pulse_max_ms: u64,
    pub ws_inbound_idle_timeout_ms: u64,
    pub cross_device_progress_query_timeout_ms: u64,
    pub progress_sample_debounce_min_ms: u64,
    pub progress_sample_debounce_max_ms: u64,
    pub sensor_aggregation_window_min_ms: u64,
    pub sensor_aggregation_window_max_ms: u64,
    pub relational_batch_chunk_size: usize,
    pub db_max_bind_params: usize,
    pub max_unacked_ever_sent: usize,
    pub checkpoint_lag_threshold: u64,
    pub max_clock_drift_ms: u64,
    pub actor_idle_hibernation_timeout_ms: u64,
    pub sandbox_task_timeout_ms: u64,
    pub sandbox_rotation_quota: usize,
}

/// Immutable Tier P-1 runtime configuration validated once at construction.
///
/// All 15 parameter fields are private and exposed exclusively through
/// read-only `const fn` getters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedRuntimeConfig {
    ui_diff_coalesce_window: Duration,
    idle_keepalive_interval: DurationRange,
    active_reading_pulse_interval: DurationRange,
    ws_inbound_idle_timeout: NonZeroDuration,
    cross_device_progress_query_timeout: NonZeroDuration,
    progress_sample_debounce: DurationRange,
    sensor_aggregation_window: DurationRange,
    relational_batch_chunk_size: NonZeroUsize,
    db_max_bind_params: NonZeroUsize,
    max_unacked_ever_sent: NonZeroUsize,
    checkpoint_lag_threshold: u64,
    max_clock_drift: NonZeroDuration,
    actor_idle_hibernation_timeout: NonZeroDuration,
    sandbox_task_timeout: NonZeroDuration,
    sandbox_rotation_quota: NonZeroUsize,
}

impl ValidatedRuntimeConfig {
    /// Validates all 15 Tier P-1 parameters and cross-field invariants in one pass:
    /// - `ws_inbound_idle_timeout > max(idle_keepalive_interval.max(), active_reading_pulse_interval.max())`
    /// - `1 <= relational_batch_chunk_size * max_cols_per_model <= db_max_bind_params` (checked multiplication)
    /// - All positive duration and positive integer parameters strictly `> 0` / `>= 1`.
    pub fn try_from_raw(
        raw: RawRuntimeConfig,
        max_cols_per_model: NonZeroUsize,
    ) -> Result<Self, ConfigError> {
        let idle_keepalive_interval = DurationRange::try_new(
            Duration::from_millis(raw.idle_keepalive_min_ms),
            Duration::from_millis(raw.idle_keepalive_max_ms),
        )?;
        let active_reading_pulse_interval = DurationRange::try_new(
            Duration::from_millis(raw.active_reading_pulse_min_ms),
            Duration::from_millis(raw.active_reading_pulse_max_ms),
        )?;
        let ws_inbound_idle_timeout =
            NonZeroDuration::try_new(Duration::from_millis(raw.ws_inbound_idle_timeout_ms))?;
        let required_gt = idle_keepalive_interval
            .max()
            .max(active_reading_pulse_interval.max());
        if ws_inbound_idle_timeout <= required_gt {
            return Err(ConfigError::WsTimeoutTooShort {
                timeout: ws_inbound_idle_timeout.get(),
                required_gt: required_gt.get(),
            });
        }

        let cross_device_progress_query_timeout = NonZeroDuration::try_new(
            Duration::from_millis(raw.cross_device_progress_query_timeout_ms),
        )?;
        let progress_sample_debounce = DurationRange::try_new(
            Duration::from_millis(raw.progress_sample_debounce_min_ms),
            Duration::from_millis(raw.progress_sample_debounce_max_ms),
        )?;
        let sensor_aggregation_window = DurationRange::try_new(
            Duration::from_millis(raw.sensor_aggregation_window_min_ms),
            Duration::from_millis(raw.sensor_aggregation_window_max_ms),
        )?;

        let relational_batch_chunk_size = NonZeroUsize::new(raw.relational_batch_chunk_size)
            .ok_or(ConfigError::ZeroBatchChunkSize)?;
        let db_max_bind_params =
            NonZeroUsize::new(raw.db_max_bind_params).ok_or(ConfigError::ZeroDbMaxBindParams)?;
        let total_params = relational_batch_chunk_size
            .get()
            .checked_mul(max_cols_per_model.get())
            .ok_or(ConfigError::BatchBindParamsOverflow)?;
        if total_params > db_max_bind_params.get() {
            return Err(ConfigError::BatchExceedsBindParams {
                total_params,
                db_max: db_max_bind_params.get(),
            });
        }

        let max_unacked_ever_sent =
            NonZeroUsize::new(raw.max_unacked_ever_sent).ok_or(ConfigError::ZeroMaxUnacked)?;
        let max_clock_drift =
            NonZeroDuration::try_new(Duration::from_millis(raw.max_clock_drift_ms))?;
        let actor_idle_hibernation_timeout = NonZeroDuration::try_new(Duration::from_millis(
            raw.actor_idle_hibernation_timeout_ms,
        ))?;
        let sandbox_task_timeout =
            NonZeroDuration::try_new(Duration::from_millis(raw.sandbox_task_timeout_ms))?;
        let sandbox_rotation_quota =
            NonZeroUsize::new(raw.sandbox_rotation_quota).ok_or(ConfigError::ZeroSandboxQuota)?;

        Ok(Self {
            ui_diff_coalesce_window: Duration::from_millis(raw.ui_diff_coalesce_window_ms),
            idle_keepalive_interval,
            active_reading_pulse_interval,
            ws_inbound_idle_timeout,
            cross_device_progress_query_timeout,
            progress_sample_debounce,
            sensor_aggregation_window,
            relational_batch_chunk_size,
            db_max_bind_params,
            max_unacked_ever_sent,
            checkpoint_lag_threshold: raw.checkpoint_lag_threshold,
            max_clock_drift,
            actor_idle_hibernation_timeout,
            sandbox_task_timeout,
            sandbox_rotation_quota,
        })
    }

    /// Builds a valid runtime configuration from Appendix C.1 recommended defaults.
    pub fn recommended_defaults(max_cols_per_model: NonZeroUsize) -> Result<Self, ConfigError> {
        let raw = RawRuntimeConfig {
            ui_diff_coalesce_window_ms: 15,
            idle_keepalive_min_ms: 25_000,
            idle_keepalive_max_ms: 30_000,
            active_reading_pulse_min_ms: 10_000,
            active_reading_pulse_max_ms: 15_000,
            ws_inbound_idle_timeout_ms: 45_000,
            cross_device_progress_query_timeout_ms: 1_500,
            progress_sample_debounce_min_ms: 1_000,
            progress_sample_debounce_max_ms: 2_000,
            sensor_aggregation_window_min_ms: 3_000,
            sensor_aggregation_window_max_ms: 5_000,
            relational_batch_chunk_size: 500,
            db_max_bind_params: 32_766,
            max_unacked_ever_sent: 512,
            checkpoint_lag_threshold: 1_000,
            max_clock_drift_ms: 300_000,
            actor_idle_hibernation_timeout_ms: 300_000,
            sandbox_task_timeout_ms: 30_000,
            sandbox_rotation_quota: 100,
        };
        Self::try_from_raw(raw, max_cols_per_model)
    }

    /// Returns `UI_DIFF_COALESCE_WINDOW` (`>= Duration::ZERO`).
    pub const fn ui_diff_coalesce_window(&self) -> Duration {
        self.ui_diff_coalesce_window
    }

    /// Returns `IDLE_KEEPALIVE_INTERVAL`.
    pub const fn idle_keepalive_interval(&self) -> DurationRange {
        self.idle_keepalive_interval
    }

    /// Returns `ACTIVE_READING_PULSE_INTERVAL`.
    pub const fn active_reading_pulse_interval(&self) -> DurationRange {
        self.active_reading_pulse_interval
    }

    /// Returns `WS_INBOUND_IDLE_TIMEOUT`.
    pub const fn ws_inbound_idle_timeout(&self) -> NonZeroDuration {
        self.ws_inbound_idle_timeout
    }

    /// Returns `CROSS_DEVICE_PROGRESS_QUERY_TIMEOUT`.
    pub const fn cross_device_progress_query_timeout(&self) -> NonZeroDuration {
        self.cross_device_progress_query_timeout
    }

    /// Returns `PROGRESS_SAMPLE_DEBOUNCE`.
    pub const fn progress_sample_debounce(&self) -> DurationRange {
        self.progress_sample_debounce
    }

    /// Returns `SENSOR_AGGREGATION_WINDOW`.
    pub const fn sensor_aggregation_window(&self) -> DurationRange {
        self.sensor_aggregation_window
    }

    /// Returns `RELATIONAL_BATCH_CHUNK_SIZE`.
    pub const fn relational_batch_chunk_size(&self) -> NonZeroUsize {
        self.relational_batch_chunk_size
    }

    /// Returns `DB_MAX_BIND_PARAMS`.
    pub const fn db_max_bind_params(&self) -> NonZeroUsize {
        self.db_max_bind_params
    }

    /// Returns `MAX_UNACKED_EVER_SENT`.
    pub const fn max_unacked_ever_sent(&self) -> NonZeroUsize {
        self.max_unacked_ever_sent
    }

    /// Returns `CHECKPOINT_LAG_THRESHOLD`.
    pub const fn checkpoint_lag_threshold(&self) -> u64 {
        self.checkpoint_lag_threshold
    }

    /// Returns `MAX_CLOCK_DRIFT`.
    pub const fn max_clock_drift(&self) -> NonZeroDuration {
        self.max_clock_drift
    }

    /// Returns `ACTOR_IDLE_HIBERNATION_TIMEOUT`.
    pub const fn actor_idle_hibernation_timeout(&self) -> NonZeroDuration {
        self.actor_idle_hibernation_timeout
    }

    /// Returns `SANDBOX_TASK_TIMEOUT`.
    pub const fn sandbox_task_timeout(&self) -> NonZeroDuration {
        self.sandbox_task_timeout
    }

    /// Returns `SANDBOX_ROTATION_QUOTA`.
    pub const fn sandbox_rotation_quota(&self) -> NonZeroUsize {
        self.sandbox_rotation_quota
    }
}
