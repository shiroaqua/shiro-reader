//! Client-side runtime configuration defaults for `L5: client-engine`.

use std::{num::NonZeroUsize, time::Duration};

use protocol::{DurationRange, NonZeroDuration};

const DEFAULT_MAX_UNACKED_EVER_SENT: NonZeroUsize = match NonZeroUsize::new(512) {
    Some(v) => v,
    None => NonZeroUsize::MIN,
};

/// Flat client runtime configuration consumed by `client-engine` scheduler and sync actor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientRuntimeConfig {
    pub ui_diff_coalesce_window: Duration,
    pub idle_keepalive_interval: DurationRange,
    pub active_reading_pulse_interval: DurationRange,
    pub cross_device_progress_query_timeout: NonZeroDuration,
    pub progress_sample_debounce: DurationRange,
    pub sensor_aggregation_window: DurationRange,
    pub max_unacked_ever_sent: NonZeroUsize,
    pub max_clock_drift: NonZeroDuration,
}

impl Default for ClientRuntimeConfig {
    fn default() -> Self {
        Self {
            ui_diff_coalesce_window: Duration::from_millis(15),
            idle_keepalive_interval: DurationRange::from_millis_clamped(25_000, 30_000),
            active_reading_pulse_interval: DurationRange::from_millis_clamped(10_000, 15_000),
            cross_device_progress_query_timeout: NonZeroDuration::from_millis_clamped(1_500),
            progress_sample_debounce: DurationRange::from_millis_clamped(1_000, 2_000),
            sensor_aggregation_window: DurationRange::from_millis_clamped(3_000, 5_000),
            max_unacked_ever_sent: DEFAULT_MAX_UNACKED_EVER_SENT,
            max_clock_drift: NonZeroDuration::from_millis_clamped(300_000),
        }
    }
}
