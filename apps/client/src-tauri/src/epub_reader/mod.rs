pub(crate) mod byte_source;
pub(crate) mod session;
pub(crate) mod zip_index;

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_OPEN_SESSIONS: usize = 8;
pub const MAX_CENTRAL_DIR_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ZIP_ENTRIES: usize = 50_000;
pub const MAX_ENTRY_COMPRESSED_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_ENTRY_UNCOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_DEFLATE_PREALLOC_BYTES: usize = 256 * 1024;
pub const OFFLOAD_COMPRESSED_THRESHOLD: u64 = 64 * 1024;
pub const OFFLOAD_UNCOMPRESSED_THRESHOLD: u64 = 256 * 1024;

/// Strongly-typed opaque identifier for an opened EPUB reader session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
#[specta(transparent)]
pub struct EpubSessionId(Uuid);

impl EpubSessionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for EpubSessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for EpubSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenEpubResponseDto {
    pub session_id: EpubSessionId,
    pub book_id: String,
    pub file_size: u64,
    pub entries: BTreeMap<String, u64>,
}
