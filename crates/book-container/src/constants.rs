//! Compile-time binary format constants for the 42-byte magicless `.book` container.

/// Fixed 42-byte on-disk header size (`1B version + 1B book_type + 32B content_hash + 8B payload_size`).
pub const BOOK_CONTAINER_HEADER_LEN: usize = 42;

/// Container header format version `0x01`.
pub const BOOK_CONTAINER_VERSION_V1: u8 = 0x01;

/// Only enters the BLAKE3 hash preimage; MUST NEVER be written into the 42B on-disk header.
pub const BOOK_CONTAINER_HASH_DOMAIN: &[u8] = b"shiro-book-v1";

/// On-disk book type discriminant for PDF containers.
pub const BOOK_TYPE_PDF: u8 = 0;

/// On-disk book type discriminant for EPUB containers.
pub const BOOK_TYPE_EPUB: u8 = 1;
