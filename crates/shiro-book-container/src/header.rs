//! Verified 42-byte magicless `.book` container header model and codec signatures.

use std::io::Read;

use shiro_domain::{BookType, ContentHash, FileSize};

use crate::{BOOK_CONTAINER_HEADER_LEN, ContainerIoError};

/// Verified 42-byte magicless `.book` container header.
///
/// Fields are strictly private so values can only be constructed through
/// verified header parsing or crate-internal checked paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedContainerHeader {
    book_type: BookType,
    content_hash: ContentHash,
    payload_size: FileSize,
}

impl VerifiedContainerHeader {
    pub(crate) const fn new_verified(
        book_type: BookType,
        content_hash: ContentHash,
        payload_size: FileSize,
    ) -> Self {
        Self {
            book_type,
            content_hash,
            payload_size,
        }
    }

    /// Returns the verified book format discriminant.
    pub const fn book_type(&self) -> BookType {
        self.book_type
    }

    /// Returns the 32-byte header-bound `BLAKE3` content hash.
    pub const fn content_hash(&self) -> ContentHash {
        self.content_hash
    }

    /// Returns the verified payload size in bytes.
    pub const fn payload_size(&self) -> FileSize {
        self.payload_size
    }

    /// Returns the total on-disk container length (`42 + payload_size`), or `None` on overflow.
    pub fn total_container_len(&self) -> Option<u64> {
        self.payload_size
            .as_u64()
            .checked_add(BOOK_CONTAINER_HEADER_LEN as u64)
    }
}

/// O(1) parses and verifies the 42B magicless on-disk container header.
pub fn parse_container_header(
    buf: &[u8],
    file_len: u64,
) -> Result<VerifiedContainerHeader, ContainerIoError> {
    let _ = (buf, file_len, VerifiedContainerHeader::new_verified);
    todo!()
}

/// Computes `BLAKE3(BOOK_CONTAINER_HASH_DOMAIN || version || book_type_byte || payload_size_be || raw_payload)`.
pub fn compute_header_bound_hash(
    book_type: BookType,
    payload_size: FileSize,
    payload: &mut impl Read,
) -> Result<ContentHash, ContainerIoError> {
    let _ = (book_type, payload_size, payload, blake3::Hasher::new);
    todo!()
}

/// Encodes a verified 42B header with fixed version byte `BOOK_CONTAINER_VERSION_V1`.
pub fn encode_container_header(
    header: &VerifiedContainerHeader,
) -> [u8; BOOK_CONTAINER_HEADER_LEN] {
    let _ = header;
    todo!()
}
