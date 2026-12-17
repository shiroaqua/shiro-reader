//! Power-safe 4-step non-overwriting `fsync` CAS staging typestate (`Rule G-4(1)`).

use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    marker::PhantomData,
    path::{Path, PathBuf},
};

use domain::{BookType, ContentHash, FileSize};

use crate::{
    BOOK_CONTAINER_HASH_DOMAIN, BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1,
    ContainerIoError, VerifiedContainerHeader, encode_container_header, parse_container_header,
};

const STREAM_COPY_CHUNK_LEN: usize = 16 * 1024;
const STAGING_FILE_PREFIX: &str = ".stage-";
const STAGING_FILE_SUFFIX: &str = ".tmp";
const CAS_BOOKS_SUBDIR: &str = "books";
const CAS_STAGING_SUBDIR: &str = "staging";
const CAS_COVERS_SUBDIR: &str = "covers";

/// Physical directory layout for committed CAS `.book` containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasLayout {
    /// Client-side flat layout: `<root>/books/<blake3>.book`.
    Flat,
    /// Server-side 2-hex-char prefix sharded layout: `<root>/books/<xx>/<blake3>.book`.
    Sharded,
}

/// Validated handle to a fixed `<root>/{books,staging,covers}` directory hierarchy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasDir {
    books_dir: PathBuf,
    staging_dir: PathBuf,
    covers_dir: PathBuf,
    layout: CasLayout,
}

impl CasDir {
    /// Opens or creates the fixed `<root>/{books,staging,covers}` hierarchy with the
    /// requested physical layout for `.book` containers.
    pub fn open_or_create(
        root_dir: impl AsRef<Path>,
        layout: CasLayout,
    ) -> Result<Self, ContainerIoError> {
        let root = root_dir.as_ref();
        let books_dir = root.join(CAS_BOOKS_SUBDIR);
        let staging_dir = root.join(CAS_STAGING_SUBDIR);
        let covers_dir = root.join(CAS_COVERS_SUBDIR);
        fs::create_dir_all(&books_dir).map_err(io_err("create_cas_books_dir"))?;
        fs::create_dir_all(&staging_dir).map_err(io_err("create_cas_staging_dir"))?;
        fs::create_dir_all(&covers_dir).map_err(io_err("create_cas_covers_dir"))?;
        sync_dir(root, "sync_cas_root")?;
        sync_dir(&books_dir, "sync_cas_books_dir")?;
        Ok(Self {
            books_dir,
            staging_dir,
            covers_dir,
            layout,
        })
    }

    /// Returns the `<root>/books` formal container directory path.
    pub fn books_dir(&self) -> &Path {
        &self.books_dir
    }

    /// Returns the `<root>/staging` temporary staging directory path.
    pub fn staging_dir(&self) -> &Path {
        &self.staging_dir
    }

    /// Returns the `<root>/covers` cover artifact directory path.
    pub fn covers_dir(&self) -> &Path {
        &self.covers_dir
    }

    /// Returns the physical layout of this CAS directory.
    pub const fn layout(&self) -> CasLayout {
        self.layout
    }

    /// Creates an anonymous temporary file inside `<root>/staging`.
    pub fn create_staging_tempfile(&self) -> Result<File, ContainerIoError> {
        tempfile::tempfile_in(&self.staging_dir).map_err(io_err("create_staging_file"))
    }

    /// Computes the target `.book` container path for `hash` under this layout.
    pub fn container_path(&self, hash: ContentHash) -> PathBuf {
        let filename = format!("{}.book", hash.to_hex());
        match self.layout {
            CasLayout::Flat => self.books_dir.join(filename),
            CasLayout::Sharded => self.books_dir.join(hash.shard_prefix()).join(filename),
        }
    }
}

/// Typestate marker for a staged `.book` container file prior to `fsync_data`.
#[derive(Debug)]
pub struct Unfsynced;

/// Typestate marker for a staged `.book` container file whose data has been `fsync`ed.
#[derive(Debug)]
pub struct DataFsynced;

/// Linear typestate handle enforcing the 4-step power-safe CAS write barrier (`Rule G-4(1)`).
#[derive(Debug)]
pub struct StagedCasFile<State> {
    temp_path: PathBuf,
    header: VerifiedContainerHeader,
    _state: PhantomData<State>,
}

/// Unforgeable proof token emitted only after completing the 4-step `fsync` promotion barrier.
///
/// Fields and construction are strictly private so callers can only obtain a token via
/// [`StagedCasFile::<DataFsynced>::promote_noreplace_and_sync_dir`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommittedCasToken {
    content_hash: ContentHash,
    book_type: BookType,
    payload_size: FileSize,
}

impl CommittedCasToken {
    /// Returns the committed header-bound `BLAKE3` content hash.
    pub const fn content_hash(&self) -> ContentHash {
        self.content_hash
    }

    /// Returns the committed book format discriminant.
    pub const fn book_type(&self) -> BookType {
        self.book_type
    }

    /// Returns the committed payload length in bytes.
    pub const fn payload_size(&self) -> FileSize {
        self.payload_size
    }
}

impl<State> StagedCasFile<State> {
    /// Returns the verified 42-byte header for the staged container.
    pub const fn header(&self) -> &VerifiedContainerHeader {
        &self.header
    }

    /// Returns the temporary staging file path.
    pub fn temp_path(&self) -> &Path {
        &self.temp_path
    }
}

impl StagedCasFile<Unfsynced> {
    /// Streams raw payload bytes into `<root>/staging`, computes the header-bound
    /// `BLAKE3` hash, and writes the 42-byte `.book` header.
    pub fn stage_from_payload(
        cas_dir: &CasDir,
        book_type: BookType,
        payload_size: FileSize,
        payload: &mut impl Read,
    ) -> Result<Self, ContainerIoError> {
        let mut named_tmp = create_staging_tempfile(cas_dir)?;
        named_tmp
            .as_file_mut()
            .write_all(&[0u8; BOOK_CONTAINER_HEADER_LEN])
            .map_err(io_err("write_placeholder_header"))?;

        let mut hasher = init_header_bound_hasher(book_type, payload_size);
        stream_payload_into_file(
            payload,
            named_tmp.as_file_mut(),
            &mut hasher,
            payload_size.as_u64(),
            "read_raw_payload",
        )?;

        let content_hash = ContentHash::from_bytes(*hasher.finalize().as_bytes());
        let header = VerifiedContainerHeader::new_verified(book_type, content_hash, payload_size);
        let file = named_tmp.as_file_mut();
        file.seek(SeekFrom::Start(0)).map_err(io_err("seek_staging_header"))?;
        file.write_all(&encode_container_header(&header))
            .map_err(io_err("write_staging_header"))?;
        persist_staged_file(named_tmp, header)
    }

    /// Verifies and writes an already-encapsulated 42-byte `.book` container stream into
    /// `<root>/staging` against `expected_hash`.
    pub fn stage_from_container_stream(
        cas_dir: &CasDir,
        expected_hash: ContentHash,
        stream: &mut impl Read,
    ) -> Result<Self, ContainerIoError> {
        let header_buf = read_header_bytes(stream, "read_container_stream_header")?;
        let [.., s0, s1, s2, s3, s4, s5, s6, s7] = header_buf;
        let declared_total_len =
            u64::from_be_bytes([s0, s1, s2, s3, s4, s5, s6, s7])
                .saturating_add(BOOK_CONTAINER_HEADER_LEN as u64);
        let header = parse_container_header(&header_buf, declared_total_len)?;
        if header.content_hash() != expected_hash {
            return Err(ContainerIoError::HashMismatch);
        }

        let mut named_tmp = create_staging_tempfile(cas_dir)?;
        named_tmp
            .as_file_mut()
            .write_all(&header_buf)
            .map_err(io_err("write_staging_header"))?;

        let mut hasher = init_header_bound_hasher(header.book_type(), header.payload_size());
        stream_payload_into_file(
            stream,
            named_tmp.as_file_mut(),
            &mut hasher,
            header.payload_size().as_u64(),
            "read_container_stream_payload",
        )?;
        if ContentHash::from_bytes(*hasher.finalize().as_bytes()) != expected_hash {
            return Err(ContainerIoError::HashMismatch);
        }
        persist_staged_file(named_tmp, header)
    }

    /// Step 1: flushes staged container data to stable storage (`file.sync_all()`).
    pub fn fsync_data(self) -> Result<StagedCasFile<DataFsynced>, ContainerIoError> {
        match open_for_fsync(&self.temp_path).and_then(|file| file.sync_all()) {
            Ok(()) => Ok(StagedCasFile {
                temp_path: self.temp_path,
                header: self.header,
                _state: PhantomData,
            }),
            Err(source) => {
                cleanup_staging_on_error(&self.temp_path);
                Err(io_err("fsync_data")(source))
            }
        }
    }
}

impl StagedCasFile<DataFsynced> {
    /// Steps 2–4: atomically promotes the staged file without overwriting existing entries,
    /// verifies and syncs the existing target on `AlreadyExists`, and `fsync`s the parent directory.
    pub fn promote_noreplace_and_sync_dir(
        self,
        cas_dir: &CasDir,
    ) -> Result<CommittedCasToken, ContainerIoError> {
        match promote_verified_inner(&self.temp_path, &self.header, cas_dir) {
            Ok(token) => {
                remove_staging_file_ignoring_missing(&self.temp_path)?;
                Ok(token)
            }
            Err(err) => {
                cleanup_staging_on_error(&self.temp_path);
                Err(err)
            }
        }
    }
}

/// Zero-I/O in-memory CAS registry insertion contract accepting only committed proof tokens.
pub trait CasRegistryInsert {
    /// Registers a container proven durable by [`CommittedCasToken`].
    fn register_committed(&self, token: &CommittedCasToken);
}

fn io_err(stage: &'static str) -> impl FnOnce(io::Error) -> ContainerIoError {
    move |source| ContainerIoError::Io { stage, source }
}

fn invalid_data(stage: &'static str, msg: &'static str) -> ContainerIoError {
    io_err(stage)(io::Error::new(ErrorKind::InvalidData, msg))
}

const fn length_mismatch(declared: u64, actual: u64) -> ContainerIoError {
    ContainerIoError::LengthMismatch { declared, actual }
}

const fn committed_token(header: &VerifiedContainerHeader) -> CommittedCasToken {
    CommittedCasToken {
        content_hash: header.content_hash(),
        book_type: header.book_type(),
        payload_size: header.payload_size(),
    }
}

fn create_staging_tempfile(cas_dir: &CasDir) -> Result<tempfile::NamedTempFile, ContainerIoError> {
    tempfile::Builder::new()
        .prefix(STAGING_FILE_PREFIX)
        .suffix(STAGING_FILE_SUFFIX)
        .tempfile_in(cas_dir.staging_dir())
        .map_err(io_err("create_staging_file"))
}

fn persist_staged_file(
    mut named_tmp: tempfile::NamedTempFile,
    header: VerifiedContainerHeader,
) -> Result<StagedCasFile<Unfsynced>, ContainerIoError> {
    named_tmp.as_file_mut().flush().map_err(io_err("flush_staging_file"))?;
    let (_file, temp_path) = named_tmp
        .keep()
        .map_err(|err| io_err("persist_staging_file")(err.error))?;
    Ok(StagedCasFile { temp_path, header, _state: PhantomData })
}

fn init_header_bound_hasher(book_type: BookType, payload_size: FileSize) -> blake3::Hasher {
    let mut hasher = blake3::Hasher::new();
    hasher.update(BOOK_CONTAINER_HASH_DOMAIN);
    hasher.update(&[BOOK_CONTAINER_VERSION_V1, book_type.to_container_byte()]);
    hasher.update(&payload_size.as_u64().to_be_bytes());
    hasher
}

fn read_header_bytes(
    reader: &mut impl Read,
    stage: &'static str,
) -> Result<[u8; BOOK_CONTAINER_HEADER_LEN], ContainerIoError> {
    let mut buf = [0u8; BOOK_CONTAINER_HEADER_LEN];
    let mut filled = 0usize;
    while filled < BOOK_CONTAINER_HEADER_LEN {
        let Some(dst) = buf.get_mut(filled..) else {
            return Err(invalid_data(stage, "header buffer offset exceeded header length"));
        };
        match reader.read(dst) {
            Ok(0) => {
                return Err(ContainerIoError::HeaderTruncated {
                    expected: BOOK_CONTAINER_HEADER_LEN,
                    actual: filled,
                });
            }
            Ok(n) if n <= dst.len() => {
                filled = filled
                    .checked_add(n)
                    .ok_or_else(|| invalid_data(stage, "header byte counter overflow"))?;
            }
            Ok(_) => return Err(invalid_data(stage, "reader returned byte count exceeding buffer")),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(source) => return Err(io_err(stage)(source)),
        }
    }
    Ok(buf)
}

fn stream_payload_into_file(
    reader: &mut impl Read,
    dest: &mut File,
    hasher: &mut blake3::Hasher,
    declared: u64,
    read_stage: &'static str,
) -> Result<(), ContainerIoError> {
    let mut buf = [0u8; STREAM_COPY_CHUNK_LEN];
    let mut total_read = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(source) => return Err(io_err(read_stage)(source)),
        };
        let Some(chunk) = buf.get(..n) else {
            return Err(invalid_data(read_stage, "reader returned byte count exceeding buffer"));
        };
        let n_u64 = u64::try_from(n).map_err(|_| length_mismatch(declared, u64::MAX))?;
        total_read = total_read.checked_add(n_u64).ok_or_else(|| length_mismatch(declared, u64::MAX))?;
        if total_read > declared {
            return Err(length_mismatch(declared, total_read));
        }
        hasher.update(chunk);
        dest.write_all(chunk).map_err(io_err("write_staging_payload"))?;
    }
    if total_read != declared {
        return Err(length_mismatch(declared, total_read));
    }
    Ok(())
}

fn promote_verified_inner(
    temp_path: &Path,
    header: &VerifiedContainerHeader,
    cas_dir: &CasDir,
) -> Result<CommittedCasToken, ContainerIoError> {
    let target_path = cas_dir.container_path(header.content_hash());
    let Some(target_parent) = target_path.parent() else {
        return Err(io_err("resolve_target_parent")(io::Error::new(
            ErrorKind::InvalidInput,
            "CAS path has no parent directory",
        )));
    };
    ensure_target_parent(cas_dir, target_parent)?;

    let staged_tmp = tempfile::TempPath::try_from_path(temp_path)
        .map_err(io_err("prepare_promote_temp_path"))?;
    match staged_tmp.persist_noclobber(&target_path) {
        Ok(()) => {
            sync_dir(target_parent, "sync_target_dir")?;
            Ok(committed_token(header))
        }
        Err(err) if err.error.kind() == ErrorKind::AlreadyExists => {
            drop(err);
            verify_and_sync_existing_target(&target_path, target_parent, header)
        }
        Err(err) => Err(io_err("promote_noclobber")(err.error)),
    }
}

fn verify_and_sync_existing_target(
    target_path: &Path,
    target_parent: &Path,
    expected_header: &VerifiedContainerHeader,
) -> Result<CommittedCasToken, ContainerIoError> {
    let mut existing = open_for_fsync(target_path).map_err(io_err("open_existing_target"))?;
    existing.sync_all().map_err(io_err("fsync_existing_target"))?;
    let existing_len = existing.metadata().map_err(io_err("stat_existing_target"))?.len();
    let hdr_buf = read_header_bytes(&mut existing, "read_existing_target_header")?;
    let existing_header = parse_container_header(&hdr_buf, existing_len)?;
    if existing_header != *expected_header {
        return Err(ContainerIoError::HashMismatch);
    }
    sync_dir(target_parent, "sync_target_dir")?;
    Ok(committed_token(expected_header))
}

fn ensure_target_parent(cas_dir: &CasDir, target_parent: &Path) -> Result<(), ContainerIoError> {
    match cas_dir.layout() {
        CasLayout::Sharded => match fs::create_dir(target_parent) {
            Ok(()) => sync_dir(cas_dir.books_dir(), "sync_cas_books_dir"),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(source) => Err(io_err("create_shard_dir")(source)),
        },
        CasLayout::Flat => Ok(()),
    }
}

#[cfg(windows)]
fn open_for_fsync(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new().read(true).write(true).open(path)
}
#[cfg(not(windows))]
fn open_for_fsync(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(unix)]
fn sync_dir(dir: &Path, stage: &'static str) -> Result<(), ContainerIoError> {
    File::open(dir).and_then(|f| f.sync_all()).map_err(io_err(stage))
}
#[cfg(not(unix))]
fn sync_dir(_dir: &Path, _stage: &'static str) -> Result<(), ContainerIoError> {
    Ok(())
}

fn remove_staging_file_ignoring_missing(path: &Path) -> Result<(), ContainerIoError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_err("cleanup_staging_temp")(source)),
    }
}

fn cleanup_staging_on_error(path: &Path) {
    if let Err(_cleanup_err) = fs::remove_file(path) {
        // Best-effort staging cleanup while preserving the primary error.
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use tempfile::TempDir;

    use super::*;
    use crate::ContainerPayloadReader;

    #[test]
    fn promote_moves_staging_file_into_cas_dir() {
        let tmp = TempDir::new().unwrap();
        let cas_dir = CasDir::open_or_create(tmp.path(), CasLayout::Flat).unwrap();
        let payload = b"android-noclobber-epub-payload";
        let size = FileSize::try_new(payload.len() as u64).unwrap();

        let staged =
            StagedCasFile::stage_from_payload(&cas_dir, BookType::Epub, size, &mut Cursor::new(payload))
                .unwrap();
        let temp_path = staged.temp_path().to_path_buf();
        assert!(temp_path.exists());

        let token = staged.fsync_data().unwrap().promote_noreplace_and_sync_dir(&cas_dir).unwrap();
        assert!(!temp_path.exists(), "staging temp file should be moved out after promotion");

        let target_path = cas_dir.container_path(token.content_hash());
        assert!(target_path.exists());

        let (header, mut reader) = ContainerPayloadReader::open(&target_path).unwrap();
        assert_eq!(header.content_hash(), token.content_hash());
        let mut read_back = Vec::new();
        reader.read_to_end(&mut read_back).unwrap();
        assert_eq!(read_back, payload);
    }

    #[test]
    fn promote_existing_valid_target_preserves_target_and_cleans_staging() {
        let tmp = TempDir::new().unwrap();
        let cas_dir = CasDir::open_or_create(tmp.path(), CasLayout::Flat).unwrap();
        let payload = b"dedup-existing-book-payload";
        let size = FileSize::try_new(payload.len() as u64).unwrap();

        let token1 = StagedCasFile::stage_from_payload(
            &cas_dir,
            BookType::Epub,
            size,
            &mut Cursor::new(payload),
        )
        .unwrap()
        .fsync_data()
        .unwrap()
        .promote_noreplace_and_sync_dir(&cas_dir)
        .unwrap();

        let target_path = cas_dir.container_path(token1.content_hash());
        let original_bytes = fs::read(&target_path).unwrap();

        let staged2 = StagedCasFile::stage_from_payload(
            &cas_dir,
            BookType::Epub,
            size,
            &mut Cursor::new(payload),
        )
        .unwrap();
        let temp_path2 = staged2.temp_path().to_path_buf();
        assert!(temp_path2.exists());

        let token2 = staged2
            .fsync_data()
            .unwrap()
            .promote_noreplace_and_sync_dir(&cas_dir)
            .unwrap();
        assert_eq!(token2, token1);
        assert!(!temp_path2.exists(), "duplicate staging temp file must be removed");
        assert_eq!(fs::read(&target_path).unwrap(), original_bytes);
    }

    #[test]
    fn promote_existing_corrupt_target_preserves_target_and_cleans_staging() {
        let tmp = TempDir::new().unwrap();
        let cas_dir = CasDir::open_or_create(tmp.path(), CasLayout::Flat).unwrap();
        let payload = b"corrupt-target-check-payload";
        let size = FileSize::try_new(payload.len() as u64).unwrap();

        let staged1 = StagedCasFile::stage_from_payload(
            &cas_dir,
            BookType::Pdf,
            size,
            &mut Cursor::new(payload),
        )
        .unwrap();
        let expected_hash = staged1.header().content_hash();
        let target_path = cas_dir.container_path(expected_hash);
        drop(staged1);

        let mut forged = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
        forged.push(BOOK_CONTAINER_VERSION_V1);
        forged.push(BookType::Pdf.to_container_byte());
        forged.extend_from_slice(&[0xAAu8; 32]);
        forged.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        forged.extend_from_slice(payload);
        fs::write(&target_path, &forged).unwrap();

        let staged2 = StagedCasFile::stage_from_payload(
            &cas_dir,
            BookType::Pdf,
            size,
            &mut Cursor::new(payload),
        )
        .unwrap();
        let temp_path2 = staged2.temp_path().to_path_buf();
        assert!(temp_path2.exists());

        let err = staged2
            .fsync_data()
            .unwrap()
            .promote_noreplace_and_sync_dir(&cas_dir)
            .unwrap_err();
        assert!(matches!(err, ContainerIoError::HashMismatch), "got {err:?}");
        assert!(!temp_path2.exists(), "staging temp file must be cleaned up on conflict error");
        assert_eq!(fs::read(&target_path).unwrap(), forged);
    }
}
