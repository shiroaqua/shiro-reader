#![cfg(test)]

use std::io::Cursor;
use client_engine::LocalCasStore;
use domain::{BookType, FileSize};
use tempfile::TempDir;

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn minimal_1x1_png() -> Vec<u8> {
    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        let len = u32::try_from(data.len()).unwrap();
        out.extend_from_slice(&len.to_be_bytes());
        let start = out.len();
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32_ieee(&out[start..]).to_be_bytes());
    }
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&1u32.to_be_bytes());
    ihdr.extend_from_slice(&1u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    push_chunk(&mut png, b"IHDR", &ihdr);

    let scanline = [0x00u8, 0xFF, 0x00, 0x00];
    let (mut s1, mut s2) = (1u32, 0u32);
    for &b in &scanline {
        s1 = (s1 + u32::from(b)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    let mut idat = vec![0x78, 0x01, 0x01];
    let sl_len = u16::try_from(scanline.len()).unwrap();
    idat.extend_from_slice(&sl_len.to_le_bytes());
    idat.extend_from_slice(&(!sl_len).to_le_bytes());
    idat.extend_from_slice(&scanline);
    idat.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
    push_chunk(&mut png, b"IDAT", &idat);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut cd) = (Vec::new(), Vec::new());
    for &(name, raw) in entries {
        let off = u32::try_from(out.len()).unwrap();
        let crc = crc32_ieee(raw);
        let nb = name.as_bytes();
        let nlen = u16::try_from(nb.len()).unwrap();
        let sz = u32::try_from(raw.len()).unwrap();
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(raw);

        cd.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0x0800u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&sz.to_le_bytes());
        cd.extend_from_slice(&sz.to_le_bytes());
        cd.extend_from_slice(&nlen.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&off.to_le_bytes());
        cd.extend_from_slice(nb);
    }
    let count = u16::try_from(entries.len()).unwrap();
    let cd_off = u32::try_from(out.len()).unwrap();
    let cd_sz = u32::try_from(cd.len()).unwrap();
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_sz.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn minimal_valid_epub_with_cover(cover_png: &[u8]) -> Vec<u8> {
    let container = br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = br#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="uid">urn:uuid:01900000-0000-7000-8000-000000000042</dc:identifier>
    <dc:title>Shiro EPUB Specimen</dc:title>
    <dc:creator>Ada Lovelace</dc:creator>
    <dc:publisher>Shiro Press</dc:publisher>
    <dc:language>en</dc:language>
    <dc:description>Minimal valid EPUB for LocalCasStore extraction contract.</dc:description>
    <meta name="cover" content="cover-img"/>
  </metadata>
  <manifest>
    <item id="cover-img" href="cover.png" media-type="image/png" properties="cover-image"/>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="chapter1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="chapter2.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/><itemref idref="ch2"/></spine>
</package>"#;
    let nav = br#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<body><nav epub:type="toc"><ol><li><a href="chapter1.xhtml">Ch1</a></li></ol></nav></body></html>"#;
    let ch1 = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Chapter 1</p></body></html>"#;
    let ch2 = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Chapter 2</p></body></html>"#;
    build_stored_zip(&[
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", container),
        ("OEBPS/content.opf", opf),
        ("OEBPS/nav.xhtml", nav),
        ("OEBPS/chapter1.xhtml", ch1),
        ("OEBPS/chapter2.xhtml", ch2),
        ("OEBPS/cover.png", cover_png),
    ])
}

#[test]
fn local_cas_extract_epub_import_info_and_atomic_cover_cache() {
    let tmp = TempDir::new().unwrap();
    let cas = LocalCasStore::open_or_create(tmp.path()).unwrap();
    assert!(!tmp.path().join("cas").exists());
    assert_eq!(cas.books_dir(), tmp.path().join("books"));
    assert_eq!(cas.staging_dir(), tmp.path().join("staging"));
    assert_eq!(cas.covers_dir(), tmp.path().join("covers"));

    let cover_png = minimal_1x1_png();
    let epub_bytes = minimal_valid_epub_with_cover(&cover_png);
    let sz = FileSize::try_new(epub_bytes.len() as u64).unwrap();
    let tok = cas.import_payload_fsync(BookType::Epub, sz, &mut Cursor::new(&epub_bytes)).unwrap();

    // Extract EPUB metadata, spine page count, and embedded cover strictly via [42..42+size) reader.
    let info = cas.extract_epub_import_info(tok.content_hash()).unwrap();
    assert_eq!(info.title.as_ref().map(|t| t.as_str()), Some("Shiro EPUB Specimen"));
    assert!(info.page_count.as_u32() >= 1, "expected positive spine/page count, got {:?}", info.page_count);
    assert!(info.metadata.authors.iter().any(|a| a.as_str() == "Ada Lovelace"));
    assert_eq!(info.metadata.publisher.as_ref().map(|p| p.as_str()), Some("Shiro Press"));
    assert_eq!(info.metadata.language.as_ref().map(|l| l.as_str()), Some("en"));
    assert!(info.metadata.description.is_some());
    let (extracted_cover, mime) = info.cover_bytes.expect("EPUB with cover-image must extract cover_bytes");
    assert_eq!(extracted_cover, cover_png);
    assert_eq!(mime, "image/png");

    // Atomic cover cache persistence matches cover_cache_path() and leaves zero temp files.
    let written = cas.write_cover_cache_atomic(tok.content_hash(), &extracted_cover).unwrap();
    let expected_path = cas.cover_cache_path(tok.content_hash());
    assert_eq!(written, expected_path);
    assert!(expected_path.exists());
    assert_eq!(std::fs::read(&expected_path).unwrap(), cover_png);

    let updated = b"\x89PNG-updated-cover-bytes";
    let written2 = cas.write_cover_cache_atomic(tok.content_hash(), updated).unwrap();
    assert_eq!(written2, expected_path);
    assert_eq!(std::fs::read(&expected_path).unwrap(), updated);
    assert_eq!(std::fs::read_dir(cas.covers_dir()).unwrap().count(), 1, "atomic cover write must leave zero temp files");
}
