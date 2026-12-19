//! Bookmark annotation (`L1: domain::library::annotation::bookmark`).

pub mod entity;
pub mod value_objects;

pub use entity::BookmarkSnapshot;
pub use value_objects::{BookmarkId, BookmarkLabel};
