//! Group aggregate (`L1: domain::library::group`).

pub mod entity;
pub mod topology;
pub mod value_objects;

pub use entity::GroupSnapshot;
pub use topology::{FlatGroupTree, GroupTopoNode};
pub use value_objects::{GroupId, GroupName};
