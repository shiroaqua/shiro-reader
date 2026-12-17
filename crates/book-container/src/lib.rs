//! 42-byte `.book` container codec, header-bound `BLAKE3` hashing, bounded
//! `[42..42 + payload_size)` payload reader, and power-safe 4-step `fsync`
//! CAS staging primitives for ShiroReader (L2 shared infrastructure).

pub mod constants;
pub mod error;
pub mod header;
pub mod reader;
pub mod staging;

pub use constants::{
    BOOK_CONTAINER_HASH_DOMAIN, BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1,
    BOOK_TYPE_EPUB, BOOK_TYPE_PDF,
};
pub use error::ContainerIoError;
pub use header::{
    VerifiedContainerHeader, compute_header_bound_hash, encode_container_header,
    parse_container_header,
};
pub use reader::ContainerPayloadReader;
pub use staging::{
    CasDir, CasLayout, CasRegistryInsert, CommittedCasToken, DataFsynced, StagedCasFile, Unfsynced,
};
