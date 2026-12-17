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
        if raw.is_empty() || raw.trim() != raw || raw.chars().any(char::is_control) {
            return Err(DomainError::InvalidAnnotation { kind: "bookmark_label" });
        }
        Ok(Self(raw))
    }
}
impl_string_value_object!(BookmarkLabel);

/// Validated quoted text excerpt for a book span.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SpanQuote(String);

impl SpanQuote {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let has_disallowed_control =
            raw.chars().any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'));
        if raw.is_empty() || raw.trim() != raw || has_disallowed_control {
            return Err(DomainError::InvalidAnnotation { kind: "span_quote" });
        }
        Ok(Self(raw))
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
        let Some(hex) = raw.strip_prefix('#') else {
            return Err(DomainError::InvalidAnnotation { kind: "highlight_color" });
        };
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DomainError::InvalidAnnotation { kind: "highlight_color" });
        }
        match hex.len() {
            6 => Ok(Self(raw)),
            8 => {
                let Some((_, alpha_hex)) = hex.split_at_checked(6) else {
                    return Err(DomainError::InvalidAnnotation { kind: "highlight_color" });
                };
                let Ok(alpha) = u8::from_str_radix(alpha_hex, 16) else {
                    return Err(DomainError::InvalidAnnotation { kind: "highlight_color" });
                };
                if alpha < Self::MIN_ALPHA {
                    return Err(DomainError::InvalidAnnotation { kind: "highlight_color" });
                }
                Ok(Self(raw))
            }
            _ => Err(DomainError::InvalidAnnotation { kind: "highlight_color" }),
        }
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

#[cfg(test)]
mod tests {
    use crate::DomainError;

    use super::{BookmarkLabel, HighlightColor, SpanQuote};

    #[test]
    fn bookmark_label_and_span_quote_boundaries() {
        assert_eq!(BookmarkLabel::parse("Chapter 1".to_owned()).as_ref().map(BookmarkLabel::as_str), Ok("Chapter 1"));
        for bad in ["", "   ", " a", "a ", "a\nb", "a\tb", "a\0b"] {
            assert_eq!(
                BookmarkLabel::parse(bad.to_owned()),
                Err(DomainError::InvalidAnnotation { kind: "bookmark_label" })
            );
        }

        let multiline = "Line 1\nLine 2\r\n\tIndented";
        assert_eq!(SpanQuote::parse(multiline.to_owned()).as_ref().map(SpanQuote::as_str), Ok(multiline));
        for bad in ["", "   ", "\n", " a", "a ", "a\0b", "a\x1fb"] {
            assert_eq!(
                SpanQuote::parse(bad.to_owned()),
                Err(DomainError::InvalidAnnotation { kind: "span_quote" })
            );
        }
    }

    #[test]
    fn highlight_color_hex_and_min_alpha_boundaries() {
        for ok in ["#FFCC00", "#ffcc00", "#FFCC001A", "#ffcc001a", "#FFCC00FF"] {
            assert_eq!(HighlightColor::parse(ok.to_owned()).as_ref().map(HighlightColor::as_str), Ok(ok));
        }
        for bad in [
            "#FFCC0019",
            "#FFCC0000",
            "FFCC00",
            "FFCC00FF",
            "#FFF",
            "#FFFF",
            "#FFCC001",
            "#FFCC001AA",
            "#GGGGGG",
            "#GGGGGGFF",
            "",
            " #FFCC00",
        ] {
            assert_eq!(
                HighlightColor::parse(bad.to_owned()),
                Err(DomainError::InvalidAnnotation { kind: "highlight_color" })
            );
        }
        assert!(serde_json::from_str::<HighlightColor>("\"#FFCC0019\"").is_err());
        assert!(serde_json::from_str::<HighlightColor>("\"#FFCC001A\"").is_ok());
        assert!(serde_json::from_str::<HighlightColor>("\"#FFCC00\"").is_ok());
    }
}
