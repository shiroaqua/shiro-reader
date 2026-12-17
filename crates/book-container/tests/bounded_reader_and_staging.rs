use std::{
    fmt::Write as _,
    fs::{File, OpenOptions},
    io::{self, Cursor, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

use proptest::prelude::*;
use book_container::{
    BOOK_CONTAINER_VERSION_V1, BOOK_TYPE_EPUB, BOOK_TYPE_PDF, CasDir, CasLayout,
    CasRegistryInsert, CommittedCasToken, ContainerIoError, ContainerPayloadReader, StagedCasFile,
    Unfsynced, compute_header_bound_hash,
};
use domain::{BookType, ContentHash, FileSize};
use tempfile::TempDir;

fn write_valid_container_file(dir: &TempDir, name: &str, bt: BookType, payload: &[u8]) -> Result<(PathBuf, ContentHash), String> {
    let size = FileSize::try_new(payload.len() as u64).map_err(|e| format!("{e:?}"))?;
    let hash = compute_header_bound_hash(bt, size, &mut Cursor::new(payload)).map_err(|e| format!("{e:?}"))?;
    let mut hdr = [0u8; 42];
    hdr[0] = BOOK_CONTAINER_VERSION_V1;
    hdr[1] = match bt { BookType::Pdf => BOOK_TYPE_PDF, BookType::Epub => BOOK_TYPE_EPUB };
    hdr[2..34].copy_from_slice(hash.as_bytes());
    hdr[34..42].copy_from_slice(&size.as_u64().to_be_bytes());
    let path = dir.path().join(name);
    let mut f = File::create(&path).map_err(|e| e.to_string())?;
    f.write_all(&hdr).map_err(|e| e.to_string())?;
    f.write_all(payload).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    Ok((path, hash))
}

fn content_hash_hex(hash: ContentHash) -> String {
    let mut out = String::with_capacity(64);
    for byte in hash.as_bytes() {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[test]
fn bounded_reader_aligns_at_42_clamps_trailing_dirty_bytes_and_guards_negative_seek() {
    let dir = TempDir::new().unwrap();
    let payload = b"PAYLOAD_START_0123456789_PAYLOAD_END";
    let payload_len = payload.len() as u64;
    let (path, _hash) = write_valid_container_file(&dir, "sample.book", BookType::Pdf, payload).unwrap();

    let (hdr, mut reader) = ContainerPayloadReader::open(&path).unwrap();
    assert_eq!(hdr.payload_size().as_u64(), payload_len);
    assert_eq!(reader.payload_size().as_u64(), payload_len);
    assert_eq!(reader.position(), 0);

    let mut head = [0u8; 4];
    reader.read_exact_at(0, &mut head).unwrap();
    assert_eq!(&head, &payload[..4]);

    let mut appender = OpenOptions::new().append(true).open(&path).unwrap();
    appender.write_all(b"TRAILING_DIRTY_BYTES_MUST_NEVER_LEAK").unwrap();
    appender.sync_all().unwrap();

    assert_eq!(reader.seek(SeekFrom::End(0)).unwrap(), payload_len);
    assert_eq!(reader.read(&mut [0u8; 8]).unwrap(), 0);

    assert_eq!(reader.seek(SeekFrom::Start(0)).unwrap(), 0);
    let mut all = Vec::new();
    reader.read_to_end(&mut all).unwrap();
    assert_eq!(all.as_slice(), payload);

    let mut tail = [0u8; 4];
    reader.read_exact_at(payload_len - 4, &mut tail).unwrap();
    assert_eq!(&tail, &payload[payload.len() - 4..]);

    for (off, len) in [
        (payload_len - 2, 4usize),
        (payload_len, 1usize),
        (u64::MAX, 1usize),
        (u64::MAX - 2, 4usize),
        (u64::MAX - 41, 4usize),
    ] {
        let prev = reader.position();
        let mut oob = vec![0u8; len];
        assert!(matches!(reader.read_exact_at(off, &mut oob), Err(ContainerIoError::OutOfBoundsSeek)));
        assert_eq!(reader.position(), prev, "failed read_exact_at({off}, {len}) must keep cursor intact");
    }
    assert!(matches!(ContainerPayloadReader::open(&path), Err(ContainerIoError::LengthMismatch { .. })));
    assert!(matches!(
        ContainerPayloadReader::from_file(File::open(&path).unwrap()),
        Err(ContainerIoError::LengthMismatch { .. })
    ));

    // Reject < 42B truncated file, raw headerless %PDF-1.7 / PK\x03\x04 files, and invalid BookType=2.
    let short_path = dir.path().join("short_20b.book");
    std::fs::write(&short_path, [0x01u8; 20]).unwrap();
    assert!(matches!(
        ContainerPayloadReader::open(&short_path),
        Err(ContainerIoError::HeaderTruncated { expected: 42, actual: 20 })
    ));
    assert!(matches!(
        ContainerPayloadReader::from_file(File::open(&short_path).unwrap()),
        Err(ContainerIoError::HeaderTruncated { expected: 42, actual: 20 })
    ));

    let raw_pdf_path = dir.path().join("raw.pdf");
    let mut raw_pdf = b"%PDF-1.7 raw headerless document ".to_vec();
    raw_pdf.resize(80, b'0');
    std::fs::write(&raw_pdf_path, &raw_pdf).unwrap();
    assert!(matches!(
        ContainerPayloadReader::open(&raw_pdf_path),
        Err(ContainerIoError::UnsupportedVersion { found: b'%' })
    ));
    assert!(matches!(
        ContainerPayloadReader::from_file(File::open(&raw_pdf_path).unwrap()),
        Err(ContainerIoError::UnsupportedVersion { found: b'%' })
    ));

    let raw_zip_path = dir.path().join("raw.epub");
    let mut raw_zip = b"PK\x03\x04raw headerless zip payload ".to_vec();
    raw_zip.resize(80, b'Z');
    std::fs::write(&raw_zip_path, &raw_zip).unwrap();
    assert!(matches!(
        ContainerPayloadReader::open(&raw_zip_path),
        Err(ContainerIoError::UnsupportedVersion { found: b'P' })
    ));

    let bad_bt_path = dir.path().join("bad_bt.book");
    let mut bad_bt_bytes = vec![0u8; 42];
    bad_bt_bytes[0] = BOOK_CONTAINER_VERSION_V1;
    bad_bt_bytes[1] = 2;
    std::fs::write(&bad_bt_path, &bad_bt_bytes).unwrap();
    assert!(matches!(
        ContainerPayloadReader::open(&bad_bt_path),
        Err(ContainerIoError::UnsupportedBookType { found: 2 })
    ));
    assert!(matches!(
        ContainerPayloadReader::from_file(File::open(&bad_bt_path).unwrap()),
        Err(ContainerIoError::UnsupportedBookType { found: 2 })
    ));

    // Valid 0-byte payload container (exact 42B on disk) MUST open and bound cleanly.
    let (zero_path, _) = write_valid_container_file(&dir, "empty_payload.book", BookType::Pdf, b"").unwrap();
    let (zh1, mut zr1) = ContainerPayloadReader::open(&zero_path).unwrap();
    let (zh2, mut zr2) = ContainerPayloadReader::from_file(File::open(&zero_path).unwrap()).unwrap();
    assert_eq!(zh1.payload_size().as_u64(), 0);
    assert_eq!(zh2.payload_size().as_u64(), 0);
    assert_eq!(zr1.position(), 0);
    assert_eq!(zr1.read(&mut [0u8; 8]).unwrap(), 0);
    assert_eq!(zr1.seek(SeekFrom::Start(0)).unwrap(), 0);
    assert_eq!(zr1.seek(SeekFrom::End(0)).unwrap(), 0);
    assert_eq!(zr1.seek(SeekFrom::Current(-1)).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    zr1.read_exact_at(0, &mut []).unwrap();
    assert!(matches!(zr1.read_exact_at(0, &mut [0u8; 1]), Err(ContainerIoError::OutOfBoundsSeek)));
    assert!(matches!(zr2.read_exact_at(u64::MAX, &mut [0u8; 1]), Err(ContainerIoError::OutOfBoundsSeek)));

    let (clean_path, _) = write_valid_container_file(&dir, "clean.book", BookType::Epub, payload).unwrap();
    let (h2, mut r2) = ContainerPayloadReader::from_file(File::open(&clean_path).unwrap()).unwrap();
    assert_eq!(h2.payload_size().as_u64(), payload_len);
    assert_eq!(r2.payload_size().as_u64(), payload_len);
    assert_eq!(r2.position(), 0);

    for bad in [SeekFrom::Current(-1), SeekFrom::Current(i64::MIN)] {
        assert_eq!(r2.seek(bad).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(r2.position(), 0);
    }

    assert_eq!(r2.seek(SeekFrom::Start(0)).unwrap(), 0);
    let mut from_file_all = Vec::new();
    r2.read_to_end(&mut from_file_all).unwrap();
    assert_eq!(from_file_all.as_slice(), payload);

    assert_eq!(r2.seek(SeekFrom::Start(5)).unwrap(), 5);
    for bad in [
        SeekFrom::Current(-6),
        SeekFrom::Current(i64::MIN),
        SeekFrom::End(-(payload.len() as i64) - 1),
        SeekFrom::End(i64::MIN),
    ] {
        assert_eq!(r2.seek(bad).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(r2.position(), 5);
    }

    let mut next_four = [0u8; 4];
    r2.read_exact(&mut next_four).unwrap();
    assert_eq!(&next_four, &payload[5..9]);
    assert_eq!(r2.position(), 9);

    // Out-of-bounds positive seeks MUST clamp strictly to EOF (`payload_len`) or reject with InvalidInput;
    // never silently stay at the prior cursor, wrap into [0..42), or re-read payload bytes.
    for extreme in [
        SeekFrom::Start(payload_len + 1),
        SeekFrom::End(1),
        SeekFrom::Current(payload_len as i64),
        SeekFrom::Start(u64::MAX),
        SeekFrom::Start(u64::MAX - 10),
        SeekFrom::Current(i64::MAX),
        SeekFrom::End(i64::MAX),
    ] {
        r2.seek(SeekFrom::Start(5)).unwrap();
        match r2.seek(extreme) {
            Ok(pos) => {
                assert_eq!(pos, payload_len, "out-of-bounds positive seek {extreme:?} must clamp to EOF {payload_len}, got {pos}");
                assert_eq!(r2.position(), payload_len);
                let mut probe = Vec::new();
                r2.read_to_end(&mut probe).unwrap();
                assert!(probe.is_empty(), "reading at EOF after clamped seek {extreme:?} must yield 0 bytes");
            }
            Err(err) => {
                assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
                assert_eq!(r2.position(), 5);
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Op { Start(u64), Current(i64), End(i64), Read(usize), ReadExactAt(u64, usize) }

fn op_strategy() -> impl Strategy<Value = Op> {
    prop_oneof![
        prop_oneof![5 => 0u64..320, 1 => Just(u64::MAX), 1 => Just(u64::MAX - 10)].prop_map(Op::Start),
        prop_oneof![5 => -128i64..128, 1 => Just(i64::MIN), 1 => Just(i64::MAX)].prop_map(Op::Current),
        prop_oneof![5 => -128i64..64, 1 => Just(i64::MIN), 1 => Just(i64::MAX)].prop_map(Op::End),
        (1usize..64).prop_map(Op::Read),
        (
            prop_oneof![5 => 0u64..300, 1 => Just(u64::MAX), 1 => Just(u64::MAX - 2), 1 => Just(u64::MAX - 41)],
            1usize..32,
        )
            .prop_map(|(off, len)| Op::ReadExactAt(off, len)),
    ]
}

fn check_seek(
    reader: &mut ContainerPayloadReader<File>,
    model: &mut Cursor<&[u8]>,
    len: u64,
    from: SeekFrom,
    expected: Option<u64>,
) -> Result<(), TestCaseError> {
    let cur = reader.position();
    let res = reader.seek(from);
    match expected {
        None => match res {
            Err(err) => {
                prop_assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
                prop_assert_eq!(reader.position(), cur);
            }
            Ok(pos) => return Err(TestCaseError::fail(format!("expected InvalidInput, got Ok({pos})"))),
        },
        Some(target) if target <= len => {
            let pos = res.map_err(|e| TestCaseError::fail(format!("seek failed: {e}")))?;
            prop_assert_eq!(pos, target);
            prop_assert_eq!(reader.position(), target);
            model.seek(SeekFrom::Start(target)).map_err(|e| TestCaseError::fail(e.to_string()))?;
        }
        Some(_) => match res {
            Ok(pos) => {
                prop_assert_eq!(pos, len);
                prop_assert_eq!(reader.position(), len);
                model.seek(SeekFrom::Start(len)).map_err(|e| TestCaseError::fail(e.to_string()))?;
            }
            Err(err) => {
                prop_assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
                prop_assert_eq!(reader.position(), cur);
            }
        },
    }
    Ok(())
}

proptest! {
    #[test]
    fn prop_random_seek_and_segmented_read_matches_bounded_payload_cursor(
        payload in prop::collection::vec(any::<u8>(), 0..=256),
        ops in prop::collection::vec(op_strategy(), 1..=40),
    ) {
        let dir = TempDir::new().unwrap();
        let (path, _) = write_valid_container_file(&dir, "fuzz.book", BookType::Epub, &payload).unwrap();
        let (_hdr, mut reader) = ContainerPayloadReader::open(&path).unwrap();
        let mut appender = OpenOptions::new().append(true).open(&path).unwrap();
        appender.write_all(b"PROPTEST_DIRTY_TAIL").unwrap();

        let len_u64 = payload.len() as u64;
        let mut model = Cursor::new(payload.as_slice());

        for op in ops {
            match op {
                Op::Start(p) => check_seek(&mut reader, &mut model, len_u64, SeekFrom::Start(p), Some(p))?,
                Op::Current(d) => {
                    let expected = reader.position().checked_add_signed(d);
                    check_seek(&mut reader, &mut model, len_u64, SeekFrom::Current(d), expected)?;
                }
                Op::End(d) => {
                    let expected = len_u64.checked_add_signed(d);
                    check_seek(&mut reader, &mut model, len_u64, SeekFrom::End(d), expected)?;
                }
                Op::Read(n) => {
                    let (mut got_buf, mut exp_buf) = (vec![0u8; n], vec![0u8; n]);
                    let (got_n, exp_n) = (reader.read(&mut got_buf).unwrap(), model.read(&mut exp_buf).unwrap());
                    prop_assert_eq!(got_n, exp_n);
                    prop_assert_eq!(&got_buf[..got_n], &exp_buf[..exp_n]);
                    prop_assert_eq!(reader.position(), model.position());
                }
                Op::ReadExactAt(off, len) => {
                    let prev = reader.position();
                    let mut buf = vec![0u8; len];
                    if off.checked_add(len as u64).is_some_and(|end| end <= len_u64) {
                        reader.read_exact_at(off, &mut buf).unwrap();
                        let start = off as usize;
                        prop_assert_eq!(buf.as_slice(), &payload[start..start + len]);
                        let pos = reader.position();
                        prop_assert!(pos == prev || pos == off + len as u64);
                        model.seek(SeekFrom::Start(pos)).unwrap();
                    } else {
                        prop_assert!(matches!(reader.read_exact_at(off, &mut buf), Err(ContainerIoError::OutOfBoundsSeek)));
                        prop_assert_eq!(reader.position(), prev);
                    }
                }
            }
        }
    }
}

struct MockRegistry(Mutex<Vec<CommittedCasToken>>);
impl CasRegistryInsert for MockRegistry {
    fn register_committed(&self, token: &CommittedCasToken) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(*token);
    }
}

#[test]
fn cas_staging_typestate_intercepts_hash_mismatch_and_promotes_flat_and_sharded() {
    let dir = TempDir::new().unwrap();
    let payload = b"cas-staging-verified-epub-payload";
    let size = FileSize::try_new(payload.len() as u64).unwrap();

    for (sub, layout) in [("flat", CasLayout::Flat), ("sharded", CasLayout::Sharded)] {
        let parent = dir.path().join(sub);
        let cas_dir = CasDir::open_or_create(&parent, layout).unwrap();
        assert_eq!(cas_dir.layout(), layout);
        assert!(!parent.join("cas").exists());
        assert_eq!(cas_dir.books_dir(), parent.join("books"));
        assert_eq!(cas_dir.staging_dir(), parent.join("staging"));
        assert_eq!(cas_dir.covers_dir(), parent.join("covers"));

        let staged = StagedCasFile::<Unfsynced>::stage_from_payload(&cas_dir, BookType::Epub, size, &mut Cursor::new(payload)).unwrap();
        assert!(staged.temp_path().starts_with(cas_dir.staging_dir()));
        assert_eq!(staged.header().payload_size(), size);

        let token = staged.fsync_data().unwrap().promote_noreplace_and_sync_dir(&cas_dir).unwrap();
        assert_eq!(token.book_type(), BookType::Epub);
        assert_eq!(token.payload_size(), size);

        let target = cas_dir.container_path(token.content_hash());
        let hex = content_hash_hex(token.content_hash());
        let expected_file = format!("{hex}.book");
        assert!(target.exists() && target.starts_with(cas_dir.books_dir()));
        assert_eq!(target.file_name().and_then(|n| n.to_str()), Some(expected_file.as_str()));
        match layout {
            CasLayout::Flat => assert_eq!(target.parent(), Some(cas_dir.books_dir())),
            CasLayout::Sharded => assert_eq!(target.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()), hex.get(..2)),
        }

        let (_h, mut reader) = ContainerPayloadReader::open(&target).unwrap();
        let mut roundtrip = Vec::new();
        reader.read_to_end(&mut roundtrip).unwrap();
        assert_eq!(roundtrip.as_slice(), payload);

        let staged2 = StagedCasFile::<Unfsynced>::stage_from_payload(&cas_dir, BookType::Epub, size, &mut Cursor::new(payload)).unwrap();
        assert_eq!(staged2.fsync_data().unwrap().promote_noreplace_and_sync_dir(&cas_dir).unwrap(), token);

        let reg = MockRegistry(Mutex::new(Vec::new()));
        reg.register_committed(&token);
        assert_eq!(reg.0.lock().unwrap().as_slice(), &[token]);
    }

    let (container_path, real_hash) = write_valid_container_file(&dir, "wire.book", BookType::Epub, payload).unwrap();
    let raw_bytes = std::fs::read(&container_path).unwrap();

    let stream_cas = CasDir::open_or_create(dir.path().join("stream"), CasLayout::Flat).unwrap();
    let stream_token = StagedCasFile::<Unfsynced>::stage_from_container_stream(&stream_cas, real_hash, &mut Cursor::new(&raw_bytes))
        .unwrap().fsync_data().unwrap().promote_noreplace_and_sync_dir(&stream_cas).unwrap();
    assert_eq!((stream_token.content_hash(), stream_token.book_type(), stream_token.payload_size()), (real_hash, BookType::Epub, size));

    let wrong_hash = ContentHash::from_bytes([0xFF; 32]);
    assert_ne!(wrong_hash, real_hash);
    let mut tampered_payload = raw_bytes.clone();
    tampered_payload[42] ^= 0x01;
    let mut tampered_header = raw_bytes.clone();
    tampered_header[1] = BOOK_TYPE_PDF;
    // Tampering ONLY embedded 32B header hash (Offset 2..34) while keeping Version/BookType/PayloadSize/payload valid
    // MUST still be rejected with HashMismatch even though recomputed hash matches `real_hash`.
    let mut forged_hdr_hash_start = raw_bytes.clone();
    forged_hdr_hash_start[2] ^= 0xFF;
    let mut forged_hdr_hash_end = raw_bytes.clone();
    forged_hdr_hash_end[33] ^= 0x01;

    for (expected, bytes) in [
        (wrong_hash, raw_bytes.clone()),
        (real_hash, tampered_payload),
        (real_hash, tampered_header),
        (real_hash, forged_hdr_hash_start),
        (real_hash, forged_hdr_hash_end),
    ] {
        assert!(matches!(
            StagedCasFile::<Unfsynced>::stage_from_container_stream(&stream_cas, expected, &mut Cursor::new(&bytes)),
            Err(ContainerIoError::HashMismatch)
        ));
    }

    // Container stream structural & exact `42 + payload_size == stream_len` guards.
    assert!(matches!(
        StagedCasFile::<Unfsynced>::stage_from_container_stream(&stream_cas, real_hash, &mut Cursor::new(&raw_bytes[..20])),
        Err(ContainerIoError::HeaderTruncated { expected: 42, actual: 20 })
    ));
    for bad_ver in [0x02u8, b's'] {
        let mut bad_ver_stream = raw_bytes.clone();
        bad_ver_stream[0] = bad_ver;
        assert!(matches!(
            StagedCasFile::<Unfsynced>::stage_from_container_stream(&stream_cas, real_hash, &mut Cursor::new(&bad_ver_stream)),
            Err(ContainerIoError::UnsupportedVersion { found }) if found == bad_ver
        ));
    }
    let mut bad_type_stream = raw_bytes.clone();
    bad_type_stream[1] = 0x02;
    assert!(matches!(
        StagedCasFile::<Unfsynced>::stage_from_container_stream(&stream_cas, real_hash, &mut Cursor::new(&bad_type_stream)),
        Err(ContainerIoError::UnsupportedBookType { found: 2 })
    ));

    let truncated_stream = &raw_bytes[..raw_bytes.len() - 1];
    assert!(matches!(
        StagedCasFile::<Unfsynced>::stage_from_container_stream(&stream_cas, real_hash, &mut Cursor::new(truncated_stream)),
        Err(ContainerIoError::LengthMismatch { declared, actual }) if declared != actual
    ));
    let mut trailing_dirty_stream = raw_bytes.clone();
    trailing_dirty_stream.push(0xAA);
    assert!(matches!(
        StagedCasFile::<Unfsynced>::stage_from_container_stream(&stream_cas, real_hash, &mut Cursor::new(&trailing_dirty_stream)),
        Err(ContainerIoError::LengthMismatch { declared, actual }) if declared != actual
    ));

    // `stage_from_payload` MUST reject stream length mismatch (+1B or -1B relative to declared `payload_size`).
    let larger_size = FileSize::try_new((payload.len() + 1) as u64).unwrap();
    assert!(matches!(
        StagedCasFile::<Unfsynced>::stage_from_payload(&stream_cas, BookType::Epub, larger_size, &mut Cursor::new(payload)),
        Err(ContainerIoError::LengthMismatch { declared, actual }) if declared != actual
    ));
    let smaller_size = FileSize::try_new((payload.len() - 1) as u64).unwrap();
    assert!(matches!(
        StagedCasFile::<Unfsynced>::stage_from_payload(&stream_cas, BookType::Epub, smaller_size, &mut Cursor::new(payload)),
        Err(ContainerIoError::LengthMismatch { declared, actual }) if declared != actual
    ));
}
