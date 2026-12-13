//! Annotation text value objects and closed highlight appearance ADTs.

use serde::{Deserialize, Serialize};

use crate::DomainError;
use crate::locator::impl_string_value_object;

/// Validated bookmark label text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct BookmarkLabel(String);

impl BookmarkLabel {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }
}
impl_string_value_object!(BookmarkLabel);

/// Validated quoted text excerpt for a book span.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SpanQuote(String);

impl SpanQuote {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }
}
impl_string_value_object!(SpanQuote);

/// Validated highlight color value enforcing minimum alpha opacity (`MIN_ALPHA`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct HighlightColor(String);

impl HighlightColor {
    pub const MIN_ALPHA: u8 = 0x1A;

    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let _ = raw;
        todo!()
    }
}
impl_string_value_object!(HighlightColor);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighlightStyle {
    Highlight,
    Underline,
    WavyUnderline,
    Strikethrough,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "style", rename_all = "snake_case")]
pub enum HighlightAppearance {
    Highlight { color: HighlightColor },
    Underline { color: HighlightColor },
    WavyUnderline { color: HighlightColor },
    Strikethrough { color: Option<HighlightColor> },
}

impl HighlightAppearance {
    pub const fn style(&self) -> HighlightStyle {
        match self {
            Self::Highlight { .. } => HighlightStyle::Highlight,
            Self::Underline { .. } => HighlightStyle::Underline,
            Self::WavyUnderline { .. } => HighlightStyle::WavyUnderline,
            Self::Strikethrough { .. } => HighlightStyle::Strikethrough,
        }
    }

    pub fn color(&self) -> Option<&HighlightColor> {
        match self {
            Self::Highlight { color }
            | Self::Underline { color }
            | Self::WavyUnderline { color } => Some(color),
            Self::Strikethrough { color } => color.as_ref(),
        }
    }
}
