use derive_more::{AsRef, Display, From, Into};
use uuid::Uuid;

use super::errors::BookSpanDomainError;

pub const MAX_SPAN_QUOTE_CHARS: usize = 16_384;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, From, AsRef, Into)]
pub struct BookSpanId(Uuid);

impl BookSpanId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub const fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    pub const fn as_uuid(&self) -> Uuid {
        self.0
    }

    pub const fn into_inner(self) -> Uuid {
        self.0
    }

    pub fn parse(value: impl AsRef<str>) -> Result<Self, BookSpanDomainError> {
        let raw = value.as_ref();
        if raw.is_empty() {
            return Err(BookSpanDomainError::InvalidId);
        }
        Uuid::parse_str(raw)
            .map(Self)
            .map_err(|_| BookSpanDomainError::InvalidId)
    }
}

impl Default for BookSpanId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, AsRef, Into)]
pub struct SpanQuote(String);

impl SpanQuote {
    pub fn parse(value: impl AsRef<str> + Into<String>) -> Result<Self, BookSpanDomainError> {
        let raw = value.as_ref();
        if raw.trim().is_empty()
            || raw
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            || raw.chars().count() > MAX_SPAN_QUOTE_CHARS
        {
            return Err(BookSpanDomainError::InvalidQuote);
        }
        Ok(Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Display, AsRef, Into)]
pub struct HighlightColor(String);

impl HighlightColor {
    /// Minimum allowed alpha byte (`0x1A` = 26, >= 10% opacity; 0x00 fully transparent is forbidden).
    pub const MIN_ALPHA: u8 = 0x1A;

    pub fn parse(value: impl AsRef<str>) -> Result<Self, BookSpanDomainError> {
        let raw = value.as_ref();
        let bytes = raw.as_bytes();
        if !raw.is_ascii()
            || (bytes.len() != 7 && bytes.len() != 9)
            || bytes[0] != b'#'
            || !bytes[1..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err(BookSpanDomainError::InvalidColorFormat);
        }

        let r = u8::from_str_radix(&raw[1..3], 16)
            .map_err(|_| BookSpanDomainError::InvalidColorFormat)?;
        let g = u8::from_str_radix(&raw[3..5], 16)
            .map_err(|_| BookSpanDomainError::InvalidColorFormat)?;
        let b = u8::from_str_radix(&raw[5..7], 16)
            .map_err(|_| BookSpanDomainError::InvalidColorFormat)?;
        let a = if bytes.len() == 9 {
            u8::from_str_radix(&raw[7..9], 16)
                .map_err(|_| BookSpanDomainError::InvalidColorFormat)?
        } else {
            0xFF
        };

        if a < Self::MIN_ALPHA {
            return Err(BookSpanDomainError::ColorTooTransparent);
        }

        Ok(Self(format!("#{r:02X}{g:02X}{b:02X}{a:02X}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }

    pub fn rgba(&self) -> (u8, u8, u8, u8) {
        let r = u8::from_str_radix(&self.0[1..3], 16).expect("validated highlight color R");
        let g = u8::from_str_radix(&self.0[3..5], 16).expect("validated highlight color G");
        let b = u8::from_str_radix(&self.0[5..7], 16).expect("validated highlight color B");
        let a = u8::from_str_radix(&self.0[7..9], 16).expect("validated highlight color A");
        (r, g, b, a)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightStyle {
    Highlight,
    Underline,
    WavyUnderline,
    Strikethrough,
}

impl HighlightStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Highlight => "highlight",
            Self::Underline => "underline",
            Self::WavyUnderline => "wavy_underline",
            Self::Strikethrough => "strikethrough",
        }
    }

    pub fn parse(value: &str) -> Result<Self, BookSpanDomainError> {
        match value {
            "highlight" => Ok(Self::Highlight),
            "underline" => Ok(Self::Underline),
            "wavy_underline" => Ok(Self::WavyUnderline),
            "strikethrough" => Ok(Self::Strikethrough),
            _ => Err(BookSpanDomainError::InvalidStyle),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HighlightAppearance {
    Highlight { color: HighlightColor },
    Underline { color: HighlightColor },
    WavyUnderline { color: HighlightColor },
    Strikethrough { color: Option<HighlightColor> },
}

impl HighlightAppearance {
    pub fn from_parts(
        style: HighlightStyle,
        color: Option<HighlightColor>,
    ) -> Result<Self, BookSpanDomainError> {
        match style {
            HighlightStyle::Highlight => {
                let color = color.ok_or(BookSpanDomainError::MissingColorForStyle)?;
                Ok(Self::Highlight { color })
            }
            HighlightStyle::Underline => {
                let color = color.ok_or(BookSpanDomainError::MissingColorForStyle)?;
                Ok(Self::Underline { color })
            }
            HighlightStyle::WavyUnderline => {
                let color = color.ok_or(BookSpanDomainError::MissingColorForStyle)?;
                Ok(Self::WavyUnderline { color })
            }
            HighlightStyle::Strikethrough => Ok(Self::Strikethrough { color }),
        }
    }

    pub const fn style(&self) -> HighlightStyle {
        match self {
            Self::Highlight { .. } => HighlightStyle::Highlight,
            Self::Underline { .. } => HighlightStyle::Underline,
            Self::WavyUnderline { .. } => HighlightStyle::WavyUnderline,
            Self::Strikethrough { .. } => HighlightStyle::Strikethrough,
        }
    }

    pub const fn color(&self) -> Option<&HighlightColor> {
        match self {
            Self::Highlight { color }
            | Self::Underline { color }
            | Self::WavyUnderline { color } => Some(color),
            Self::Strikethrough { color } => color.as_ref(),
        }
    }

    pub fn into_parts(self) -> (HighlightStyle, Option<HighlightColor>) {
        match self {
            Self::Highlight { color } => (HighlightStyle::Highlight, Some(color)),
            Self::Underline { color } => (HighlightStyle::Underline, Some(color)),
            Self::WavyUnderline { color } => (HighlightStyle::WavyUnderline, Some(color)),
            Self::Strikethrough { color } => (HighlightStyle::Strikethrough, color),
        }
    }
}
