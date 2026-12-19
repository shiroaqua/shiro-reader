//! Pure `BookSpan` entity snapshot.

use serde::{Deserialize, Serialize};

use super::value_objects::{HighlightAppearance, SpanId, SpanQuote};
use crate::library::book::BookId;
use crate::primitives::Timestamp;
use crate::reading::{BookProgression, HighlightLocator, SectionKey};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookSpanSnapshot {
    pub id: SpanId,
    pub book_id: BookId,
    pub locator: HighlightLocator,
    pub progression: Option<BookProgression>,
    pub quote: SpanQuote,
    pub appearance: HighlightAppearance,
    pub section_keys: Vec<SectionKey>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
