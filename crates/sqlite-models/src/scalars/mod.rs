//! Persisted `#[derive(toasty::Embed)]` scalar wrappers (`Db*`).

pub mod ids;
pub mod values;

pub use ids::{
    DbBookId, DbBookmarkId, DbCommandId, DbDeviceId, DbGroupId, DbServerId, DbSessionId, DbSpanId,
    DbTagId, DbUserId,
};
pub use values::*;
