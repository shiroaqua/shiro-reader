//! Highlight span annotation (`L1: domain::library::annotation::span`).

pub mod entity;
pub mod value_objects;

pub use entity::BookSpanSnapshot;
pub use value_objects::{HighlightAppearance, HighlightColor, HighlightStyle, SpanId, SpanQuote};
