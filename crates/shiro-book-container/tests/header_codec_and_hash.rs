//! Integration tests for 42B magicless `.book` container header codec and header-bound BLAKE3 hashing.
//! Covers §1.3.4 and Rule G-3(1)-(4).

use std::io::{Cursor, Error as IoError, ErrorKind, Read};

use shiro_book_container::{
    BOOK_CONTAINER_HASH_DOMAIN, BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1,
    BOOK_TYPE_EPUB, BOOK_TYPE_PDF, ContainerIoError, compute_header_bound_hash,
    encode_container_header, parse_container_header,
};
use shiro_domain::{BookType, ContentHash, FileSize};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};

const _: () = assert!(BOOK_CONTAINER_HEADER_LEN == 42);
const _: () = assert!(BOOK_CONTAINER_VERSION_V1 == 0x01);
const _: () = assert!(BOOK_TYPE_PDF == 0);
const _: () = assert!(BOOK_TYPE_EPUB == 1);

fn build_raw_header(
    version: u8,
    book_type: u8,
    hash: [u8; 32],
    payload_size: u64,
) -> [u8; BOOK_CONTAINER_HEADER_LEN] {
    let mut out = [0u8; BOOK_CONTAINER_HEADER_LEN];
    out[0] = version;
    out[1] = book_type;
    out[2..34].copy_from_slice(&hash);
    out[34..42].copy_from_slice(&payload_size.to_be_bytes());
    out
}

fn expected_header_bound_hash(book_type_byte: u8, payload_size: u64, payload: &[u8]) -> ContentHash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(BOOK_CONTAINER_HASH_DOMAIN);
    hasher.update(&[BOOK_CONTAINER_VERSION_V1, book_type_byte]);
    hasher.update(&payload_size.to_be_bytes());
    hasher.update(payload);
    ContentHash::from_bytes(*hasher.finalize().as_bytes())
}

struct ChunkedReader<'a> {
    remaining: &'a [u8],
    max_chunk: usize,
}

impl Read for ChunkedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let take = self.remaining.len().min(buf.len()).min(self.max_chunk);
        if take == 0 {
            return Ok(0);
        }
        if let (Some(dst), Some((src, rest))) =
            (buf.get_mut(..take), self.remaining.split_at_checked(take))
        {
            dst.copy_from_slice(src);
            self.remaining = rest;
            return Ok(take);
        }
        Ok(0)
    }
}

struct FailingReader;

impl Read for FailingReader {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Err(IoError::new(ErrorKind::BrokenPipe, "simulated stream I/O failure"))
    }
}

#[test]
fn magicless_42b_header_encode_decode_roundtrip_for_pdf_and_epub() {
    assert_eq!(BOOK_CONTAINER_HASH_DOMAIN, b"shiro-book-v1");

    for (bt, byte) in [(BookType::Pdf, BOOK_TYPE_PDF), (BookType::Epub, BOOK_TYPE_EPUB)] {
        let payload = b"%PDF-1.7 fake body bytes";
        let size = FileSize::try_new(payload.len() as u64).unwrap();
        let hash = compute_header_bound_hash(bt, size, &mut Cursor::new(payload)).unwrap();
        let raw = build_raw_header(BOOK_CONTAINER_VERSION_V1, byte, *hash.as_bytes(), size.as_u64());

        // Confirm NO magic bytes on disk: offset 0 is 0x01, offset 1 is book_type
        assert_eq!(raw[0], 0x01);
        assert_eq!(raw[1], byte);
        assert!(!raw.starts_with(BOOK_CONTAINER_HASH_DOMAIN));
        assert_eq!(&raw[2..34], hash.as_bytes());
        assert_eq!(&raw[34..42], &size.as_u64().to_be_bytes());

        let parsed = parse_container_header(&raw, 42 + size.as_u64()).unwrap();
        assert_eq!(parsed.book_type(), bt);
        assert_eq!(parsed.content_hash(), hash);
        assert_eq!(parsed.payload_size(), size);
        assert_eq!(parsed.total_container_len(), Some(42 + size.as_u64()));
        assert_eq!(encode_container_header(&parsed), raw);
    }
}

#[test]
fn header_supports_zero_payload_and_big_endian_multibyte_payload_size() {
    let zero_size = FileSize::try_new(0).unwrap();
    for (bt, byte) in [(BookType::Pdf, BOOK_TYPE_PDF), (BookType::Epub, BOOK_TYPE_EPUB)] {
        let hash = compute_header_bound_hash(bt, zero_size, &mut Cursor::new(&[][..])).unwrap();
        let raw = build_raw_header(BOOK_CONTAINER_VERSION_V1, byte, *hash.as_bytes(), 0);
        let parsed = parse_container_header(&raw, 42).unwrap();
        assert_eq!(parsed.book_type(), bt);
        assert_eq!(parsed.content_hash(), hash);
        assert_eq!(parsed.payload_size(), zero_size);
        assert_eq!(parsed.total_container_len(), Some(42));
        assert_eq!(encode_container_header(&parsed), raw);
    }

    // Distinct non-zero bytes in u64 payload size verify big-endian encoding/decoding
    let big_size: u64 = 0x0102_0304_0506_0708;
    let raw = build_raw_header(BOOK_CONTAINER_VERSION_V1, BOOK_TYPE_EPUB, [0x5A; 32], big_size);
    assert_eq!(&raw[34..42], &[0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08]);

    let parsed = parse_container_header(&raw, 42 + big_size).unwrap();
    assert_eq!(parsed.book_type(), BookType::Epub);
    assert_eq!(parsed.content_hash(), ContentHash::from_bytes([0x5A; 32]));
    assert_eq!(parsed.payload_size().as_u64(), big_size);
    assert_eq!(parsed.total_container_len(), Some(42 + big_size));
    assert_eq!(encode_container_header(&parsed), raw);
}

#[test]
fn header_rejects_truncation_bad_version_and_bad_book_type() {
    // Truncated header buffers (0, 1, 2, 41 bytes)
    for len in [0usize, 1, 2, 41] {
        let buf = vec![BOOK_CONTAINER_VERSION_V1; len];
        assert!(matches!(
            parse_container_header(&buf, len as u64),
            Err(ContainerIoError::HeaderTruncated { expected: 42, actual }) if actual == len
        ));
    }
    let short_buf = [BOOK_CONTAINER_VERSION_V1; 41];
    assert!(matches!(
        parse_container_header(&short_buf, 100),
        Err(ContainerIoError::HeaderTruncated { expected: 42, actual: 41 })
    ));

    // Invalid version bytes (including accidental ASCII 's' from "shiro-book-v1")
    for bad_ver in [0x00u8, 0x02, 0xFF, b's'] {
        let raw = build_raw_header(bad_ver, BOOK_TYPE_PDF, [0xAA; 32], 10);
        assert!(matches!(
            parse_container_header(&raw, 52),
            Err(ContainerIoError::UnsupportedVersion { found }) if found == bad_ver
        ));
    }

    // Accidental on-disk hash domain magic prefix MUST fail UnsupportedVersion with b's'
    let mut magic_prefixed = [0u8; BOOK_CONTAINER_HEADER_LEN];
    magic_prefixed[..BOOK_CONTAINER_HASH_DOMAIN.len()].copy_from_slice(BOOK_CONTAINER_HASH_DOMAIN);
    assert!(matches!(
        parse_container_header(&magic_prefixed, 42),
        Err(ContainerIoError::UnsupportedVersion { found: b's' })
    ));

    // Invalid BookType bytes
    for bad_bt in [2u8, 3, 255] {
        let raw = build_raw_header(BOOK_CONTAINER_VERSION_V1, bad_bt, [0xBB; 32], 10);
        assert!(matches!(
            parse_container_header(&raw, 52),
            Err(ContainerIoError::UnsupportedBookType { found }) if found == bad_bt
        ));
    }
}

#[test]
fn header_rejects_zero_payload_or_mismatched_lengths_and_i64_max_overflow() {
    // Declared payload_size = 16 -> expected container len = 58
    let raw_16 = build_raw_header(BOOK_CONTAINER_VERSION_V1, BOOK_TYPE_EPUB, [0xCC; 32], 16);
    // Zero payload bytes on disk (file_len == 42)
    assert!(matches!(
        parse_container_header(&raw_16, 42),
        Err(ContainerIoError::LengthMismatch { declared: 58, actual: 42 })
    ));
    // Trailing 1 dirty byte (file_len == 59) & missing 1 byte (file_len == 57)
    assert!(matches!(
        parse_container_header(&raw_16, 59),
        Err(ContainerIoError::LengthMismatch { declared: 58, actual: 59 })
    ));
    assert!(matches!(
        parse_container_header(&raw_16, 57),
        Err(ContainerIoError::LengthMismatch { declared: 58, actual: 57 })
    ));
    // Reported file_len < 42 despite 42B header slice
    assert!(matches!(
        parse_container_header(&raw_16, 41),
        Err(ContainerIoError::LengthMismatch { declared: 58, actual: 41 })
    ));
    assert!(matches!(
        parse_container_header(&raw_16, 0),
        Err(ContainerIoError::LengthMismatch { declared: 58, actual: 0 })
    ));

    // Zero payload container with extra trailing byte or file_len < 42 MUST fail LengthMismatch
    let raw_zero = build_raw_header(BOOK_CONTAINER_VERSION_V1, BOOK_TYPE_PDF, [0xDD; 32], 0);
    assert!(matches!(
        parse_container_header(&raw_zero, 43),
        Err(ContainerIoError::LengthMismatch { declared: 42, actual: 43 })
    ));
    assert!(matches!(
        parse_container_header(&raw_zero, 41),
        Err(ContainerIoError::LengthMismatch { declared: 42, actual: 41 })
    ));

    // Payload size exceeding SQLite signed 64-bit limit (i64::MAX + 1 and u64::MAX)
    let huge = (i64::MAX as u64) + 1;
    let raw_huge = build_raw_header(BOOK_CONTAINER_VERSION_V1, BOOK_TYPE_PDF, [0xEE; 32], huge);
    assert!(matches!(
        parse_container_header(&raw_huge, huge.saturating_add(42)),
        Err(ContainerIoError::PayloadSizeOutOfRange(_) | ContainerIoError::LengthMismatch { .. })
    ));

    let raw_u64_max =
        build_raw_header(BOOK_CONTAINER_VERSION_V1, BOOK_TYPE_EPUB, [0xEF; 32], u64::MAX);
    assert!(matches!(
        parse_container_header(&raw_u64_max, u64::MAX),
        Err(ContainerIoError::PayloadSizeOutOfRange(_) | ContainerIoError::LengthMismatch { .. })
    ));
}

#[test]
fn header_bound_hash_matches_spec_formula_prevents_polyglot_and_checks_stream_len() {
    let payload = b"identical-polyglot-bytes-0123456789";
    let size = FileSize::try_new(payload.len() as u64).unwrap();

    let h_pdf = compute_header_bound_hash(BookType::Pdf, size, &mut Cursor::new(payload)).unwrap();
    let h_epub =
        compute_header_bound_hash(BookType::Epub, size, &mut Cursor::new(payload)).unwrap();
    assert_ne!(h_pdf, h_epub, "PDF and EPUB hashes for identical bytes MUST differ");

    // Direct BLAKE3 formula check for both BookTypes and distinction from raw unprefixed hash
    let expected_pdf = expected_header_bound_hash(BOOK_TYPE_PDF, size.as_u64(), payload);
    let expected_epub = expected_header_bound_hash(BOOK_TYPE_EPUB, size.as_u64(), payload);
    assert_eq!(h_pdf, expected_pdf);
    assert_eq!(h_epub, expected_epub);

    let raw_unprefixed = ContentHash::from_bytes(*blake3::hash(payload).as_bytes());
    assert_ne!(h_pdf, raw_unprefixed);
    assert_ne!(h_epub, raw_unprefixed);

    // Multi-chunk streaming Read yields identical header-bound hash
    let mut chunked = ChunkedReader { remaining: payload, max_chunk: 3 };
    let h_chunked = compute_header_bound_hash(BookType::Pdf, size, &mut chunked).unwrap();
    assert_eq!(h_chunked, h_pdf);

    // Empty payload also distinguishes PDF vs EPUB and matches spec formula
    let zero = FileSize::try_new(0).unwrap();
    let empty_pdf = compute_header_bound_hash(BookType::Pdf, zero, &mut Cursor::new(&[][..])).unwrap();
    let empty_epub =
        compute_header_bound_hash(BookType::Epub, zero, &mut Cursor::new(&[][..])).unwrap();
    assert_ne!(empty_pdf, empty_epub);
    assert_eq!(empty_pdf, expected_header_bound_hash(BOOK_TYPE_PDF, 0, b""));
    assert_eq!(empty_epub, expected_header_bound_hash(BOOK_TYPE_EPUB, 0, b""));

    // Stream shorter or longer than declared payload_size -> LengthMismatch
    let declared_larger = FileSize::try_new((payload.len() + 1) as u64).unwrap();
    assert!(matches!(
        compute_header_bound_hash(BookType::Pdf, declared_larger, &mut Cursor::new(payload)),
        Err(ContainerIoError::LengthMismatch { .. })
    ));
    let declared_smaller = FileSize::try_new((payload.len() - 1) as u64).unwrap();
    assert!(matches!(
        compute_header_bound_hash(BookType::Pdf, declared_smaller, &mut Cursor::new(payload)),
        Err(ContainerIoError::LengthMismatch { .. })
    ));
    assert!(matches!(
        compute_header_bound_hash(BookType::Epub, zero, &mut Cursor::new(b"x")),
        Err(ContainerIoError::LengthMismatch { .. })
    ));

    // Underlying reader I/O failure propagates as ContainerIoError::Io
    let one_byte = FileSize::try_new(1).unwrap();
    assert!(matches!(
        compute_header_bound_hash(BookType::Pdf, one_byte, &mut FailingReader),
        Err(ContainerIoError::Io { .. })
    ));

    // CatalogMappedError mapping: all 8 ContainerIoError variants MUST map to registered non-Unknown codes.
    let all_errors = [
        ContainerIoError::HeaderTruncated { expected: 42, actual: 10 },
        ContainerIoError::UnsupportedVersion { found: 0x02 },
        ContainerIoError::UnsupportedBookType { found: 0x02 },
        ContainerIoError::LengthMismatch { declared: 58, actual: 57 },
        ContainerIoError::HashMismatch,
        ContainerIoError::OutOfBoundsSeek,
        ContainerIoError::PayloadSizeOutOfRange(u64::MAX),
        ContainerIoError::Io {
            stage: "read",
            source: IoError::new(ErrorKind::BrokenPipe, "simulated"),
        },
    ];
    for err in &all_errors {
        assert!(!err.to_string().is_empty());
        let code = err.error_code();
        assert!(ErrorCode::ALL.contains(&code), "unregistered code {code:?} for {err:?}");
        assert_ne!(code, ErrorCode::Unknown, "ContainerIoError::{err:?} must not fall back to Unknown");
        match err {
            ContainerIoError::HeaderTruncated { .. } => {
                assert!(matches!(
                    code,
                    ErrorCode::CasCorruptBook
                        | ErrorCode::BookFileUnsupported
                        | ErrorCode::BookFileSizeMismatch
                        | ErrorCode::PersistedDataCorrupted
                ));
            }
            ContainerIoError::UnsupportedVersion { .. } => {
                assert!(matches!(code, ErrorCode::CasCorruptBook | ErrorCode::BookFileUnsupported));
            }
            ContainerIoError::UnsupportedBookType { .. } => {
                assert!(matches!(
                    code,
                    ErrorCode::CasCorruptBook
                        | ErrorCode::BookFileUnsupported
                        | ErrorCode::ReaderUnsupportedFormat
                ));
            }
            ContainerIoError::LengthMismatch { .. } => {
                assert!(matches!(code, ErrorCode::BookFileSizeMismatch | ErrorCode::CasCorruptBook));
            }
            ContainerIoError::HashMismatch => {
                assert!(matches!(code, ErrorCode::BookFileHashMismatch | ErrorCode::CasCorruptBook));
            }
            ContainerIoError::OutOfBoundsSeek => {
                assert!(matches!(code, ErrorCode::BookFileRangeNotSatisfiable | ErrorCode::CasCorruptBook));
            }
            ContainerIoError::PayloadSizeOutOfRange(_) => {
                assert!(matches!(
                    code,
                    ErrorCode::BookFileSizeMismatch
                        | ErrorCode::CasPolicyRejected
                        | ErrorCode::CasCorruptBook
                        | ErrorCode::PersistedDataCorrupted
                ));
            }
            ContainerIoError::Io { .. } => {}
        }
    }
}
