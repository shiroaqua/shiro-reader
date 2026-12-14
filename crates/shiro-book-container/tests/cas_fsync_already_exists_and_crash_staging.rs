#![cfg(test)]

use std::{
    fs::{self, File},
    io::{Cursor, Read},
};
use shiro_book_container::{
    BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, CasDir, CasLayout, ContainerIoError,
    ContainerPayloadReader, StagedCasFile,
};
use shiro_domain::{BookType, ContentHash, FileSize};
use tempfile::TempDir;

fn stage_and_promote(
    cas_dir: &CasDir,
    staging_dir: &std::path::Path,
    bt: BookType,
    payload: &[u8],
) -> Result<shiro_book_container::CommittedCasToken, ContainerIoError> {
    let size = FileSize::try_new(payload.len() as u64).unwrap();
    let mut cursor = Cursor::new(payload);
    let staged = StagedCasFile::stage_from_payload(staging_dir, bt, size, &mut cursor)?;
    let synced = staged.fsync_data()?;
    synced.promote_noreplace_and_sync_dir(cas_dir)
}

#[test]
fn fsync_four_step_non_overwrite_and_idempotent_already_exists_both_layouts() {
    for layout in [CasLayout::Flat, CasLayout::Sharded] {
        let tmp = TempDir::new().unwrap();
        let cas_dir = CasDir::open_or_create(tmp.path().join("cas"), layout).unwrap();
        let staging = tmp.path().join("staging");
        fs::create_dir_all(&staging).unwrap();
        let payload = b"PK\x03\x04shiro-rule-g4-epub-payload-bytes";

        let tok1 = stage_and_promote(&cas_dir, &staging, BookType::Epub, payload).unwrap();
        let formal_path = cas_dir.container_path(tok1.content_hash());
        let expected_path = match layout {
            CasLayout::Flat => cas_dir.root().join(format!("{}.book", tok1.content_hash().to_hex())),
            CasLayout::Sharded => cas_dir
                .root()
                .join(tok1.content_hash().shard_prefix())
                .join(format!("{}.book", tok1.content_hash().to_hex())),
        };
        assert_eq!(formal_path, expected_path);
        assert!(formal_path.exists());
        assert_eq!(
            fs::metadata(&formal_path).unwrap().len(),
            payload.len() as u64 + BOOK_CONTAINER_HEADER_LEN as u64
        );
        #[cfg(unix)]
        let ino_before = {
            use std::os::unix::fs::MetadataExt as _;
            fs::metadata(&formal_path).unwrap().ino()
        };

        let (hdr, mut reader) = ContainerPayloadReader::open(&formal_path).unwrap();
        assert_eq!(hdr.content_hash(), tok1.content_hash());
        assert_eq!(hdr.book_type(), BookType::Epub);
        let mut extracted = Vec::new();
        reader.read_to_end(&mut extracted).unwrap();
        assert_eq!(extracted, payload);

        // Rule G-4(1): Second promote hitting AlreadyExists MUST verify 42B header + total len,
        // fsync existing target & parent dir, clean temp file, preserve inode, and return identical token.
        let tok2 = stage_and_promote(&cas_dir, &staging, BookType::Epub, payload).unwrap();
        assert_eq!(tok2, tok1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            assert_eq!(fs::metadata(&formal_path).unwrap().ino(), ino_before);
        }
        assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
    }
}

#[test]
fn already_exists_with_corrupt_header_or_truncated_len_hard_blocks_without_overwrite() {
    let tmp = TempDir::new().unwrap();
    let cas_dir = CasDir::open_or_create(tmp.path().join("cas"), CasLayout::Sharded).unwrap();
    let staging = tmp.path().join("staging");
    fs::create_dir_all(&staging).unwrap();
    let payload = b"%PDF-1.4 shiro-corrupt-existing-guard";

    // Discover canonical hash & formal path via a clean staging pass in a separate temp dir.
    let probe_dir = TempDir::new().unwrap();
    let probe_cas = CasDir::open_or_create(probe_dir.path().join("cas"), CasLayout::Sharded).unwrap();
    let expected = stage_and_promote(&probe_cas, &staging, BookType::Pdf, payload).unwrap();
    let target_path = cas_dir.container_path(expected.content_hash());
    fs::create_dir_all(target_path.parent().unwrap()).unwrap();

    // Case 1a: Pre-existing file with VALID 42B header (Version=0x01, Pdf, expected hash, declared len)
    // but truncated payload (-1B) MUST fail specifically with LengthMismatch and NOT be overwritten.
    let mut truncated_bytes = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len() - 1);
    truncated_bytes.push(BOOK_CONTAINER_VERSION_V1);
    truncated_bytes.push(BookType::Pdf.to_container_byte());
    truncated_bytes.extend_from_slice(expected.content_hash().as_bytes());
    truncated_bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    truncated_bytes.extend_from_slice(&payload[..payload.len() - 1]);
    fs::write(&target_path, &truncated_bytes).unwrap();
    let err_trunc = stage_and_promote(&cas_dir, &staging, BookType::Pdf, payload).unwrap_err();
    assert!(matches!(err_trunc, ContainerIoError::LengthMismatch { .. }), "got {err_trunc:?}");
    assert_eq!(fs::read(&target_path).unwrap(), truncated_bytes);

    // Case 1b: Pre-existing file with VALID 42B header but bloated payload (+1 dirty trailing byte)
    // MUST also fail specifically with LengthMismatch and NOT be overwritten.
    let mut bloated_bytes = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len() + 1);
    bloated_bytes.push(BOOK_CONTAINER_VERSION_V1);
    bloated_bytes.push(BookType::Pdf.to_container_byte());
    bloated_bytes.extend_from_slice(expected.content_hash().as_bytes());
    bloated_bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    bloated_bytes.extend_from_slice(payload);
    bloated_bytes.push(0x99);
    fs::write(&target_path, &bloated_bytes).unwrap();
    let err_bloat = stage_and_promote(&cas_dir, &staging, BookType::Pdf, payload).unwrap_err();
    assert!(matches!(err_bloat, ContainerIoError::LengthMismatch { .. }), "got {err_bloat:?}");
    assert_eq!(fs::read(&target_path).unwrap(), bloated_bytes);

    // Case 2: Pre-existing same-length file with wrong BookType in 42B header MUST fail hard.
    let mut bad_bytes = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
    bad_bytes.push(BOOK_CONTAINER_VERSION_V1);
    bad_bytes.push(BookType::Epub.to_container_byte());
    bad_bytes.extend_from_slice(expected.content_hash().as_bytes());
    bad_bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    bad_bytes.extend_from_slice(payload);
    fs::write(&target_path, &bad_bytes).unwrap();
    let err2 = stage_and_promote(&cas_dir, &staging, BookType::Pdf, payload).unwrap_err();
    assert!(matches!(err2, ContainerIoError::HashMismatch), "got {err2:?}");
    assert_eq!(fs::read(&target_path).unwrap(), bad_bytes);

    // Case 3: Pre-existing same-length file with Version=0x01 and matching BookType::Pdf
    // but forged 32B ContentHash in header [2..34] MUST fail with HashMismatch without overwrite.
    let mut forged_hash_bytes = *expected.content_hash().as_bytes();
    forged_hash_bytes[0] ^= 0xFF;
    let mut forged_file = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
    forged_file.push(BOOK_CONTAINER_VERSION_V1);
    forged_file.push(BookType::Pdf.to_container_byte());
    forged_file.extend_from_slice(&forged_hash_bytes);
    forged_file.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    forged_file.extend_from_slice(payload);
    fs::write(&target_path, &forged_file).unwrap();
    let err3 = stage_and_promote(&cas_dir, &staging, BookType::Pdf, payload).unwrap_err();
    assert!(matches!(err3, ContainerIoError::HashMismatch), "got {err3:?}");
    assert_eq!(fs::read(&target_path).unwrap(), forged_file);

    // Case 4: Pre-existing < 42B truncated residual files (0B and 20B) MUST fail with HeaderTruncated
    // without overwriting the existing target file.
    for short_bytes in [Vec::new(), vec![BOOK_CONTAINER_VERSION_V1; 20]] {
        let expected_actual = short_bytes.len();
        fs::write(&target_path, &short_bytes).unwrap();
        let err_short = stage_and_promote(&cas_dir, &staging, BookType::Pdf, payload).unwrap_err();
        assert!(
            matches!(
                err_short,
                ContainerIoError::HeaderTruncated {
                    expected: BOOK_CONTAINER_HEADER_LEN,
                    actual,
                } if actual == expected_actual
            ),
            "expected HeaderTruncated(42, {expected_actual}), got {err_short:?}"
        );
        assert_eq!(fs::read(&target_path).unwrap(), short_bytes);
    }

    // Case 5: Same-length file with invalid Version byte (0x02 != 0x01) while [1..42] and payload match
    // MUST fail specifically with UnsupportedVersion { found: 0x02 } without overwrite.
    let mut bad_ver = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
    bad_ver.push(0x02);
    bad_ver.push(BookType::Pdf.to_container_byte());
    bad_ver.extend_from_slice(expected.content_hash().as_bytes());
    bad_ver.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    bad_ver.extend_from_slice(payload);
    fs::write(&target_path, &bad_ver).unwrap();
    let err_ver = stage_and_promote(&cas_dir, &staging, BookType::Pdf, payload).unwrap_err();
    assert!(
        matches!(err_ver, ContainerIoError::UnsupportedVersion { found: 0x02 }),
        "got {err_ver:?}"
    );
    assert_eq!(fs::read(&target_path).unwrap(), bad_ver);

    // Case 6: Same-length file with invalid BookType byte (0x02 not in {0, 1})
    // MUST fail specifically with UnsupportedBookType { found: 0x02 } without overwrite.
    let mut bad_bt = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
    bad_bt.push(BOOK_CONTAINER_VERSION_V1);
    bad_bt.push(0x02);
    bad_bt.extend_from_slice(expected.content_hash().as_bytes());
    bad_bt.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    bad_bt.extend_from_slice(payload);
    fs::write(&target_path, &bad_bt).unwrap();
    let err_bt = stage_and_promote(&cas_dir, &staging, BookType::Pdf, payload).unwrap_err();
    assert!(
        matches!(err_bt, ContainerIoError::UnsupportedBookType { found: 0x02 }),
        "got {err_bt:?}"
    );
    assert_eq!(fs::read(&target_path).unwrap(), bad_bt);
}

#[test]
fn unpromoted_crash_staging_never_leaks_into_formal_pool() {
    let tmp = TempDir::new().unwrap();
    let cas_dir = CasDir::open_or_create(tmp.path().join("cas"), CasLayout::Flat).unwrap();
    let staging = tmp.path().join("staging");
    fs::create_dir_all(&staging).unwrap();
    let payload = b"unfinished-crash-book-payload";
    let size = FileSize::try_new(payload.len() as u64).unwrap();

    let mut cur = Cursor::new(payload);
    let staged = StagedCasFile::stage_from_payload(&staging, BookType::Epub, size, &mut cur).unwrap();
    let staged_hash = staged.header().content_hash();
    let staged_temp = staged.temp_path().to_path_buf();
    assert!(staged_temp.exists());
    assert!(!cas_dir.container_path(staged_hash).exists());

    // Simulate process crash before fsync/promote by dropping Unfsynced handle.
    drop(staged);
    assert!(!cas_dir.container_path(staged_hash).exists());

    // Corrupted container stream with wrong expected hash is rejected during staging before promote.
    let wrong_hash = ContentHash::from_bytes([0x5Au8; 32]);
    let mut bad_container = Vec::with_capacity(BOOK_CONTAINER_HEADER_LEN + payload.len());
    bad_container.push(BOOK_CONTAINER_VERSION_V1);
    bad_container.push(BookType::Epub.to_container_byte());
    bad_container.extend_from_slice(wrong_hash.as_bytes());
    bad_container.extend_from_slice(&size.as_u64().to_be_bytes());
    bad_container.extend_from_slice(payload);
    let mut bad_cur = Cursor::new(bad_container);
    let err = StagedCasFile::stage_from_container_stream(&staging, wrong_hash, &mut bad_cur).unwrap_err();
    assert!(matches!(err, ContainerIoError::HashMismatch));
    assert!(File::open(cas_dir.container_path(wrong_hash)).is_err());
}
