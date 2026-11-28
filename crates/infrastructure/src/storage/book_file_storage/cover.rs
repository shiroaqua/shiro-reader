use std::{
    io::Cursor,
    sync::{Mutex, OnceLock},
};

use bytes::Bytes;
use image::{DynamicImage, ImageBuffer, ImageFormat, Rgba};
use pdfium_render::prelude::{PdfPageRenderRotation, PdfRenderConfig, Pdfium};
use rbook::{Epub, epub::manifest::EpubManifestEntry};

use super::container::BookFileContentReader;

// -----------------------------------------------------------------------------
// Fallback Blank Cover
// -----------------------------------------------------------------------------

const BLANK_COVER_WIDTH: u32 = 1000;
const BLANK_COVER_HEIGHT: u32 = 1600;

pub(super) fn blank_cover() -> Bytes {
    static BLANK_COVER: OnceLock<Bytes> = OnceLock::new();
    BLANK_COVER
        .get_or_init(|| {
            let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_pixel(
                BLANK_COVER_WIDTH,
                BLANK_COVER_HEIGHT,
                Rgba([255, 255, 255, 255]),
            );

            let mut buf = Vec::new();
            DynamicImage::ImageRgba8(img)
                .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
                .expect("encode blank cover");
            Bytes::from(buf)
        })
        .clone()
}

// -----------------------------------------------------------------------------
// PDF Cover & Page Count Inspection
// -----------------------------------------------------------------------------

const PDF_COVER_TARGET_WIDTH: i32 = 2000;
const PDF_COVER_MAX_HEIGHT: i32 = 2000;

pub(super) fn inspect_pdf_on_import(
    content: BookFileContentReader,
    pdfium: &Mutex<Pdfium>,
) -> (Option<u32>, anyhow::Result<Vec<u8>>) {
    let Ok(pdfium) = pdfium.lock() else {
        return (None, Err(anyhow::anyhow!("Pdfium lock poisoned")));
    };
    let doc = match pdfium.load_pdf_from_reader(content, None) {
        Ok(doc) => doc,
        Err(err) => return (None, Err(err.into())),
    };
    let page_count = u32::try_from(doc.pages().len()).ok().filter(|&n| n > 0);
    let cover_res = (|| -> anyhow::Result<Vec<u8>> {
        let page = doc.pages().first()?;
        let render_config = PdfRenderConfig::new()
            .set_target_width(PDF_COVER_TARGET_WIDTH)
            .set_maximum_height(PDF_COVER_MAX_HEIGHT)
            .rotate_if_landscape(PdfPageRenderRotation::Degrees90, true);
        let bitmap = page.render_with_config(&render_config)?;
        let image = bitmap.as_image()?;

        let mut png_bytes = Vec::new();
        image.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)?;
        Ok(png_bytes)
    })();
    (page_count, cover_res)
}

// -----------------------------------------------------------------------------
// EPUB Cover Extraction
// -----------------------------------------------------------------------------

const MAX_COVER_SPINE_CANDIDATES: usize = 3;

pub(super) fn extract_epub_cover(content: BookFileContentReader) -> anyhow::Result<Vec<u8>> {
    let epub = Epub::read(content)?;
    if let Some(cover) = epub.manifest().cover_image()
        && let Some(bytes) = read_valid_manifest_image_bytes(cover)
    {
        return Ok(bytes);
    }

    // 兜底策略 1：扫描封面 Spine 章节（或前 3 个 Spine 章节）中的首张 <img> / <image>
    let mut candidate_indices: Vec<usize> = Vec::new();
    let spine_entries: Vec<_> = epub.spine().iter().collect();
    for (idx, entry) in spine_entries.iter().enumerate() {
        if candidate_indices.len() >= MAX_COVER_SPINE_CANDIDATES {
            break;
        }
        let is_cover_like = entry.idref().to_ascii_lowercase().contains("cover")
            || entry.manifest_entry().is_some_and(|m| {
                let path_lower = m.href().path().decode().to_ascii_lowercase();
                let id_lower = m.id().to_ascii_lowercase();
                id_lower.contains("cover")
                    || path_lower.contains("cover")
                    || path_lower.contains("titlepage")
            });
        if is_cover_like {
            candidate_indices.push(idx);
        }
    }
    if !spine_entries.is_empty()
        && !candidate_indices.contains(&0)
        && candidate_indices.len() < MAX_COVER_SPINE_CANDIDATES
    {
        candidate_indices.push(0);
    }
    for idx in 0..spine_entries.len().min(MAX_COVER_SPINE_CANDIDATES) {
        if candidate_indices.len() >= MAX_COVER_SPINE_CANDIDATES {
            break;
        }
        if !candidate_indices.contains(&idx) {
            candidate_indices.push(idx);
        }
    }

    for idx in candidate_indices {
        let Some(manifest_entry) = spine_entries[idx].manifest_entry() else {
            continue;
        };
        let markup = match manifest_entry.read_str() {
            Ok(text) => text,
            Err(_) => match manifest_entry.read_bytes() {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(_) => continue,
            },
        };
        let base_href = manifest_entry.href().path().as_str();
        for img_ref in extract_markup_image_refs(&markup) {
            if let Some(resolved) = resolve_epub_relative_path(base_href, &img_ref)
                && let Some(bytes) = find_manifest_image_bytes(&epub, &resolved)
            {
                return Ok(bytes);
            }
        }
    }

    // 兜底策略 2：在 manifest 图片项中按文件名/ID 匹配 cover
    let mut partial_matches = Vec::new();
    for image_entry in epub.manifest().images() {
        let decoded_path = image_entry.href().path().decode();
        let file_name = decoded_path.rsplit('/').next().unwrap_or(decoded_path.as_ref());
        let stem = file_name.rsplit_once('.').map_or(file_name, |(s, _)| s);
        if stem.eq_ignore_ascii_case("cover") {
            if let Some(bytes) = read_valid_manifest_image_bytes(image_entry) {
                return Ok(bytes);
            }
        } else if file_name.to_ascii_lowercase().contains("cover")
            || image_entry.id().to_ascii_lowercase().contains("cover")
        {
            partial_matches.push(image_entry);
        }
    }
    for image_entry in partial_matches {
        if let Some(bytes) = read_valid_manifest_image_bytes(image_entry) {
            return Ok(bytes);
        }
    }

    anyhow::bail!("epub does not declare a cover image")
}

fn find_manifest_image_bytes(epub: &Epub, resolved_path: &str) -> Option<Vec<u8>> {
    let target_norm = normalize_epub_archive_path(resolved_path)?;
    let target_decoded = percent_decode_utf8_lossy(&target_norm);

    if let Some(entry) = epub.manifest().by_href(&target_norm)
        && entry.media_type().starts_with("image/")
        && let Some(bytes) = read_valid_manifest_image_bytes(entry)
    {
        return Some(bytes);
    }

    for entry in epub.manifest().images() {
        let raw_path = entry.href().path().as_str();
        let decoded_path = entry.href().path().decode();
        let raw_norm = normalize_epub_archive_path(raw_path);
        let decoded_norm = normalize_epub_archive_path(decoded_path.as_ref());

        let matches = raw_norm
            .as_deref()
            .is_some_and(|p| p == target_norm || p.eq_ignore_ascii_case(&target_norm))
            || decoded_norm
                .as_deref()
                .is_some_and(|p| p == target_decoded || p.eq_ignore_ascii_case(&target_decoded));

        if matches && let Some(bytes) = read_valid_manifest_image_bytes(entry) {
            return Some(bytes);
        }
    }

    None
}

fn read_valid_manifest_image_bytes(entry: EpubManifestEntry<'_>) -> Option<Vec<u8>> {
    let bytes = entry.read_bytes().ok()?;
    image::guess_format(&bytes).is_ok().then_some(bytes)
}

// -----------------------------------------------------------------------------
// XHTML Image Reference & Archive Path Helpers
// -----------------------------------------------------------------------------

fn extract_markup_image_refs(markup: &str) -> Vec<String> {
    let mut refs = Vec::new();
    let lower = markup.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut cursor = 0usize;

    while let Some(rel_lt) = lower[cursor..].find('<') {
        let tag_start = cursor + rel_lt;
        let rest_bytes = &bytes[tag_start + 1..];
        let is_img = matches_markup_tag_name(rest_bytes, b"img");
        let is_svg_image = matches_markup_tag_name(rest_bytes, b"image")
            || matches_markup_tag_name(rest_bytes, b"svg:image");

        if !is_img && !is_svg_image {
            cursor = tag_start + 1;
            continue;
        }

        let Some(tag_end) = find_tag_end(markup, tag_start + 1) else {
            break;
        };
        let tag_slice = &markup[tag_start + 1..tag_end];
        let attr_candidates: &[&str] = if is_img {
            &["src"]
        } else {
            &["href", "xlink:href"]
        };
        for attr_name in attr_candidates {
            if let Some(val) = extract_tag_attr_value(tag_slice, attr_name) {
                let decoded = val.replace("&amp;", "&");
                let trimmed = decoded.trim();
                if !trimmed.is_empty() {
                    refs.push(trimmed.to_owned());
                    break;
                }
            }
        }
        cursor = tag_end + 1;
    }

    refs
}

fn matches_markup_tag_name(rest_bytes: &[u8], tag_name: &[u8]) -> bool {
    rest_bytes.starts_with(tag_name)
        && rest_bytes
            .get(tag_name.len())
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'/' || *b == b'>')
}

fn find_tag_end(input: &str, start: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

fn extract_tag_attr_value(tag_slice: &str, target_attr: &str) -> Option<String> {
    let bytes = tag_slice.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' && bytes[i] != b'>' {
        i += 1;
    }

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'/' {
            i += 1;
        }
        let attr_name = &tag_slice[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let value = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let val = &tag_slice[val_start..i];
            if i < bytes.len() {
                i += 1;
            }
            val
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            &tag_slice[val_start..i]
        };

        if attr_name.eq_ignore_ascii_case(target_attr) {
            return Some(value.to_owned());
        }
    }

    None
}

fn resolve_epub_relative_path(base_href: &str, relative: &str) -> Option<String> {
    let clean_rel = relative.split(['?', '#']).next().unwrap_or(relative).trim();
    if clean_rel.is_empty() {
        return None;
    }
    let lower = clean_rel.to_ascii_lowercase();
    if lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
    {
        return None;
    }

    let combined = if clean_rel.starts_with('/') {
        clean_rel.to_owned()
    } else {
        let base_clean = base_href.split(['?', '#']).next().unwrap_or(base_href);
        let base_norm = base_clean.trim_start_matches('/');
        match base_norm.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{clean_rel}"),
            None => clean_rel.to_owned(),
        }
    };

    normalize_epub_archive_path(&combined)
}

fn normalize_epub_archive_path(raw: &str) -> Option<String> {
    let clean = raw.split(['?', '#']).next().unwrap_or(raw).replace('\\', "/");
    let mut stack: Vec<&str> = Vec::new();
    for seg in clean.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            stack.pop()?;
            continue;
        }
        stack.push(seg);
    }
    if stack.is_empty() {
        None
    } else {
        Some(stack.join("/"))
    }
}

fn percent_decode_utf8_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
