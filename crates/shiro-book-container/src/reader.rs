//! Bounded `[42..42 + payload_size)` `.book` container payload reader (`Rule G-3(4)`).

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use shiro_domain::FileSize;

use crate::{ContainerIoError, VerifiedContainerHeader};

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
        let _ = path;
        todo!()
    }

    /// Constructs a bounded payload reader from an already-opened read-only file handle
    /// (including FDs passed via `SCM_RIGHTS` / `DuplicateHandle`).
    pub fn from_file(file: File) -> Result<(VerifiedContainerHeader, Self), ContainerIoError> {
        let _ = file;
        todo!()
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
        let _ = (
            &mut self.inner,
            self.payload_offset,
            relative_offset,
            buf,
            bytes::Bytes::new,
        );
        todo!()
    }
}

impl<R: Read + Seek> Read for ContainerPayloadReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let _ = buf;
        todo!()
    }
}

impl<R: Read + Seek> Seek for ContainerPayloadReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let _ = pos;
        todo!()
    }
}
