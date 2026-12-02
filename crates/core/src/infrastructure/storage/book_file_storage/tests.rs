use std::{
    fmt,
    io::{self, Cursor, Write},
    sync::{Arc, Mutex},
    time::Duration,
};

use image::{DynamicImage, ImageBuffer, ImageFormat, Rgba};
use crate::{
    application::library::ports::{BookFileMetadata, BookFileStore},
    domain::library::book::{
        locator::{BookAnchor, EpubAnchor, EpubNavTarget, NavigationLocator},
        value_objects::{
            BookAuthor, BookDescription, BookType, BookIdentifier, BookLanguage, BookPublisher,
            BookSubtitle, TocEntryFlags,
        },
    },
};
use tracing::{
    Event, Level, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};

use super::{
    BookFileContentReader, LocalBookFileStorage, container, cover, detect_book_type, metadata,
    scan_book_storage,
};

// -----------------------------------------------------------------------------
// Test Log Capture
// -----------------------------------------------------------------------------

#[derive(Clone, Default)]
struct LogCapture {
    entries: Arc<Mutex<Vec<(Level, String)>>>,
}

impl LogCapture {
    fn take_entries(&self) -> Vec<(Level, String)> {
        std::mem::take(&mut self.entries.lock().unwrap())
    }
}

struct FieldFormatter(String);

impl Visit for FieldFormatter {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        self.0
            .push_str(&format!("{}={:?}", field.name(), value));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        self.0.push_str(&format!("{}={}", field.name(), value));
    }
}

impl Subscriber for LogCapture {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut visitor = FieldFormatter(String::new());
        event.record(&mut visitor);
        self.entries
            .lock()
            .unwrap()
            .push((*event.metadata().level(), visitor.0));
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

fn assert_no_warn_or_error(capture: &LogCapture, context: &str) {
    let warn_or_error: Vec<_> = capture
        .take_entries()
        .into_iter()
        .filter(|(level, _)| *level <= Level::WARN)
        .collect();
    assert!(
        warn_or_error.is_empty(),
        "{context}, got {warn_or_error:?}"
    );
}

// -----------------------------------------------------------------------------
// ZIP & EPUB Test Fixtures
// -----------------------------------------------------------------------------

const EPUB_MIMETYPE: &[u8] = b"application/epub+zip";

fn epub_container_xml(opf_path: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="{opf_path}" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#
    )
    .into_bytes()
}

fn content_reader_from_bytes(bytes: &[u8]) -> BookFileContentReader {
    let mut tmp = tempfile::tempfile().unwrap();
    tmp.write_all(bytes).unwrap();
    BookFileContentReader::new(tmp, 0, bytes.len() as u64).unwrap()
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let custom_entries: Vec<_> = entries
        .iter()
        .map(|&(name, data)| (name, data, 0u16, &[][..], false))
        .collect();
    build_custom_stored_zip(&custom_entries)
}

type CustomZipEntry<'a> = (&'a str, &'a [u8], u16, &'a [u8], bool);

fn build_custom_stored_zip(entries: &[CustomZipEntry<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for &(name, data, flags, extra, zero_lfh_sizes) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;
        let lfh_crc = if zero_lfh_sizes { 0 } else { crc };
        let lfh_size = if zero_lfh_sizes { 0 } else { size };
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u16;
        let extra_len = extra.len() as u16;

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&lfh_crc.to_le_bytes());
        out.extend_from_slice(&lfh_size.to_le_bytes());
        out.extend_from_slice(&lfh_size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&extra_len.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(extra);
        out.extend_from_slice(data);
        if (flags & 0x0008) != 0 {
            out.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
        }

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn build_valid_header_broken_epub() -> Vec<u8> {
    let size = EPUB_MIMETYPE.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc32(EPUB_MIMETYPE).to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(b"mimetype");
    out.extend_from_slice(EPUB_MIMETYPE);
    out
}

// -----------------------------------------------------------------------------
// Navigation Extraction Tests
// -----------------------------------------------------------------------------

#[test]
fn extract_navigation_logs_warning_reasons_on_failures_and_stays_silent_for_empty_toc() {
    let dir = tempfile::tempdir().unwrap();
    let storage = LocalBookFileStorage::new(
        dir.path().join("books"),
        "book",
        None,
        moka::future::Cache::new(16),
    )
    .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let capture = LogCapture::default();

    tracing::subscriber::with_default(capture.clone(), || {
        // 1. Missing book hash emits WARN with explicit reason.
        let missing_hash = blake3::hash(b"missing-book");
        let missing_nav = rt.block_on(storage.extract_navigation(&missing_hash));
        assert!(missing_nav.is_empty());
        let logs = capture.take_entries();
        assert!(
            logs.iter().any(|(level, msg)| {
                *level == Level::WARN && msg.contains("book file metadata not found in storage")
            }),
            "expected WARN log for missing hash, got {logs:?}"
        );

        // 2. Stored PDF with pdfium: None emits WARN explaining Pdfium is not loaded.
        let pdf_bytes = b"%PDF-1.4\nbroken";
        let pdf_hash = blake3::hash(pdf_bytes);
        rt.block_on(storage.import(&pdf_hash, Cursor::new(pdf_bytes)))
            .unwrap();
        let _ = capture.take_entries();
        let pdf_nav = rt.block_on(storage.extract_navigation(&pdf_hash));
        assert!(pdf_nav.is_empty());
        let logs = capture.take_entries();
        assert!(
            logs.iter().any(|(level, msg)| {
                *level == Level::WARN && msg.contains("Pdfium library is not loaded")
            }),
            "expected WARN log for missing Pdfium, got {logs:?}"
        );

        // 3. Stored malformed EPUB emits WARN explaining parse failure.
        let broken_epub = build_valid_header_broken_epub();
        let broken_epub_hash = blake3::hash(&broken_epub);
        rt.block_on(storage.import(&broken_epub_hash, Cursor::new(broken_epub)))
            .unwrap();
        let _ = capture.take_entries();
        let broken_nav = rt.block_on(storage.extract_navigation(&broken_epub_hash));
        assert!(broken_nav.is_empty());
        let logs = capture.take_entries();
        assert!(
            logs.iter().any(|(level, msg)| {
                *level == Level::WARN && msg.contains("failed to parse EPUB archive")
            }),
            "expected WARN log for malformed EPUB, got {logs:?}"
        );

        // 4. Valid EPUB with genuinely empty TOC produces 0 WARN/ERROR logs.
        let container_xml = epub_container_xml("EPUB/package.opf");
        let empty_toc_epub = build_stored_zip(&[
            ("mimetype", EPUB_MIMETYPE),
            ("META-INF/container.xml", &container_xml),
            (
                "EPUB/package.opf",
                br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:22222222-2222-2222-2222-222222222222</dc:identifier>
    <dc:title>Empty TOC</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1" linear="yes"/>
  </spine>
</package>"#,
            ),
            (
                "EPUB/nav.xhtml",
                br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<body><nav epub:type="toc" id="toc"><ol></ol></nav></body>
</html>"#,
            ),
            (
                "EPUB/chapter1.xhtml",
                br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Body text</p></body></html>"#,
            ),
        ]);
        let reader = content_reader_from_bytes(&empty_toc_epub);
        let _ = capture.take_entries();
        let nav = super::super::book_navigation::extract_epub_navigation(reader, "empty-toc-hash")
            .unwrap();
        assert!(nav.toc().is_empty());
        assert_eq!(nav.reading_units().len(), 1);
        assert!(nav.total_weight() > 0);
        assert_no_warn_or_error(&capture, "genuinely empty TOC should not emit WARN/ERROR logs");
    });
}

#[test]
fn extract_epub_navigation_preserves_percent_encoded_hash_and_question_mark_filenames() {
    let capture = LogCapture::default();
    let container_xml = epub_container_xml("EPUB/package.opf");
    let epub = build_stored_zip(&[
        ("mimetype", EPUB_MIMETYPE),
        ("META-INF/container.xml", &container_xml),
        (
            "EPUB/package.opf",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:33333333-3333-3333-3333-333333333333</dc:identifier>
    <dc:title>Encoded Href</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="C%23_Ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="What%3F.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1" linear="yes"/>
    <itemref idref="ch2" linear="yes"/>
  </spine>
</package>"#,
        ),
        (
            "EPUB/nav.xhtml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<body><nav epub:type="toc" id="toc"><ol>
  <li><a href="C%23_Ch1.xhtml#sec-1">C# Intro</a></li>
  <li><a href="What%3F.xhtml">FAQ</a></li>
</ol></nav></body>
</html>"#,
        ),
        (
            "EPUB/C#_Ch1.xhtml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Lead text before section.</p><h2 id="sec-1">Section One</h2></body></html>"#,
        ),
        (
            "EPUB/What?.xhtml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Frequently asked questions.</p></body></html>"#,
        ),
    ]);

    let reader = content_reader_from_bytes(&epub);
    let nav = tracing::subscriber::with_default(capture.clone(), || {
        super::super::book_navigation::extract_epub_navigation(reader, "encoded-hash").unwrap()
    });

    assert_eq!(nav.toc().len(), 2);
    assert_eq!(nav.toc()[0].unit_index(), Some(0));
    assert!(nav.toc()[0].unit_offset().value() > 0.0);
    assert!(matches!(
        nav.toc()[0].locator(),
        Some(BookAnchor::Epub(EpubAnchor {
            spine_index: Some(0),
            href,
            target: EpubNavTarget::Fragment(frag),
        })) if href.as_str() == "EPUB/C%23_Ch1.xhtml" && frag.as_str() == "sec-1"
    ));
    assert!(matches!(
        nav.toc()[1].locator(),
        Some(BookAnchor::Epub(EpubAnchor {
            spine_index: Some(1),
            href,
            target: EpubNavTarget::Start,
        })) if href.as_str() == "EPUB/What%3F.xhtml"
    ));

    assert_no_warn_or_error(&capture, "expected 0 warnings");
}

#[test]
fn extract_epub_navigation_handles_colon_filenames_as_internal_and_uris_as_external() {
    let capture = LogCapture::default();
    let container_xml = epub_container_xml("package.opf");
    let epub = build_stored_zip(&[
        ("mimetype", EPUB_MIMETYPE),
        ("META-INF/container.xml", &container_xml),
        (
            "package.opf",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:44444444-4444-4444-4444-444444444444</dc:identifier>
    <dc:title>Colon Href</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="Ch01:Intro.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1" linear="yes"/>
  </spine>
</package>"#,
        ),
        (
            "nav.xhtml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<body><nav epub:type="toc" id="toc"><ol>
  <li><a href="Ch01:Intro.xhtml">Chapter One</a></li>
  <li><a href="https://example.com/docs">External Docs</a></li>
</ol></nav></body>
</html>"#,
        ),
        (
            "Ch01:Intro.xhtml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Colon filename chapter text.</p></body></html>"#,
        ),
    ]);

    let reader = content_reader_from_bytes(&epub);
    let nav = tracing::subscriber::with_default(capture.clone(), || {
        super::super::book_navigation::extract_epub_navigation(reader, "colon-hash").unwrap()
    });

    assert_eq!(nav.toc().len(), 2);
    assert_eq!(nav.toc()[0].flags(), TocEntryFlags::empty());
    assert!(matches!(
        nav.toc()[0].locator(),
        Some(NavigationLocator::Epub(EpubAnchor {
            spine_index: Some(0),
            href,
            target: EpubNavTarget::Start,
        })) if href.as_str() == "Ch01:Intro.xhtml"
    ));
    assert_eq!(nav.toc()[1].flags(), TocEntryFlags::EXTERNAL_LINK);
    assert_eq!(nav.toc()[1].locator(), None);

    assert_no_warn_or_error(&capture, "expected 0 warnings");
}

// -----------------------------------------------------------------------------
// Book Type Detection Tests
// -----------------------------------------------------------------------------

#[test]
fn detect_book_type_accepts_reordered_extra_and_data_descriptor_epubs_and_rejects_plain_zip() {
    let dd_epub =
        build_custom_stored_zip(&[("mimetype", EPUB_MIMETYPE, 0x0008, &[], true)]);
    assert_eq!(
        detect_book_type(&mut Cursor::new(&dd_epub)).unwrap(),
        BookType::EPUB
    );

    let extra_epub =
        build_custom_stored_zip(&[("mimetype", EPUB_MIMETYPE, 0, &[0x55; 36], false)]);
    assert_eq!(
        detect_book_type(&mut Cursor::new(&extra_epub)).unwrap(),
        BookType::EPUB
    );

    let reordered_epub = build_custom_stored_zip(&[
        ("OEBPS/padding.xhtml", &[b'x'; 256], 0, &[], false),
        ("META-INF/container.xml", b"<container/>", 0, &[], false),
        ("mimetype", EPUB_MIMETYPE, 0, &[0x11; 16], false),
    ]);
    assert_eq!(
        detect_book_type(&mut Cursor::new(&reordered_epub)).unwrap(),
        BookType::EPUB
    );

    let container_only_epub = build_custom_stored_zip(&[
        ("OEBPS/ch1.xhtml", b"<html></html>", 0, &[], false),
        ("META-INF/container.xml", b"<container/>", 0, &[], false),
    ]);
    assert_eq!(
        detect_book_type(&mut Cursor::new(&container_only_epub)).unwrap(),
        BookType::EPUB
    );

    let plain_zip = build_stored_zip(&[("readme.txt", b"not an epub")]);
    assert_eq!(
        detect_book_type(&mut Cursor::new(&plain_zip))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
}

// -----------------------------------------------------------------------------
// Cover Extraction Tests
// -----------------------------------------------------------------------------

#[test]
fn extract_epub_cover_falls_back_to_cover_xhtml_and_manifest_cover_image() {
    let mut png_bytes = Vec::new();
    let img = ImageBuffer::from_pixel(2, 2, Rgba([12, 34, 56, 255]));
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .unwrap();

    let container = epub_container_xml("OEBPS/package.opf");

    let opf = br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:55555555-5555-5555-5555-555555555555</dc:identifier>
    <dc:title>Fallback Cover</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="covpage" href="Text/cover.xhtml" media-type="application/xhtml+xml"/>
    <item id="img1" href="Images/HeroArt.png" media-type="image/png"/>
  </manifest>
  <spine><itemref idref="covpage" linear="yes"/></spine>
</package>"#;

    let cover_xhtml = br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body><section><img src="../Images/HeroArt.png" alt="cover"/></section></body></html>"#;

    let epub_via_xhtml = build_stored_zip(&[
        ("mimetype", EPUB_MIMETYPE),
        ("META-INF/container.xml", &container),
        ("OEBPS/package.opf", opf),
        ("OEBPS/Text/cover.xhtml", cover_xhtml),
        ("OEBPS/Images/HeroArt.png", &png_bytes),
    ]);
    let reader1 = content_reader_from_bytes(&epub_via_xhtml);
    assert_eq!(cover::extract_epub_cover(reader1).unwrap(), png_bytes);

    let opf_manifest_only = br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:66666666-6666-6666-6666-666666666666</dc:identifier>
    <dc:title>Manifest Cover Name</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="ch1" href="Text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="img-cover" href="Images/Cover.png" media-type="image/png"/>
  </manifest>
  <spine><itemref idref="ch1" linear="yes"/></spine>
</package>"#;
    let epub_via_manifest = build_stored_zip(&[
        ("mimetype", EPUB_MIMETYPE),
        ("META-INF/container.xml", &container),
        ("OEBPS/package.opf", opf_manifest_only),
        (
            "OEBPS/Text/ch1.xhtml",
            b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Text</p></body></html>",
        ),
        ("OEBPS/Images/Cover.png", &png_bytes),
    ]);
    let reader2 = content_reader_from_bytes(&epub_via_manifest);
    assert_eq!(cover::extract_epub_cover(reader2).unwrap(), png_bytes);
}

// -----------------------------------------------------------------------------
// Storage Scan Tests
// -----------------------------------------------------------------------------

#[test]
fn scan_book_storage_reads_container_without_page_count() {
    let dir = tempfile::tempdir().unwrap();
    let books_dir = dir.path().join("books");
    let storage = LocalBookFileStorage::new(
        books_dir.clone(),
        "book",
        None,
        moka::future::Cache::new(16),
    )
    .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let container_xml = epub_container_xml("EPUB/package.opf");
    let epub = build_stored_zip(&[
        ("mimetype", EPUB_MIMETYPE),
        ("META-INF/container.xml", &container_xml),
        (
            "EPUB/package.opf",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">978-0-306-40615-7</dc:identifier>
    <dc:title>Header Scan Book</dc:title>
    <dc:language>en</dc:language>
  </metadata>
  <manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="ch1" linear="yes"/></spine>
</package>"#,
        ),
        ("EPUB/ch1.xhtml", b"<html><body><p>Hello</p></body></html>"),
    ]);
    let epub_hash = blake3::hash(&epub);
    rt.block_on(storage.import(&epub_hash, Cursor::new(epub.clone())))
        .unwrap();

    // Synthesize a stored PDF .book file with only the fixed container fields.
    let pdf_payload = b"%PDF-1.4\n%fake\n";
    let pdf_hash = blake3::hash(pdf_payload);
    let header = container::encode_book_file_header(
        BookType::PDF,
        &pdf_hash,
        pdf_payload.len() as u64,
    );
    let mut pdf_stored =
        Vec::with_capacity(container::BOOK_FILE_HEADER_SIZE as usize + pdf_payload.len());
    pdf_stored.extend_from_slice(&header);
    pdf_stored.extend_from_slice(pdf_payload);
    std::fs::write(
        books_dir.join(format!("{}.book", pdf_hash.to_hex())),
        pdf_stored,
    )
    .unwrap();

    let (scanned, _) =
        scan_book_storage(&books_dir, "book", Arc::clone(&storage.metadata_context)).unwrap();
    let epub_meta = scanned.get(&epub_hash).unwrap();
    assert_eq!(epub_meta.book_type(), BookType::EPUB);
    assert_eq!(epub_meta.file_size(), epub.len() as u64);

    let pdf_meta = scanned.get(&pdf_hash).unwrap();
    assert_eq!(pdf_meta.book_type(), BookType::PDF);
    assert_eq!(pdf_meta.file_size(), pdf_payload.len() as u64);
}

// -----------------------------------------------------------------------------
// Metadata Extraction Tests
// -----------------------------------------------------------------------------

#[test]
fn extract_epub_metadata_prefers_valid_fields_and_skips_invalid_primary_uuid() {
    let container_xml = epub_container_xml("EPUB/package.opf");
    let epub = build_stored_zip(&[
        ("mimetype", EPUB_MIMETYPE),
        ("META-INF/container.xml", &container_xml),
        (
            "EPUB/package.opf",
            br##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
    <dc:identifier id="uid">urn:uuid:77777777-7777-7777-7777-777777777777</dc:identifier>
    <dc:identifier opf:scheme="ISBN">978-0-306-40615-7</dc:identifier>
    <dc:title id="t1">Metadata Extraction</dc:title>
    <meta refines="#t1" property="title-type">main</meta>
    <dc:title id="t2">  Deep   Dive  </dc:title>
    <meta refines="#t2" property="title-type">subtitle</meta>
    <dc:creator id="c1">  Alice   Smith  </dc:creator>
    <meta refines="#c1" property="role" scheme="marc:relators">aut</meta>
    <dc:creator id="c2">Bob Editor</dc:creator>
    <meta refines="#c2" property="role" scheme="marc:relators">edt</meta>
    <dc:creator>Alice Smith</dc:creator>
    <dc:creator>Carol Jones</dc:creator>
    <dc:publisher>  Shiro   Press  </dc:publisher>
    <dc:date opf:event="publication">2024-05</dc:date>
    <dc:language>zh_cn</dc:language>
    <dc:description>  Line one
Line two  </dc:description>
  </metadata>
  <manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="ch1" linear="yes"/></spine>
</package>"##,
        ),
        ("EPUB/ch1.xhtml", b"<html><body><p>Body</p></body></html>"),
    ]);

    let reader = content_reader_from_bytes(&epub);
    let extracted = metadata::extract_epub_metadata(reader).unwrap();

    assert_eq!(
        extracted.subtitle.as_ref().map(BookSubtitle::as_str),
        Some("Deep Dive")
    );
    assert_eq!(
        extracted
            .authors
            .iter()
            .map(BookAuthor::as_str)
            .collect::<Vec<_>>(),
        ["Alice Smith", "Carol Jones"]
    );
    assert_eq!(
        extracted.publisher.as_ref().map(BookPublisher::as_str),
        Some("Shiro Press")
    );
    assert_eq!(
        extracted.published_date.map(|d| d.to_string()).as_deref(),
        Some("2024-05")
    );
    assert_eq!(
        extracted.language.as_ref().map(BookLanguage::as_str),
        Some("zh-CN")
    );
    assert_eq!(
        extracted.description.as_ref().map(BookDescription::as_str),
        Some("Line one Line two")
    );
    assert_eq!(
        metadata::sanitize_multiline_text("  First\r\nSecond\x00  "),
        "First\nSecond"
    );
    assert_eq!(
        extracted.identifier.as_ref().map(BookIdentifier::as_str),
        Some("9780306406157")
    );
}

#[test]
fn extract_epub_authors_falls_back_to_all_creators_and_pdf_splits_on_semicolons() {
    let container_xml = epub_container_xml("EPUB/package.opf");
    let epub = build_stored_zip(&[
        ("mimetype", EPUB_MIMETYPE),
        ("META-INF/container.xml", &container_xml),
        (
            "EPUB/package.opf",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
    <dc:identifier id="uid">urn:uuid:88888888-8888-8888-8888-888888888888</dc:identifier>
    <dc:title>Fallback Authors</dc:title>
    <dc:creator opf:role="edt">Only Editor</dc:creator>
    <dc:creator opf:role="edt">Only Editor</dc:creator>
  </metadata>
  <manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="ch1" linear="yes"/></spine>
</package>"#,
        ),
        ("EPUB/ch1.xhtml", b"<html><body><p>Body</p></body></html>"),
    ]);

    let reader = content_reader_from_bytes(&epub);
    let extracted = metadata::extract_epub_metadata(reader).unwrap();
    assert_eq!(extracted.subtitle, None);
    assert_eq!(
        extracted
            .authors
            .iter()
            .map(BookAuthor::as_str)
            .collect::<Vec<_>>(),
        ["Only Editor"]
    );

    let pdf_authors = metadata::parse_pdf_authors("Doe, Jane ; 张三；Doe, Jane ;  ");
    assert_eq!(
        pdf_authors
            .iter()
            .map(BookAuthor::as_str)
            .collect::<Vec<_>>(),
        ["Doe, Jane", "张三"]
    );
}

#[test]
fn parse_pdf_creation_date_handles_standard_and_partial_formats() {
    assert_eq!(
        metadata::parse_pdf_creation_date("D:20240512103000+08'00'")
            .map(|d| d.to_string())
            .as_deref(),
        Some("2024-05-12")
    );
    assert_eq!(
        metadata::parse_pdf_creation_date("D:202405")
            .map(|d| d.to_string())
            .as_deref(),
        Some("2024-05")
    );
    assert_eq!(
        metadata::parse_pdf_creation_date("D:2024")
            .map(|d| d.to_string())
            .as_deref(),
        Some("2024")
    );
    assert_eq!(
        metadata::parse_pdf_creation_date("2023-11-09T00:00:00Z")
            .map(|d| d.to_string())
            .as_deref(),
        Some("2023-11-09")
    );
    assert_eq!(metadata::parse_pdf_creation_date("D:20230229"), None);
    assert_eq!(metadata::parse_pdf_creation_date("not-a-date"), None);
}

// -----------------------------------------------------------------------------
// Lazy Metadata & Moka Cache Tests
// -----------------------------------------------------------------------------

fn build_test_epub_with_metadata(title: &str, subtitle: &str, author: &str) -> Vec<u8> {
    let container_xml = epub_container_xml("EPUB/package.opf");
    let opf = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:11111111-1111-1111-1111-111111111111</dc:identifier>
    <dc:title id="t1">{title}</dc:title>
    <meta refines="#t1" property="title-type">main</meta>
    <dc:title id="t2">{subtitle}</dc:title>
    <meta refines="#t2" property="title-type">subtitle</meta>
    <dc:creator>{author}</dc:creator>
  </metadata>
  <manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="ch1" linear="yes"/></spine>
</package>"##
    );
    build_stored_zip(&[
        ("mimetype", EPUB_MIMETYPE),
        ("META-INF/container.xml", &container_xml),
        ("EPUB/package.opf", opf.as_bytes()),
        ("EPUB/ch1.xhtml", b"<html><body><p>Hello</p></body></html>"),
    ])
}

#[tokio::test]
async fn book_file_metadata_keeps_resident_fields_and_lazily_caches_via_moka() {
    let dir = tempfile::tempdir().unwrap();
    let books_dir = dir.path().join("books");
    let injected_cache = moka::future::Cache::builder()
        .max_capacity(1)
        .time_to_idle(Duration::from_millis(80))
        .build();
    let storage =
        LocalBookFileStorage::new(books_dir.clone(), "book", None, injected_cache.clone())
            .unwrap();

    let epub_a = build_test_epub_with_metadata("Book A", "Subtitle A", "Author A");
    let epub_b = build_test_epub_with_metadata("Book B", "Subtitle B", "Author B");
    let hash_a = blake3::hash(&epub_a);
    let hash_b = blake3::hash(&epub_b);

    storage
        .import(&hash_a, Cursor::new(epub_a.clone()))
        .await
        .unwrap();
    storage
        .import(&hash_b, Cursor::new(epub_b.clone()))
        .await
        .unwrap();

    // Reading resident fields directly from `files` does not populate moka.
    let meta_a = storage.get_metadata(&hash_a).unwrap();
    let meta_b = storage.get_metadata(&hash_b).unwrap();
    assert_eq!(meta_a.book_type(), BookType::EPUB);
    assert_eq!(meta_a.file_size(), epub_a.len() as u64);
    assert_eq!(meta_b.book_type(), BookType::EPUB);
    assert_eq!(meta_b.file_size(), epub_b.len() as u64);
    injected_cache.run_pending_tasks().await;
    assert_eq!(injected_cache.entry_count(), 0);

    // Accessing lazy metadata populates the injected moka cache.
    assert_eq!(
        meta_a.subtitle().await.as_ref().map(BookSubtitle::as_str),
        Some("Subtitle A")
    );
    injected_cache.run_pending_tasks().await;
    assert_eq!(injected_cache.entry_count(), 1);
    assert!(injected_cache.contains_key(&hash_a));

    // Delete file A from disk and verify subsequent lazy access hits moka cache.
    std::fs::remove_file(books_dir.join(format!("{}.book", hash_a.to_hex()))).unwrap();
    assert_eq!(
        meta_a
            .authors()
            .await
            .iter()
            .map(BookAuthor::as_str)
            .collect::<Vec<_>>(),
        ["Author A"]
    );

    // Loading book B respects max_capacity(1).
    assert_eq!(
        meta_b.subtitle().await.as_ref().map(BookSubtitle::as_str),
        Some("Subtitle B")
    );
    injected_cache.run_pending_tasks().await;
    assert_eq!(injected_cache.entry_count(), 1);

    // Sliding expiration clears cached entries after time_to_idle.
    tokio::time::sleep(Duration::from_millis(120)).await;
    injected_cache.run_pending_tasks().await;
    assert_eq!(injected_cache.entry_count(), 0);
}

#[test]
fn scan_book_storage_skips_corrupted_truncated_mismatched_and_trailing_entries() {
    let dir = tempfile::tempdir().unwrap();
    let books_dir = dir.path().join("books");
    let mut storage = LocalBookFileStorage::new(
        books_dir.clone(),
        "book",
        None,
        moka::future::Cache::new(16),
    )
    .unwrap();

    let valid_payload = b"%PDF-1.4\n%valid\n";
    let valid_hash = blake3::hash(valid_payload);
    let valid_header = container::encode_book_file_header(
        BookType::PDF,
        &valid_hash,
        valid_payload.len() as u64,
    );
    let mut valid_bytes = valid_header.to_vec();
    valid_bytes.extend_from_slice(valid_payload);
    std::fs::write(
        books_dir.join(format!("{}.book", valid_hash.to_hex())),
        &valid_bytes,
    )
    .unwrap();

    // 1. Unsupported container version.
    let bad_ver_hash = blake3::hash(b"bad-version");
    let mut bad_ver = valid_bytes.clone();
    bad_ver[0] = 99;
    std::fs::write(
        books_dir.join(format!("{}.book", bad_ver_hash.to_hex())),
        bad_ver,
    )
    .unwrap();

    // 2. Invalid book type byte.
    let bad_type_hash = blake3::hash(b"bad-type");
    let mut bad_type = valid_bytes.clone();
    bad_type[1] = 0xFF;
    std::fs::write(
        books_dir.join(format!("{}.book", bad_type_hash.to_hex())),
        bad_type,
    )
    .unwrap();

    // 3. Truncated header (cannot read hash/size).
    let short_hdr_hash = blake3::hash(b"short-header");
    std::fs::write(
        books_dir.join(format!("{}.book", short_hdr_hash.to_hex())),
        &valid_bytes[..12],
    )
    .unwrap();

    // 4. Truncated payload (declared size > actual payload).
    let short_body_hash = blake3::hash(b"short-body-payload");
    let short_body_header =
        container::encode_book_file_header(BookType::PDF, &short_body_hash, 64);
    let mut short_body = short_body_header.to_vec();
    short_body.extend_from_slice(b"tiny");
    std::fs::write(
        books_dir.join(format!("{}.book", short_body_hash.to_hex())),
        short_body,
    )
    .unwrap();

    // 5. Trailing garbage after declared payload size.
    let trailing_payload = b"%PDF-1.4\n%trailing\n";
    let trailing_hash = blake3::hash(trailing_payload);
    let mut trailing_bytes = container::encode_book_file_header(
        BookType::PDF,
        &trailing_hash,
        trailing_payload.len() as u64,
    )
    .to_vec();
    trailing_bytes.extend_from_slice(trailing_payload);
    trailing_bytes.push(0xAA);
    std::fs::write(
        books_dir.join(format!("{}.book", trailing_hash.to_hex())),
        trailing_bytes,
    )
    .unwrap();

    // 6. Corrupted payload bytes (hash mismatch).
    let corrupt_payload = b"%PDF-1.4\n%clean\n";
    let corrupt_hash = blake3::hash(corrupt_payload);
    let mut corrupt_bytes = container::encode_book_file_header(
        BookType::PDF,
        &corrupt_hash,
        corrupt_payload.len() as u64,
    )
    .to_vec();
    corrupt_bytes.extend_from_slice(b"%PDF-1.4\n%tampr\n");
    std::fs::write(
        books_dir.join(format!("{}.book", corrupt_hash.to_hex())),
        corrupt_bytes,
    )
    .unwrap();

    // 7. File stem does not match embedded hash.
    let wrong_stem_hash = blake3::hash(b"wrong-stem");
    std::fs::write(
        books_dir.join(format!("{}.book", wrong_stem_hash.to_hex())),
        &valid_bytes,
    )
    .unwrap();

    // 8. Non-hex cover filename and corrupted image cover file are ignored cleanly.
    let covers_dir = books_dir.join("covers");
    std::fs::write(covers_dir.join("not-a-hex-hash.png"), b"junk").unwrap();
    std::fs::write(
        covers_dir.join(format!("{}.bin", valid_hash.to_hex())),
        b"not-an-image",
    )
    .unwrap();

    storage.scan().unwrap();
    assert!(storage.contains(&valid_hash));
    assert!(!storage.contains(&bad_ver_hash));
    assert!(!storage.contains(&bad_type_hash));
    assert!(!storage.contains(&short_hdr_hash));
    assert!(!storage.contains(&short_body_hash));
    assert!(!storage.contains(&trailing_hash));
    assert!(!storage.contains(&corrupt_hash));
    assert!(!storage.contains(&wrong_stem_hash));
}

fn build_zip64_archive(entries: &[(&str, &[u8])], use_zip64_lh_offset_extra: bool) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut offsets = Vec::with_capacity(entries.len());

    for &(name, data) in entries {
        offsets.push(buf.len() as u64);
        let crc = crc32(data);
        buf.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        buf.extend_from_slice(&45u16.to_le_bytes()); // version needed (4.5 for ZIP64)
        buf.extend_from_slice(&0u16.to_le_bytes()); // flags
        buf.extend_from_slice(&0u16.to_le_bytes()); // method = store
        buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
        buf.extend_from_slice(&0u16.to_le_bytes()); // mod date
        buf.extend_from_slice(&crc.to_le_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes()); // extra len
        buf.extend_from_slice(name.as_bytes());
        buf.extend_from_slice(data);
    }

    let cd_offset = buf.len() as u64;
    for (&(name, data), &lh_offset) in entries.iter().zip(&offsets) {
        let crc = crc32(data);
        let mut extra = Vec::new();
        let raw_lh_offset = if use_zip64_lh_offset_extra {
            extra.extend_from_slice(&0x0001u16.to_le_bytes()); // ZIP64 extra field ID
            extra.extend_from_slice(&8u16.to_le_bytes()); // field size = 8 (offset only)
            extra.extend_from_slice(&lh_offset.to_le_bytes());
            u32::MAX
        } else {
            lh_offset as u32
        };

        buf.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        buf.extend_from_slice(&45u16.to_le_bytes()); // version made by
        buf.extend_from_slice(&45u16.to_le_bytes()); // version needed
        buf.extend_from_slice(&0u16.to_le_bytes()); // flags
        buf.extend_from_slice(&0u16.to_le_bytes()); // method = store
        buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
        buf.extend_from_slice(&0u16.to_le_bytes()); // mod date
        buf.extend_from_slice(&crc.to_le_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes()); // comment len
        buf.extend_from_slice(&0u16.to_le_bytes()); // disk number start
        buf.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        buf.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        buf.extend_from_slice(&raw_lh_offset.to_le_bytes());
        buf.extend_from_slice(name.as_bytes());
        buf.extend_from_slice(&extra);
    }
    let cd_size = (buf.len() as u64) - cd_offset;

    // ZIP64 EOCD record (56 bytes)
    let zip64_eocd_offset = buf.len() as u64;
    buf.extend_from_slice(&[0x50, 0x4b, 0x06, 0x06]);
    buf.extend_from_slice(&44u64.to_le_bytes()); // size of remaining ZIP64 EOCD record
    buf.extend_from_slice(&45u16.to_le_bytes()); // version made by
    buf.extend_from_slice(&45u16.to_le_bytes()); // version needed
    buf.extend_from_slice(&0u32.to_le_bytes()); // disk number
    buf.extend_from_slice(&0u32.to_le_bytes()); // disk with CD
    buf.extend_from_slice(&(entries.len() as u64).to_le_bytes()); // entries on disk
    buf.extend_from_slice(&(entries.len() as u64).to_le_bytes()); // total entries
    buf.extend_from_slice(&cd_size.to_le_bytes());
    buf.extend_from_slice(&cd_offset.to_le_bytes());

    // ZIP64 EOCD Locator (20 bytes)
    buf.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07]);
    buf.extend_from_slice(&0u32.to_le_bytes()); // disk with ZIP64 EOCD
    buf.extend_from_slice(&zip64_eocd_offset.to_le_bytes());
    buf.extend_from_slice(&1u32.to_le_bytes()); // total disks

    // Classic EOCD with 0xFFFF / 0xFFFF_FFFF sentinels (22 bytes)
    buf.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    buf.extend_from_slice(&0u16.to_le_bytes()); // disk number
    buf.extend_from_slice(&0u16.to_le_bytes()); // disk with CD
    buf.extend_from_slice(&u16::MAX.to_le_bytes()); // entries on disk sentinel
    buf.extend_from_slice(&u16::MAX.to_le_bytes()); // total entries sentinel
    buf.extend_from_slice(&u32::MAX.to_le_bytes()); // cd_size sentinel
    buf.extend_from_slice(&u32::MAX.to_le_bytes()); // cd_offset sentinel
    buf.extend_from_slice(&0u16.to_le_bytes()); // comment len

    buf
}

#[test]
fn detect_book_type_parses_zip64_eocd_and_zip64_extra_header_offsets() {
    // Reordered entries force fallback past fast-path LFH check into ZIP64 EOCD parsing.
    let z64_container_epub = build_zip64_archive(
        &[
            ("OEBPS/ch1.xhtml", b"<html></html>"),
            ("META-INF/container.xml", b"<container/>"),
        ],
        false,
    );
    assert_eq!(
        detect_book_type(&mut Cursor::new(&z64_container_epub)).unwrap(),
        BookType::EPUB
    );

    // Reordered mimetype-only archive with 0xFFFFFFFF local header offset resolved via ZIP64 extra field.
    let z64_mimetype_epub = build_zip64_archive(
        &[
            ("OEBPS/ch1.xhtml", b"<html></html>"),
            ("mimetype", EPUB_MIMETYPE),
        ],
        true,
    );
    assert_eq!(
        detect_book_type(&mut Cursor::new(&z64_mimetype_epub)).unwrap(),
        BookType::EPUB
    );

    // ZIP64 archive without EPUB markers is rejected as Unsupported.
    let z64_plain = build_zip64_archive(&[("notes.txt", b"plain zip64")], true);
    assert_eq!(
        detect_book_type(&mut Cursor::new(&z64_plain))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );

    // Corrupting the ZIP64 EOCD Locator signature causes sentinel fallback to reject cleanly.
    let mut broken_locator = z64_container_epub.clone();
    let locator_pos = broken_locator.len() - 22 - 20;
    broken_locator[locator_pos..locator_pos + 4].copy_from_slice(&[0, 0, 0, 0]);
    assert_eq!(
        detect_book_type(&mut Cursor::new(&broken_locator))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
}
