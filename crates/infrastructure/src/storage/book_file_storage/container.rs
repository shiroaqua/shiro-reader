use std::{
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::Context;
use blake3::Hash;
use bytes::Bytes;
use shiro_application::library::ports::BookFileStorageError;
use shiro_domain::library::book::value_objects::BookFileType;

// -----------------------------------------------------------------------------
// Container Format Constants & Header Codec
// -----------------------------------------------------------------------------

pub(super) const BOOK_FILE_VERSION: u8 = 1;
pub(super) const BOOK_FILE_HEADER_SIZE: u64 = 1 + 1 + 32 + 8 + 4;

const BOOK_FILE_TYPE_PDF: u8 = 0;
const BOOK_FILE_TYPE_EPUB: u8 = 1;

pub(super) fn encode_book_file_header(
    file_type: BookFileType,
    file_hash: &Hash,
    file_size: u64,
    page_count: Option<u32>,
) -> [u8; BOOK_FILE_HEADER_SIZE as usize] {
    let mut header = [0u8; BOOK_FILE_HEADER_SIZE as usize];
    header[0] = BOOK_FILE_VERSION;
    header[1] = match file_type {
        BookFileType::PDF => BOOK_FILE_TYPE_PDF,
        BookFileType::EPUB => BOOK_FILE_TYPE_EPUB,
    };
    header[2..34].copy_from_slice(file_hash.as_bytes());
    header[34..42].copy_from_slice(&file_size.to_be_bytes());
    header[42..46].copy_from_slice(&page_count.unwrap_or(0).to_be_bytes());
    header
}

pub(super) fn read_book_file_type(file: &mut std::fs::File) -> io::Result<BookFileType> {
    let mut buf = [0u8; 1];
    file.read_exact(&mut buf)?;
    match buf[0] {
        BOOK_FILE_TYPE_PDF => Ok(BookFileType::PDF),
        BOOK_FILE_TYPE_EPUB => Ok(BookFileType::EPUB),
        _ => Err(io::Error::from(io::ErrorKind::Unsupported)),
    }
}

pub(super) fn read_book_file_hash(file: &mut std::fs::File) -> io::Result<Hash> {
    let mut buf = [0u8; 32];
    file.read_exact(&mut buf)?;
    Ok(Hash::from_bytes(buf))
}

// -----------------------------------------------------------------------------
// Container Payload Access
// -----------------------------------------------------------------------------

pub(super) fn open_book_content_reader(
    path: &Path,
    payload_size: u64,
) -> anyhow::Result<BookFileContentReader> {
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("failed to open book file at {}", path.display()))?;
    let mut version = [0u8; 1];
    file.read_exact(&mut version)
        .with_context(|| format!("failed to read book file header version at {}", path.display()))?;
    if version[0] != BOOK_FILE_VERSION {
        anyhow::bail!(
            "unsupported book file container version {} (expected {}) at {}",
            version[0],
            BOOK_FILE_VERSION,
            path.display()
        );
    }

    BookFileContentReader::new(file, BOOK_FILE_HEADER_SIZE, payload_size)
        .with_context(|| format!("failed to seek book payload at {}", path.display()))
}

pub(super) fn read_book_file_exact_at(
    path: &Path,
    physical_offset: u64,
    len: usize,
) -> Result<Bytes, BookFileStorageError> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(BookFileStorageError::NotFound);
        }
        Err(err) => return Err(BookFileStorageError::Io(err)),
    };

    let mut version = [0u8; 1];
    file.read_exact(&mut version)?;
    if version[0] != BOOK_FILE_VERSION {
        return Err(BookFileStorageError::Unsupported);
    }

    let mut buf = vec![0u8; len];
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_exact_at(&mut buf, physical_offset)?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut read = 0usize;
        while read < len {
            let n = file.seek_read(&mut buf[read..], physical_offset + read as u64)?;
            if n == 0 {
                return Err(BookFileStorageError::Io(io::Error::from(
                    io::ErrorKind::UnexpectedEof,
                )));
            }
            read += n;
        }
    }
    Ok(Bytes::from(buf))
}

// -----------------------------------------------------------------------------
// Bounded Payload Reader
// -----------------------------------------------------------------------------

/// Exposes only the book payload while keeping reads and seeks on the original file.
pub(in crate::storage) struct BookFileContentReader {
    file: std::fs::File,
    start: u64,
    len: u64,
    position: u64,
}

impl BookFileContentReader {
    pub(in crate::storage) fn new(
        mut file: std::fs::File,
        start: u64,
        len: u64,
    ) -> io::Result<Self> {
        file.seek(SeekFrom::Start(start))?;
        Ok(Self {
            file,
            start,
            len,
            position: 0,
        })
    }
}

impl Read for BookFileContentReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.len.saturating_sub(self.position);
        if remaining == 0 {
            return Ok(0);
        }

        let count = (&mut self.file).take(remaining).read(buf)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for BookFileContentReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let position = match from {
            SeekFrom::Start(position) => position,
            SeekFrom::End(offset) => seek_offset(self.len, offset)?,
            SeekFrom::Current(offset) => seek_offset(self.position, offset)?,
        };
        let physical_position = self
            .start
            .checked_add(position)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        self.file.seek(SeekFrom::Start(physical_position))?;
        self.position = position;
        Ok(position)
    }
}

fn seek_offset(base: u64, offset: i64) -> io::Result<u64> {
    if offset >= 0 {
        base.checked_add(offset as u64)
    } else {
        base.checked_sub(offset.unsigned_abs())
    }
    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
}
