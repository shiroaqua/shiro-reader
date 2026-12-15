//! Server database handles and single-owner database actors.
//!
//! Raw `toasty::Db` and transaction handles remain `pub(crate)` inside this module; external
//! callers interact strictly through bounded-channel actor handles.

pub mod identity_actor;
pub(crate) mod identity_db;
pub(crate) mod projection_clear;
pub(crate) mod projection_db;
pub(crate) mod projection_write_exec;
pub(crate) mod projection_writeback;

pub use identity_actor::{IdentityAuthActor, IdentityAuthHandle};
#[cfg(test)] mod identity_db_tests;
