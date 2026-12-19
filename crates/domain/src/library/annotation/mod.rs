//! Reading annotations subdomain: bookmarks and highlight spans (`L1: domain::library::annotation`).

pub mod bookmark;
pub mod span;

use serde::{Deserialize, Serialize};

pub use bookmark::{BookmarkId, BookmarkLabel, BookmarkSnapshot};
pub use span::{
    BookSpanSnapshot, HighlightAppearance, HighlightColor, HighlightStyle, SpanId, SpanQuote,
};

/// Union identifier for book annotations (`Bookmark` or `BookSpan`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum AnnotationId {
    Bookmark(BookmarkId),
    Span(SpanId),
}

#[cfg(test)]
mod tests {
    use crate::DomainError;

    use super::{BookmarkLabel, SpanQuote};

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
}
