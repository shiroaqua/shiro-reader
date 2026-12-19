//! Reading progress and normalized offset value objects.

use serde::{Deserialize, Serialize};

use crate::DomainError;

/// Finite reading unit offset constrained to `[0.0, 1.0]`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f32")]
pub struct ReadingUnitOffset(f32);

impl ReadingUnitOffset {
    pub fn try_new(value: f32) -> Result<Self, DomainError> {
        if value.is_finite() && (0.0..=1.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err(DomainError::InvalidLocator { kind: "reading_unit_offset" })
        }
    }

    pub const fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f32> for ReadingUnitOffset {
    type Error = DomainError;
    fn try_from(value: f32) -> Result<Self, Self::Error> {
        Self::try_new(value)
    }
}

impl From<ReadingUnitOffset> for f32 {
    fn from(value: ReadingUnitOffset) -> Self {
        value.get()
    }
}

/// Finite whole-book progression constrained to `[0.0, 1.0]`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f64")]
pub struct BookProgression(f64);

impl BookProgression {
    pub fn try_new(value: f64) -> Result<Self, DomainError> {
        if value.is_finite() && (0.0..=1.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err(DomainError::InvalidLocator { kind: "book_progression" })
        }
    }

    pub const fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for BookProgression {
    type Error = DomainError;
    fn try_from(value: f64) -> Result<Self, Self::Error> {
        Self::try_new(value)
    }
}

impl From<BookProgression> for f64 {
    fn from(value: BookProgression) -> Self {
        value.get()
    }
}
