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

/// Validated EPUB container-internal resource path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubResourcePath(String);

impl EpubResourcePath {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.is_empty()
            || raw.trim() != raw
            || raw.chars().any(char::is_control)
            || raw.contains('\\')
            || raw.starts_with('/')
            || raw.split('/').any(|segment| segment.is_empty() || segment == "..")
        {
            return Err(DomainError::InvalidLocator { kind: "epub_resource_path" });
        }
        Ok(Self(raw))
    }
}
impl_string_value_object!(EpubResourcePath);

/// Validated EPUB XML fragment identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubFragment(String);

impl EpubFragment {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.is_empty()
            || raw.trim() != raw
            || raw.chars().any(char::is_control)
            || raw.contains('#')
        {
            return Err(DomainError::InvalidLocator { kind: "epub_fragment" });
        }
        Ok(Self(raw))
    }
}
impl_string_value_object!(EpubFragment);

fn split_next_unescaped_comma(input: &str) -> Option<(&str, &str)> {
    let mut escaped = false;
    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '^' {
            escaped = true;
        } else if ch == ',' {
            let (head, tail) = input.split_at_checked(idx)?;
            let rest = tail.strip_prefix(',')?;
            return Some((head, rest));
        }
    }
    None
}

fn split_range_cfi_parts(raw: &str) -> Result<(&str, &str, &str), DomainError> {
    let inner = if let Some(rest) = raw.strip_prefix("epubcfi(") {
        rest.strip_suffix(')')
            .ok_or(DomainError::InvalidLocator { kind: "epub_range_cfi" })?
    } else if raw.starts_with('/') {
        raw
    } else {
        return Err(DomainError::InvalidLocator { kind: "epub_range_cfi" });
    };
    let (parent, after_parent) = split_next_unescaped_comma(inner)
        .ok_or(DomainError::InvalidLocator { kind: "epub_range_cfi" })?;
    let (start, end) = split_next_unescaped_comma(after_parent)
        .ok_or(DomainError::InvalidLocator { kind: "epub_range_cfi" })?;
    if split_next_unescaped_comma(end).is_some()
        || !parent.starts_with('/')
        || parent.len() < 2
        || start.is_empty()
        || end.is_empty()
        || inner.trim() != inner
        || inner.chars().any(char::is_control)
    {
        return Err(DomainError::InvalidLocator { kind: "epub_range_cfi" });
    }
    Ok((parent, start, end))
}

/// Validated EPUB point CFI string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubPointCfi(String);

impl EpubPointCfi {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let inner = if let Some(rest) = raw.strip_prefix("epubcfi(") {
            rest.strip_suffix(')')
                .ok_or(DomainError::InvalidLocator { kind: "epub_point_cfi" })?
        } else if raw.starts_with('/') {
            raw.as_str()
        } else {
            return Err(DomainError::InvalidLocator { kind: "epub_point_cfi" });
        };
        if !inner.starts_with('/')
            || inner.len() < 2
            || inner.trim() != inner
            || inner.chars().any(char::is_control)
            || split_next_unescaped_comma(inner).is_some()
        {
            return Err(DomainError::InvalidLocator { kind: "epub_point_cfi" });
        }
        Ok(Self(raw))
    }
}
impl_string_value_object!(EpubPointCfi);

/// Validated EPUB range CFI string with fallible point decomposition.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubRangeCfi(String);

impl EpubRangeCfi {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        split_range_cfi_parts(&raw)?;
        Ok(Self(raw))
    }

    pub fn start_point(&self) -> Result<EpubPointCfi, DomainError> {
        let (parent, start, _) = split_range_cfi_parts(&self.0)?;
        EpubPointCfi::parse(format!("epubcfi({parent}{start})"))
    }

    pub fn end_point(&self) -> Result<EpubPointCfi, DomainError> {
        let (parent, _, end) = split_range_cfi_parts(&self.0)?;
        EpubPointCfi::parse(format!("epubcfi({parent}{end})"))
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

#[cfg(test)]
mod tests {
    use crate::DomainError;

    use super::{
        BookProgression, EpubFragment, EpubPointCfi, EpubRangeCfi, EpubResourcePath,
        NormalizedRect, ReadingUnitOffset,
    };

    #[test]
    fn offset_progression_and_normalized_rect_boundaries() {
        assert_eq!(ReadingUnitOffset::try_new(0.0).map(ReadingUnitOffset::get), Ok(0.0));
        assert_eq!(ReadingUnitOffset::try_new(1.0).map(ReadingUnitOffset::get), Ok(1.0));
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.01, 1.01] {
            assert_eq!(ReadingUnitOffset::try_new(bad), Err(DomainError::InvalidLocator { kind: "reading_unit_offset" }));
        }
        assert_eq!(BookProgression::try_new(0.0).map(BookProgression::get), Ok(0.0));
        assert_eq!(BookProgression::try_new(1.0).map(BookProgression::get), Ok(1.0));
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.01, 1.01] {
            assert_eq!(BookProgression::try_new(bad), Err(DomainError::InvalidLocator { kind: "book_progression" }));
        }
        assert!(NormalizedRect::try_new(0.0, 0.0, 1.0, 1.0).is_ok());
        assert!(NormalizedRect::try_new(0.1, 0.2, 0.9, 0.8).is_ok());
        for (x, y, w, h) in [
            (0.0, 0.0, 0.0, 0.5),
            (0.0, 0.0, 0.5, 0.0),
            (-0.01, 0.0, 0.5, 0.5),
            (0.5, 0.0, 0.6, 0.5),
            (0.0, 0.5, 0.5, 0.6),
            (0.0, 0.0, 1.0 + f32::EPSILON, 0.5),
            (f32::NAN, 0.0, 0.5, 0.5),
            (0.0, 0.0, f32::INFINITY, 0.5),
        ] {
            assert_eq!(NormalizedRect::try_new(x, y, w, h), Err(DomainError::InvalidLocator { kind: "normalized_rect" }));
        }
        assert!(serde_json::from_str::<NormalizedRect>(r#"{"x":0.5,"y":0.0,"width":0.6,"height":0.5}"#).is_err());
    }

    #[test]
    fn epub_resource_path_fragment_and_cfi_boundaries() {
        for ok_path in ["ch1.xhtml", "OEBPS/text/c1.xhtml", "OEBPS/ch..1.xhtml"] {
            assert_eq!(EpubResourcePath::parse(ok_path.to_owned()).as_ref().map(EpubResourcePath::as_str), Ok(ok_path));
        }
        for bad_path in ["", "   ", " ch1.xhtml", "ch1.xhtml ", "a\0b", "a\\b", "/ch1.xhtml", "a/", "a//b", "../a.xhtml", "OEBPS/../a.xhtml", "a/.."] {
            assert_eq!(EpubResourcePath::parse(bad_path.to_owned()), Err(DomainError::InvalidLocator { kind: "epub_resource_path" }));
        }
        for ok_frag in ["sec-1", "fn_2"] {
            assert!(EpubFragment::parse(ok_frag.to_owned()).is_ok());
        }
        for bad_frag in ["", "   ", " sec", "sec ", "#sec", "a#b", "a\nb", "a\0b"] {
            assert_eq!(EpubFragment::parse(bad_frag.to_owned()), Err(DomainError::InvalidLocator { kind: "epub_fragment" }));
        }
        assert!(EpubPointCfi::parse("epubcfi(/6/2!/4/2:0)".to_owned()).is_ok());
        assert!(EpubPointCfi::parse("epubcfi(/6/2!/4/2[a^,b]:0)".to_owned()).is_ok());
        assert!(EpubPointCfi::parse("/6/2!/4/2:0".to_owned()).is_ok());
        assert!(EpubPointCfi::parse("/6/2".to_owned()).is_ok());
        for bad_point in ["", "/", "6/2", "/6/2 ", "epubcfi(/6/2", "epubcfi()", "epubcfi(/)", "epubcfi(6/2)", "epubcfi(/6/2,/1:0,/1:5)", "/6/2,/1:0,/1:5", "epubcfi(/6/2[a^^],/1:0,/1:5)", "epubcfi(/6/2\n)"] {
            assert_eq!(EpubPointCfi::parse(bad_point.to_owned()), Err(DomainError::InvalidLocator { kind: "epub_point_cfi" }));
        }
        let range = EpubRangeCfi::parse("epubcfi(/6/2,/1:0,/1:5)".to_owned());
        assert_eq!(range.as_ref().ok().and_then(|r| r.start_point().ok()).as_ref().map(EpubPointCfi::as_str), Some("epubcfi(/6/2/1:0)"));
        assert_eq!(range.as_ref().ok().and_then(|r| r.end_point().ok()).as_ref().map(EpubPointCfi::as_str), Some("epubcfi(/6/2/1:5)"));
        let escaped = EpubRangeCfi::parse("epubcfi(/6/2,/1:0[a^,b],/1:5[c^,d])".to_owned());
        assert_eq!(escaped.as_ref().ok().and_then(|r| r.start_point().ok()).as_ref().map(EpubPointCfi::as_str), Some("epubcfi(/6/2/1:0[a^,b])"));
        assert_eq!(escaped.as_ref().ok().and_then(|r| r.end_point().ok()).as_ref().map(EpubPointCfi::as_str), Some("epubcfi(/6/2/1:5[c^,d])"));
        for bad_range in ["", "epubcfi(/6/2!/4/2:0)", "epubcfi(/6/2,/1:0)", "epubcfi(/6/2,/1:0,/1:5,/1:9)", "epubcfi(/6/2,,/1:5)", "epubcfi(/6/2,/1:0,)", "epubcfi(6/2,/1:0,/1:5)", "epubcfi(/6/2,/1:0,/1:5\n)"] {
            assert_eq!(EpubRangeCfi::parse(bad_range.to_owned()), Err(DomainError::InvalidLocator { kind: "epub_range_cfi" }));
        }
    }
}
