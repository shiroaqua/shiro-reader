//! Bounded `[42..42 + payload_size)` `.book` container payload reader (`Rule G-3(4)`).

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use shiro_domain::FileSize;

use crate::{
    BOOK_CONTAINER_HEADER_LEN, ContainerIoError, VerifiedContainerHeader, parse_container_header,
};

/// Bounded reader exposing logical payload offsets `[0..payload_size)` over physical
/// container bytes `[42..42 + payload_size)` (`Rule G-3(4)`).
///
/// Fields are strictly private so upper-layer parsers can only open a `.book`
/// container through verified 42-byte header entrypoints.
#[derive(Debug)]
pub struct ContainerPayloadReader<R> {
    inner: R,
    payload_offset: u64,
    payload_size: FileSize,
    cursor: u64,
}

impl ContainerPayloadReader<File> {
    /// Opens a `.book` container file, verifies its 42-byte header and file length,
    /// and positions the stream at physical offset 42.
    pub fn open(path: &Path) -> Result<(VerifiedContainerHeader, Self), ContainerIoError> {
        let file = File::open(path).map_err(|source| ContainerIoError::Io {
            stage: "open_container",
            source,
        })?;
        Self::from_file(file)
    }

    /// Constructs a bounded payload reader from an already-opened read-only file handle
    /// (including FDs passed via `SCM_RIGHTS` / `DuplicateHandle`).
    pub fn from_file(file: File) -> Result<(VerifiedContainerHeader, Self), ContainerIoError> {
        let mut file = file;
        let file_len = file
            .metadata()
            .map_err(|source| ContainerIoError::Io {
                stage: "stat_container",
                source,
            })?
            .len();

        file.seek(SeekFrom::Start(0))
            .map_err(|source| ContainerIoError::Io {
                stage: "seek_container_header",
                source,
            })?;

        let header_len_u64 = BOOK_CONTAINER_HEADER_LEN as u64;
        if file_len < header_len_u64 {
            let actual = match usize::try_from(file_len) {
                Ok(len) => len,
                Err(_) => usize::MAX,
            };
            return Err(ContainerIoError::HeaderTruncated {
                expected: BOOK_CONTAINER_HEADER_LEN,
                actual,
            });
        }

        let mut raw_hdr = [0u8; BOOK_CONTAINER_HEADER_LEN];
        file.read_exact(&mut raw_hdr)
            .map_err(|source| ContainerIoError::Io {
                stage: "read_container_header",
                source,
            })?;

        let header = parse_container_header(&raw_hdr, file_len)?;
        Ok((
            header,
            Self {
                inner: file,
                payload_offset: header_len_u64,
                payload_size: header.payload_size(),
                cursor: 0,
            },
        ))
    }
}

impl<R: Read + Seek> ContainerPayloadReader<R> {
    /// Returns the verified payload length in bytes.
    pub const fn payload_size(&self) -> FileSize {
        self.payload_size
    }

    /// Returns the current logical cursor within `[0..=payload_size]`.
    pub const fn position(&self) -> u64 {
        self.cursor
    }

    /// Reads exact bytes starting at logical `relative_offset` within `[0..payload_size)`.
    pub fn read_exact_at(
        &mut self,
        relative_offset: u64,
        buf: &mut [u8],
    ) -> Result<(), ContainerIoError> {
        let read_len = u64::try_from(buf.len()).map_err(|_| ContainerIoError::OutOfBoundsSeek)?;
        let end = relative_offset
            .checked_add(read_len)
            .ok_or(ContainerIoError::OutOfBoundsSeek)?;
        if end > self.payload_size.as_u64() {
            return Err(ContainerIoError::OutOfBoundsSeek);
        }

        self.seek(SeekFrom::Start(relative_offset))
            .map_err(|source| ContainerIoError::Io {
                stage: "read_exact_at",
                source,
            })?;
        self.read_exact(buf)
            .map_err(|source| ContainerIoError::Io {
                stage: "read_exact_at",
                source,
            })
    }
}

impl<R: Read + Seek> Read for ContainerPayloadReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.payload_size.as_u64().saturating_sub(self.cursor);
        if remaining == 0 || buf.is_empty() {
            return Ok(0);
        }

        let max_len = match usize::try_from(remaining) {
            Ok(len) => len.min(buf.len()),
            Err(_) => buf.len(),
        };
        let Some(window) = buf.get_mut(..max_len) else {
            return Ok(0);
        };

        let bytes_read = self.inner.read(window)?;
        if bytes_read > window.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "underlying reader returned byte count exceeding bounded window",
            ));
        }
        let read_u64 = u64::try_from(bytes_read).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "read byte count exceeds u64 range",
            )
        })?;
        self.cursor = self.cursor.saturating_add(read_u64);
        Ok(bytes_read)
    }
}

impl<R: Read + Seek> Seek for ContainerPayloadReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let payload_len = self.payload_size.as_u64();
        let target = match pos {
            SeekFrom::Start(offset) => {
                if offset > payload_len {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "seek past container payload end",
                    ));
                }
                offset
            }
            SeekFrom::Current(delta) => match self.cursor.checked_add_signed(delta) {
                Some(offset) if offset <= payload_len => offset,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "seek out of container payload bounds",
                    ));
                }
            },
            SeekFrom::End(delta) => match payload_len.checked_add_signed(delta) {
                Some(offset) if offset <= payload_len => offset,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "seek out of container payload bounds",
                    ));
                }
            },
        };

        let physical = self.payload_offset.checked_add(target).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "physical offset overflow")
        })?;
        self.inner.seek(SeekFrom::Start(physical))?;
        self.cursor = target;
        Ok(target)
    }
}
