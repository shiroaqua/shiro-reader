use entity_derive::Entity;
use jiff::Timestamp;

use crate::domain::library::book::{
    errors::BookDomainError,
    locator::{BookProgression, HighlightLocator},
    value_objects::BookId,
};

use super::{
    errors::BookSpanDomainError,
    value_objects::{BookSpanId, HighlightAppearance, SpanQuote},
};

#[derive(Debug, Clone, PartialEq, Entity)]
pub struct BookSpan {
    #[key]
    id: BookSpanId,
    book_id: BookId,
    locator: HighlightLocator,
    progression: Option<BookProgression>,
    quote: SpanQuote,
    appearance: Option<HighlightAppearance>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl BookSpan {
    pub fn new_highlight(
        book_id: BookId,
        locator: HighlightLocator,
        progression: Option<BookProgression>,
        quote: SpanQuote,
        appearance: HighlightAppearance,
    ) -> Result<Self, BookDomainError> {
        locator.validate()?;
        let now = Timestamp::now();
        Ok(Self {
            id: BookSpanId::new(),
            book_id,
            locator,
            progression,
            quote,
            appearance: Some(appearance),
            created_at: now,
            updated_at: now,
        })
    }

    pub fn new_anchor(
        book_id: BookId,
        locator: HighlightLocator,
        progression: Option<BookProgression>,
        quote: SpanQuote,
    ) -> Result<Self, BookDomainError> {
        locator.validate()?;
        let now = Timestamp::now();
        Ok(Self {
            id: BookSpanId::new(),
            book_id,
            locator,
            progression,
            quote,
            appearance: None,
            created_at: now,
            updated_at: now,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reconstruct(
        id: BookSpanId,
        book_id: BookId,
        locator: HighlightLocator,
        progression: Option<BookProgression>,
        quote: SpanQuote,
        appearance: Option<HighlightAppearance>,
        created_at: Timestamp,
        updated_at: Timestamp,
    ) -> Result<Self, BookDomainError> {
        locator.validate()?;
        Ok(Self {
            id,
            book_id,
            locator,
            progression,
            quote,
            appearance,
            created_at,
            updated_at,
        })
    }

    pub fn id(&self) -> &BookSpanId {
        &self.id
    }

    pub fn book_id(&self) -> &BookId {
        &self.book_id
    }

    pub fn locator(&self) -> &HighlightLocator {
        &self.locator
    }

    pub const fn progression(&self) -> Option<BookProgression> {
        self.progression
    }

    pub fn quote(&self) -> &SpanQuote {
        &self.quote
    }

    pub const fn appearance(&self) -> Option<&HighlightAppearance> {
        self.appearance.as_ref()
    }

    pub const fn is_highlight(&self) -> bool {
        self.appearance.is_some()
    }

    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    pub const fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    pub fn change_appearance(
        &mut self,
        appearance: HighlightAppearance,
    ) -> Result<BookSpanChange<'_>, BookSpanDomainError> {
        if self.appearance.as_ref() == Some(&appearance) {
            return Err(BookSpanDomainError::AppearanceUnchanged);
        }
        self.appearance = Some(appearance);
        self.updated_at = Timestamp::now();
        Ok(BookSpanChange::new(
            self,
            BookSpanFields::APPEARANCE | BookSpanFields::UPDATED_AT,
        ))
    }

    pub fn clear_appearance(&mut self) -> Result<BookSpanChange<'_>, BookSpanDomainError> {
        if self.appearance.is_none() {
            return Err(BookSpanDomainError::AppearanceUnchanged);
        }
        self.appearance = None;
        self.updated_at = Timestamp::now();
        Ok(BookSpanChange::new(
            self,
            BookSpanFields::APPEARANCE | BookSpanFields::UPDATED_AT,
        ))
    }
}
