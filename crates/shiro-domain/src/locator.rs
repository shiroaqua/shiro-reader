//! Pure book locator and progression value objects for EPUB and PDF formats.

use serde::{Deserialize, Serialize};

use crate::DomainError;

macro_rules! impl_string_value_object {
    ($ty:ty) => {
        impl $ty {
            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }

            pub fn into_inner(self) -> String {
                self.0
            }
        }

        impl TryFrom<String> for $ty {
            type Error = $crate::DomainError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::parse(value)
            }
        }

        impl From<$ty> for String {
            fn from(value: $ty) -> Self {
                value.into_inner()
            }
        }

        impl AsRef<str> for $ty {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl ::std::fmt::Display for $ty {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

pub(crate) use impl_string_value_object;

/// Finite reading unit offset constrained to `[0.0, 1.0]`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f32")]
pub struct ReadingUnitOffset(f32);

impl ReadingUnitOffset {
    pub fn try_new(value: f32) -> Result<Self, DomainError> {
        let _ = value;
        todo!()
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
        let _ = value;
        todo!()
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

/// Validated EPUB container-internal resource path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubResourcePath(String);

impl EpubResourcePath {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }
}
impl_string_value_object!(EpubResourcePath);

/// Validated EPUB XML fragment identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubFragment(String);

impl EpubFragment {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }
}
impl_string_value_object!(EpubFragment);

/// Validated EPUB point CFI string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubPointCfi(String);

impl EpubPointCfi {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }
}
impl_string_value_object!(EpubPointCfi);

/// Validated EPUB range CFI string with fallible point decomposition.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubRangeCfi(String);

impl EpubRangeCfi {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }

    pub fn start_point(&self) -> Result<EpubPointCfi, DomainError> {
        let _ = self;
        todo!()
    }

    pub fn end_point(&self) -> Result<EpubPointCfi, DomainError> {
        let _ = self;
        todo!()
    }
}
impl_string_value_object!(EpubRangeCfi);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum EpubPointTarget {
    Cfi(EpubPointCfi),
    UnitOffset(ReadingUnitOffset),
}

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
        let _ = (x, y, width, height);
        todo!()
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "format", content = "key", rename_all = "snake_case")]
pub enum SectionKey {
    Epub(EpubResourcePath),
    Pdf(u32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum BookmarkLocator {
    Epub {
        resource_path: EpubResourcePath,
        fragment: Option<EpubFragment>,
        target: EpubPointTarget,
    },
    Pdf {
        destination: PdfDestination,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum HighlightLocator {
    Epub {
        resource_path: EpubResourcePath,
        range_cfi: EpubRangeCfi,
    },
    Pdf {
        selection: PdfSelectionTarget,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum NavigationLocator {
    Epub {
        resource_path: EpubResourcePath,
        fragment: Option<EpubFragment>,
        target: EpubPointTarget,
    },
    Pdf {
        destination: PdfDestination,
    },
}
