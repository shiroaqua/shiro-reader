//! Tag aggregate (`L1: domain::library::tag`).

pub mod entity;
pub mod topology;
pub mod value_objects;

pub use entity::{BookTagSnapshot, TagSnapshot};
pub use topology::{FlatTagTree, TagTopoNode};
pub use value_objects::{CompiledTagRegex, TagColor, TagId, TagName, TagValue, TagValueRule};
