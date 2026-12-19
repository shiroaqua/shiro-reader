//! Reading and document positioning subdomain (`L1: domain::reading`).

pub mod epub;
pub mod locator;
pub mod pdf;
pub mod progress;

pub use epub::{EpubFragment, EpubPointCfi, EpubPointTarget, EpubRangeCfi, EpubResourcePath};
pub use locator::{BookmarkLocator, HighlightLocator, NavigationLocator, SectionKey};
pub use pdf::{NormalizedRect, PdfDestination, PdfPageRects, PdfSelectionTarget};
pub use progress::{BookProgression, ReadingUnitOffset};

#[cfg(test)]
mod tests {
    use crate::DomainError;

    use super::{BookProgression, NormalizedRect, ReadingUnitOffset};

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
}
