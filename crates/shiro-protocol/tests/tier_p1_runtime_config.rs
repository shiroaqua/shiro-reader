use std::{num::NonZeroUsize, time::Duration};

use proptest::prelude::*;
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{
    ConfigError, DurationRange, NonZeroDuration, RawRuntimeConfig, ValidatedRuntimeConfig,
};

type RawMutator = fn(&mut RawRuntimeConfig);

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn valid_raw() -> RawRuntimeConfig {
    RawRuntimeConfig {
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
    }
}

fn with_raw(mutate: impl FnOnce(&mut RawRuntimeConfig)) -> RawRuntimeConfig {
    let mut raw = valid_raw();
    mutate(&mut raw);
    raw
}

#[test]
fn recommended_defaults_enforce_appendix_c1_values_and_column_bounds() {
    let cols_16 = NonZeroUsize::new(16).expect("non-zero");
    let cols_65 = NonZeroUsize::new(65).expect("non-zero");
    let cols_66 = NonZeroUsize::new(66).expect("non-zero");
    let d = ValidatedRuntimeConfig::recommended_defaults(cols_16).expect("defaults must validate");
    assert_eq!(d.ui_diff_coalesce_window(), ms(15));
    assert_eq!((d.idle_keepalive_interval().min().get(), d.idle_keepalive_interval().max().get()), (ms(25_000), ms(30_000)));
    assert_eq!((d.active_reading_pulse_interval().min().get(), d.active_reading_pulse_interval().max().get()), (ms(10_000), ms(15_000)));
    assert!(d.ws_inbound_idle_timeout() > d.idle_keepalive_interval().max().max(d.active_reading_pulse_interval().max()));
    assert_eq!(d.cross_device_progress_query_timeout().get(), ms(1_500));
    assert_eq!((d.progress_sample_debounce().min().get(), d.progress_sample_debounce().max().get()), (ms(1_000), ms(2_000)));
    assert_eq!((d.sensor_aggregation_window().min().get(), d.sensor_aggregation_window().max().get()), (ms(3_000), ms(5_000)));
    assert_eq!((d.relational_batch_chunk_size().get(), d.db_max_bind_params().get(), d.max_unacked_ever_sent().get()), (500, 32_766, 512));
    let _lag: u64 = d.checkpoint_lag_threshold();
    assert!(d.max_clock_drift().get() > Duration::ZERO);
    assert!(d.actor_idle_hibernation_timeout().get() > Duration::ZERO);
    assert!(d.sandbox_task_timeout().get() > Duration::ZERO);
    assert!(d.sandbox_rotation_quota().get() >= 1);

    assert!(ValidatedRuntimeConfig::recommended_defaults(cols_65).is_ok());
    assert_eq!(
        ValidatedRuntimeConfig::recommended_defaults(cols_66),
        Err(ConfigError::BatchExceedsBindParams { total_params: 33_000, db_max: 32_766 })
    );
    assert_eq!(ValidatedRuntimeConfig::recommended_defaults(NonZeroUsize::MAX), Err(ConfigError::BatchBindParamsOverflow));
}

#[test]
fn try_from_raw_preserves_all_15_fields_and_accepts_exact_lower_bounds() {
    let cols_16 = NonZeroUsize::new(16).expect("non-zero");
    let cfg = ValidatedRuntimeConfig::try_from_raw(valid_raw(), cols_16).expect("valid raw");
    assert_eq!(cfg.ui_diff_coalesce_window(), ms(15));
    assert_eq!((cfg.idle_keepalive_interval().min().get(), cfg.idle_keepalive_interval().max().get()), (ms(25_000), ms(30_000)));
    assert_eq!((cfg.active_reading_pulse_interval().min().get(), cfg.active_reading_pulse_interval().max().get()), (ms(10_000), ms(15_000)));
    assert_eq!(cfg.ws_inbound_idle_timeout().get(), ms(45_000));
    assert_eq!(cfg.cross_device_progress_query_timeout().get(), ms(1_500));
    assert_eq!((cfg.progress_sample_debounce().min().get(), cfg.progress_sample_debounce().max().get()), (ms(1_000), ms(2_000)));
    assert_eq!((cfg.sensor_aggregation_window().min().get(), cfg.sensor_aggregation_window().max().get()), (ms(3_000), ms(5_000)));
    assert_eq!((cfg.relational_batch_chunk_size().get(), cfg.db_max_bind_params().get(), cfg.max_unacked_ever_sent().get()), (500, 32_766, 512));
    assert_eq!(cfg.checkpoint_lag_threshold(), 1_000);
    assert_eq!(cfg.max_clock_drift().get(), ms(300_000));
    assert_eq!(cfg.actor_idle_hibernation_timeout().get(), ms(300_000));
    assert_eq!(cfg.sandbox_task_timeout().get(), ms(30_000));
    assert_eq!(cfg.sandbox_rotation_quota().get(), 100);

    let min_raw = RawRuntimeConfig {
        ui_diff_coalesce_window_ms: 0,
        idle_keepalive_min_ms: 1,
        idle_keepalive_max_ms: 1,
        active_reading_pulse_min_ms: 1,
        active_reading_pulse_max_ms: 1,
        ws_inbound_idle_timeout_ms: 2,
        cross_device_progress_query_timeout_ms: 1,
        progress_sample_debounce_min_ms: 1,
        progress_sample_debounce_max_ms: 1,
        sensor_aggregation_window_min_ms: 1,
        sensor_aggregation_window_max_ms: 1,
        relational_batch_chunk_size: 1,
        db_max_bind_params: 1,
        max_unacked_ever_sent: 1,
        checkpoint_lag_threshold: 0,
        max_clock_drift_ms: 1,
        actor_idle_hibernation_timeout_ms: 1,
        sandbox_task_timeout_ms: 1,
        sandbox_rotation_quota: 1,
    };
    let min = ValidatedRuntimeConfig::try_from_raw(min_raw, NonZeroUsize::MIN).expect("exact lower bounds");
    assert_eq!((min.ui_diff_coalesce_window(), min.checkpoint_lag_threshold()), (Duration::ZERO, 0));
    assert_eq!((min.ws_inbound_idle_timeout().get(), min.cross_device_progress_query_timeout().get()), (ms(2), ms(1)));
    assert_eq!((min.relational_batch_chunk_size().get(), min.db_max_bind_params().get()), (1, 1));
    assert_eq!((min.max_unacked_ever_sent().get(), min.sandbox_rotation_quota().get()), (1, 1));
    assert_eq!(
        ValidatedRuntimeConfig::try_from_raw(with_raw(|r| r.checkpoint_lag_threshold = u64::MAX), cols_16)
            .expect("u64::MAX lag allowed")
            .checkpoint_lag_threshold(),
        u64::MAX
    );
}

#[test]
fn cross_field_inequality_a_ws_timeout_exact_equality_rejected_and_plus_one_accepted() {
    let cols = NonZeroUsize::new(16).expect("non-zero");
    // Case 1: idle.max dominates pulse.max (30_000 > 15_000)
    for bad_ms in [29_999, 30_000] {
        let raw = with_raw(|r| r.ws_inbound_idle_timeout_ms = bad_ms);
        assert_eq!(
            ValidatedRuntimeConfig::try_from_raw(raw, cols),
            Err(ConfigError::WsTimeoutTooShort { timeout: ms(bad_ms), required_gt: ms(30_000) })
        );
    }
    assert!(ValidatedRuntimeConfig::try_from_raw(with_raw(|r| r.ws_inbound_idle_timeout_ms = 30_001), cols).is_ok());

    // Case 2: pulse.max dominates idle.max (40_000 > 30_000)
    for bad_ms in [39_999, 40_000] {
        let raw = with_raw(|r| {
            r.active_reading_pulse_min_ms = 35_000;
            r.active_reading_pulse_max_ms = 40_000;
            r.ws_inbound_idle_timeout_ms = bad_ms;
        });
        assert_eq!(
            ValidatedRuntimeConfig::try_from_raw(raw, cols),
            Err(ConfigError::WsTimeoutTooShort { timeout: ms(bad_ms), required_gt: ms(40_000) })
        );
    }
    let gt_pulse = with_raw(|r| {
        r.active_reading_pulse_min_ms = 35_000;
        r.active_reading_pulse_max_ms = 40_000;
        r.ws_inbound_idle_timeout_ms = 40_001;
    });
    assert!(ValidatedRuntimeConfig::try_from_raw(gt_pulse, cols).is_ok());

    // Case 3: idle.max == pulse.max (30_000 == 30_000)
    let eq_tie = with_raw(|r| { r.active_reading_pulse_max_ms = 30_000; r.ws_inbound_idle_timeout_ms = 30_000; });
    assert_eq!(
        ValidatedRuntimeConfig::try_from_raw(eq_tie, cols),
        Err(ConfigError::WsTimeoutTooShort { timeout: ms(30_000), required_gt: ms(30_000) })
    );
    let gt_tie = with_raw(|r| { r.active_reading_pulse_max_ms = 30_000; r.ws_inbound_idle_timeout_ms = 30_001; });
    assert!(ValidatedRuntimeConfig::try_from_raw(gt_tie, cols).is_ok());
}

#[test]
fn cross_field_inequality_b_batch_bind_params_exact_overflow_and_zero_rejections() {
    let cols = NonZeroUsize::new(16).expect("non-zero");
    let cols_2 = NonZeroUsize::new(2).expect("non-zero");
    assert!(ValidatedRuntimeConfig::try_from_raw(with_raw(|r| { r.relational_batch_chunk_size = 500; r.db_max_bind_params = 8_000; }), cols).is_ok());
    assert_eq!(
        ValidatedRuntimeConfig::try_from_raw(with_raw(|r| { r.relational_batch_chunk_size = 500; r.db_max_bind_params = 7_999; }), cols),
        Err(ConfigError::BatchExceedsBindParams { total_params: 8_000, db_max: 7_999 })
    );
    assert_eq!(
        ValidatedRuntimeConfig::try_from_raw(with_raw(|r| { r.relational_batch_chunk_size = 501; r.db_max_bind_params = 8_000; }), cols),
        Err(ConfigError::BatchExceedsBindParams { total_params: 8_016, db_max: 8_000 })
    );
    assert_eq!(
        ValidatedRuntimeConfig::try_from_raw(with_raw(|r| r.relational_batch_chunk_size = usize::MAX), cols_2),
        Err(ConfigError::BatchBindParamsOverflow)
    );
    assert_eq!(
        ValidatedRuntimeConfig::try_from_raw(with_raw(|r| r.relational_batch_chunk_size = 2), NonZeroUsize::MAX),
        Err(ConfigError::BatchBindParamsOverflow)
    );

    assert_eq!(ValidatedRuntimeConfig::try_from_raw(with_raw(|r| r.relational_batch_chunk_size = 0), cols), Err(ConfigError::ZeroBatchChunkSize));
    assert_eq!(ValidatedRuntimeConfig::try_from_raw(with_raw(|r| r.db_max_bind_params = 0), cols), Err(ConfigError::ZeroDbMaxBindParams));
    assert_eq!(ValidatedRuntimeConfig::try_from_raw(with_raw(|r| r.max_unacked_ever_sent = 0), cols), Err(ConfigError::ZeroMaxUnacked));
    assert_eq!(ValidatedRuntimeConfig::try_from_raw(with_raw(|r| r.sandbox_rotation_quota = 0), cols), Err(ConfigError::ZeroSandboxQuota));
}

#[test]
fn all_positive_durations_and_duration_ranges_reject_zero_and_inverted_bounds() {
    let cols = NonZeroUsize::new(16).expect("non-zero");
    assert_eq!(NonZeroDuration::try_new(Duration::ZERO), Err(ConfigError::ZeroPositiveDuration));
    let one_ns = NonZeroDuration::try_new(Duration::from_nanos(1)).expect("1ns is positive");
    let one_ms = NonZeroDuration::try_new(ms(1)).expect("1ms is positive");
    assert_eq!(one_ns.get(), Duration::from_nanos(1));
    assert!(one_ns < one_ms);
    assert_eq!(DurationRange::try_new(Duration::ZERO, ms(1)), Err(ConfigError::ZeroPositiveDuration));
    assert_eq!(DurationRange::try_new(ms(1), Duration::ZERO), Err(ConfigError::ZeroPositiveDuration));
    assert_eq!(DurationRange::try_new(ms(10), ms(9)), Err(ConfigError::InvalidDurationRange { min: ms(10), max: ms(9) }));
    let eq_range = DurationRange::try_new(ms(10), ms(10)).expect("min == max");
    assert_eq!(eq_range.min(), eq_range.max());

    let zero_mutators: [RawMutator; 13] = [
        |r| r.ws_inbound_idle_timeout_ms = 0,
        |r| r.cross_device_progress_query_timeout_ms = 0,
        |r| r.max_clock_drift_ms = 0,
        |r| r.actor_idle_hibernation_timeout_ms = 0,
        |r| r.sandbox_task_timeout_ms = 0,
        |r| r.idle_keepalive_min_ms = 0,
        |r| r.idle_keepalive_max_ms = 0,
        |r| r.active_reading_pulse_min_ms = 0,
        |r| r.active_reading_pulse_max_ms = 0,
        |r| r.progress_sample_debounce_min_ms = 0,
        |r| r.progress_sample_debounce_max_ms = 0,
        |r| r.sensor_aggregation_window_min_ms = 0,
        |r| r.sensor_aggregation_window_max_ms = 0,
    ];
    for mutate in zero_mutators {
        assert_eq!(ValidatedRuntimeConfig::try_from_raw(with_raw(mutate), cols), Err(ConfigError::ZeroPositiveDuration));
    }

    let invertors: [(RawMutator, u64, u64); 4] = [
        (|r| { r.idle_keepalive_min_ms = 30_001; r.idle_keepalive_max_ms = 30_000; }, 30_001, 30_000),
        (|r| { r.active_reading_pulse_min_ms = 15_001; r.active_reading_pulse_max_ms = 15_000; }, 15_001, 15_000),
        (|r| { r.progress_sample_debounce_min_ms = 2_001; r.progress_sample_debounce_max_ms = 2_000; }, 2_001, 2_000),
        (|r| { r.sensor_aggregation_window_min_ms = 5_001; r.sensor_aggregation_window_max_ms = 5_000; }, 5_001, 5_000),
    ];
    for (invert, min_ms, max_ms) in invertors {
        assert_eq!(
            ValidatedRuntimeConfig::try_from_raw(with_raw(invert), cols),
            Err(ConfigError::InvalidDurationRange { min: ms(min_ms), max: ms(max_ms) })
        );
    }

    let all_errors = [
        ConfigError::ZeroPositiveDuration,
        ConfigError::InvalidDurationRange { min: ms(2), max: ms(1) },
        ConfigError::WsTimeoutTooShort { timeout: ms(1), required_gt: ms(1) },
        ConfigError::ZeroBatchChunkSize,
        ConfigError::ZeroDbMaxBindParams,
        ConfigError::BatchBindParamsOverflow,
        ConfigError::BatchExceedsBindParams { total_params: 2, db_max: 1 },
        ConfigError::ZeroMaxUnacked,
        ConfigError::ZeroSandboxQuota,
    ];
    for err in all_errors {
        assert!(!err.to_string().is_empty());
        let code = err.error_code();
        assert!(ErrorCode::ALL.contains(&code), "unregistered code {code:?} for {err:?}");
        assert_ne!(code, ErrorCode::Unknown, "ConfigError::{err:?} must not fall back to Unknown");
        assert_eq!(code, ErrorCode::ConfigInvalid, "ConfigError::{err:?} must map to ConfigInvalid");
    }
}

proptest! {
    #[test]
    fn prop_cross_field_inequalities_hold_iff_accepted(
        idle_min in 1u64..=60_000,
        idle_max in 1u64..=60_000,
        pulse_min in 1u64..=60_000,
        pulse_max in 1u64..=60_000,
        ws_timeout in 1u64..=120_000,
        chunk in prop_oneof![4 => 1usize..=2_000, 1 => (usize::MAX - 16)..=usize::MAX],
        max_cols in 1usize..=32,
        db_max in 1usize..=40_000,
    ) {
        let raw = with_raw(|r| {
            r.idle_keepalive_min_ms = idle_min;
            r.idle_keepalive_max_ms = idle_max;
            r.active_reading_pulse_min_ms = pulse_min;
            r.active_reading_pulse_max_ms = pulse_max;
            r.ws_inbound_idle_timeout_ms = ws_timeout;
            r.relational_batch_chunk_size = chunk;
            r.db_max_bind_params = db_max;
        });
        let expected_ok = idle_min <= idle_max
            && pulse_min <= pulse_max
            && ws_timeout > idle_max.max(pulse_max)
            && chunk.checked_mul(max_cols).is_some_and(|p| p <= db_max);
        let cols = NonZeroUsize::new(max_cols).expect("proptest range starts at 1");
        let result = ValidatedRuntimeConfig::try_from_raw(raw, cols);
        prop_assert_eq!(result.is_ok(), expected_ok);
        if let Ok(cfg) = result {
            prop_assert!(
                cfg.ws_inbound_idle_timeout()
                    > cfg.idle_keepalive_interval().max().max(cfg.active_reading_pulse_interval().max())
            );
            prop_assert!(
                cfg.relational_batch_chunk_size().get().checked_mul(max_cols)
                    .is_some_and(|p| p <= cfg.db_max_bind_params().get())
            );
        }
    }
}
