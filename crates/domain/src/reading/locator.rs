//! Unified format-agnostic section keys and document locators.

use serde::{Deserialize, Serialize};

use super::epub::{EpubFragment, EpubPointTarget, EpubRangeCfi, EpubResourcePath};
use super::pdf::{PdfDestination, PdfSelectionTarget};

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
