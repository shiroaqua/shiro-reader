//! Validated positive duration primitives shared across configuration boundaries.

use std::time::Duration;

use crate::ConfigError;

/// Strictly positive [`Duration`] newtype (`> Duration::ZERO`).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NonZeroDuration(Duration);

impl NonZeroDuration {
    /// Constructs a [`NonZeroDuration`] from milliseconds, clamping `0` up to `1ms`.
    #[must_use]
    pub const fn from_millis_clamped(ms: u64) -> Self {
        let clamped = if ms == 0 { 1 } else { ms };
        Self(Duration::from_millis(clamped))
    }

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
    /// Constructs a [`DurationRange`] from milliseconds, clamping `0` up to `1ms` and `max >= min`.
    #[must_use]
    pub const fn from_millis_clamped(min_ms: u64, max_ms: u64) -> Self {
        let lo = if min_ms == 0 { 1 } else { min_ms };
        let hi = if max_ms < lo { lo } else { max_ms };
        Self {
            min: NonZeroDuration::from_millis_clamped(lo),
            max: NonZeroDuration::from_millis_clamped(hi),
        }
    }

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
