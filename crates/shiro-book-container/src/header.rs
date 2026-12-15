//! Verified 42-byte magicless `.book` container header model and codec signatures.

use std::io::{Error, ErrorKind, Read};

use shiro_domain::{BookType, ContentHash, FileSize};

use crate::{
    BOOK_CONTAINER_HASH_DOMAIN, BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1,
    BOOK_TYPE_EPUB, BOOK_TYPE_PDF, ContainerIoError,
};

const HASH_STREAM_CHUNK_LEN: usize = 16 * 1024;

const fn book_type_to_byte(book_type: BookType) -> u8 {
    match book_type {
        BookType::Pdf => BOOK_TYPE_PDF,
        BookType::Epub => BOOK_TYPE_EPUB,
    }
}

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
    let header_bytes: &[u8; BOOK_CONTAINER_HEADER_LEN] = buf
        .first_chunk::<BOOK_CONTAINER_HEADER_LEN>()
        .ok_or(ContainerIoError::HeaderTruncated {
            expected: BOOK_CONTAINER_HEADER_LEN,
            actual: buf.len(),
        })?;

    let [
        version,
        book_type_byte,
        hash_bytes @ ..,
        s0,
        s1,
        s2,
        s3,
        s4,
        s5,
        s6,
        s7,
    ] = *header_bytes;

    if version != BOOK_CONTAINER_VERSION_V1 {
        return Err(ContainerIoError::UnsupportedVersion { found: version });
    }

    let book_type = match book_type_byte {
        BOOK_TYPE_PDF => BookType::Pdf,
        BOOK_TYPE_EPUB => BookType::Epub,
        found => return Err(ContainerIoError::UnsupportedBookType { found }),
    };

    let content_hash = ContentHash::from_bytes(hash_bytes);
    let payload_size_u64 = u64::from_be_bytes([s0, s1, s2, s3, s4, s5, s6, s7]);
    let payload_size = FileSize::try_new(payload_size_u64)
        .map_err(|_| ContainerIoError::PayloadSizeOutOfRange(payload_size_u64))?;

    let expected_len = payload_size_u64
        .checked_add(BOOK_CONTAINER_HEADER_LEN as u64)
        .ok_or(ContainerIoError::LengthMismatch {
            declared: u64::MAX,
            actual: file_len,
        })?;
    if expected_len != file_len {
        return Err(ContainerIoError::LengthMismatch {
            declared: expected_len,
            actual: file_len,
        });
    }

    Ok(VerifiedContainerHeader::new_verified(
        book_type,
        content_hash,
        payload_size,
    ))
}

/// Computes `BLAKE3(BOOK_CONTAINER_HASH_DOMAIN || version || book_type_byte || payload_size_be || raw_payload)`.
pub fn compute_header_bound_hash(
    book_type: BookType,
    payload_size: FileSize,
    payload: &mut impl Read,
) -> Result<ContentHash, ContainerIoError> {
    let declared = payload_size.as_u64();
    let mut hasher = blake3::Hasher::new();
    hasher.update(BOOK_CONTAINER_HASH_DOMAIN);
    hasher.update(&[BOOK_CONTAINER_VERSION_V1, book_type_to_byte(book_type)]);
    hasher.update(&declared.to_be_bytes());

    let mut chunk = [0u8; HASH_STREAM_CHUNK_LEN];
    let mut total_read: u64 = 0;

    loop {
        let read_bytes = match payload.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(source) => {
                return Err(ContainerIoError::Io {
                    stage: "hash_payload",
                    source,
                });
            }
        };

        let Some(slice) = chunk.get(..read_bytes) else {
            return Err(ContainerIoError::Io {
                stage: "hash_payload",
                source: Error::new(
                    ErrorKind::InvalidData,
                    "reader returned byte count exceeding buffer length",
                ),
            });
        };

        let read_u64 = u64::try_from(read_bytes).map_err(|_| ContainerIoError::LengthMismatch {
            declared,
            actual: u64::MAX,
        })?;
        total_read = total_read
            .checked_add(read_u64)
            .ok_or(ContainerIoError::LengthMismatch {
                declared,
                actual: u64::MAX,
            })?;
        if total_read > declared {
            return Err(ContainerIoError::LengthMismatch {
                declared,
                actual: total_read,
            });
        }

        hasher.update(slice);
    }

    if total_read != declared {
        return Err(ContainerIoError::LengthMismatch {
            declared,
            actual: total_read,
        });
    }

    Ok(ContentHash::from_bytes(*hasher.finalize().as_bytes()))
}

/// Encodes a verified 42B header with fixed version byte `BOOK_CONTAINER_VERSION_V1`.
pub fn encode_container_header(
    header: &VerifiedContainerHeader,
) -> [u8; BOOK_CONTAINER_HEADER_LEN] {
    let prefix_bytes = [
        BOOK_CONTAINER_VERSION_V1,
        book_type_to_byte(header.book_type()),
    ];
    let content_hash = header.content_hash();
    let hash_bytes = content_hash.as_bytes();
    let size_bytes = header.payload_size().as_u64().to_be_bytes();

    let mut out = [0u8; BOOK_CONTAINER_HEADER_LEN];
    let (prefix, rest) = out.split_at_mut(prefix_bytes.len());
    let (hash_slot, size_slot) = rest.split_at_mut(hash_bytes.len());
    prefix.copy_from_slice(&prefix_bytes);
    hash_slot.copy_from_slice(hash_bytes);
    size_slot.copy_from_slice(&size_bytes);
    out
}
