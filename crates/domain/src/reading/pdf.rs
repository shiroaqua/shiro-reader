//! PDF destinations, normalized rectangles, and selection targets.

use serde::{Deserialize, Serialize};

use crate::DomainError;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PdfDestination {
    PageOnly { page_index: u32 },
    Xyz { page_index: u32, left: Option<f32>, top: Option<f32>, zoom: Option<f32> },
    FitH { page_index: u32, top: Option<f32> },
    FitPage { page_index: u32 },
}

#[derive(Deserialize)]
struct RawNormalizedRect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

/// Finite normalized rectangle with coordinates bounded to `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawNormalizedRect")]
pub struct NormalizedRect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl NormalizedRect {
    pub fn try_new(x: f32, y: f32, width: f32, height: f32) -> Result<Self, DomainError> {
        let all_finite =
            x.is_finite() && y.is_finite() && width.is_finite() && height.is_finite();
        let in_bounds = (0.0..=1.0).contains(&x)
            && (0.0..=1.0).contains(&y)
            && width > 0.0
            && height > 0.0
            && width <= 1.0
            && height <= 1.0
            && (x + width) <= 1.0 + f32::EPSILON
            && (y + height) <= 1.0 + f32::EPSILON;
        if all_finite && in_bounds {
            Ok(Self { x, y, width, height })
        } else {
            Err(DomainError::InvalidLocator { kind: "normalized_rect" })
        }
    }

    pub const fn x(self) -> f32 { self.x }
    pub const fn y(self) -> f32 { self.y }
    pub const fn width(self) -> f32 { self.width }
    pub const fn height(self) -> f32 { self.height }
}

impl TryFrom<RawNormalizedRect> for NormalizedRect {
    type Error = DomainError;
    fn try_from(raw: RawNormalizedRect) -> Result<Self, Self::Error> {
        Self::try_new(raw.x, raw.y, raw.width, raw.height)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfPageRects {
    pub page_index: u32,
    pub rects: Vec<NormalizedRect>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfSelectionTarget {
    pub pages: Vec<PdfPageRects>,
}
