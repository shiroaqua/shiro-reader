use std::{
    collections::HashSet,
    io::{Seek, SeekFrom},
    path::Path,
    sync::Mutex,
};

use anyhow::Context;
use pdfium_render::prelude::{PdfDocumentMetadataTagType, Pdfium};
use rbook::{
    Epub,
    ebook::metadata::TitleKind,
    epub::metadata::EpubMetadata,
};
use shiro_application::library::ports::{BookFileInformation, BookFileMetadata};
use shiro_domain::library::book::value_objects::{
    BookAuthor, BookDescription, BookType, BookIdentifier, BookLanguage, BookPublishedDate,
    BookPublisher, BookSubtitle, MAX_BOOK_AUTHORS,
};

use super::{
    container::{BookFileContentReader, open_book_content_reader},
    detection::detect_book_file_type,
};

// -----------------------------------------------------------------------------
// Public Staged Title Extraction
// -----------------------------------------------------------------------------

/// Attempts to extract an embedded document title from a staged book file (e.g. EPUB `<dc:title>`)
/// when the source URI (such as an Android SAF `msf:<id>` pipe) does not carry a real file name.
pub fn extract_book_file_metadata_title(file: &mut std::fs::File) -> Option<String> {
    let file_type = detect_book_file_type(file).ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    match file_type {
        BookType::EPUB => {
            let epub = Epub::read(file.try_clone().ok()?).ok()?;
            epub.metadata()
                .title()
                .map(|title| title.value().trim().to_owned())
                .filter(|t| !t.is_empty())
        }
        BookType::PDF => None,
    }
}

// -----------------------------------------------------------------------------
// Stored Book Metadata Dispatch
// -----------------------------------------------------------------------------

pub(super) fn extract_book_file_metadata_from_file(
    path: &Path,
    info: BookFileInformation,
    pdfium: Option<&Mutex<Pdfium>>,
) -> anyhow::Result<BookFileMetadata> {
    let content = open_book_content_reader(path, info.file_size)?;
    match info.book_type {
        BookType::EPUB => extract_epub_metadata(content),
        BookType::PDF => match pdfium {
            Some(pdfium) => extract_pdf_metadata(content, pdfium),
            None => Ok(BookFileMetadata::default()),
        },
    }
}

// -----------------------------------------------------------------------------
// EPUB Metadata Extraction
// -----------------------------------------------------------------------------

pub(super) fn extract_epub_metadata(
    content: BookFileContentReader,
) -> anyhow::Result<BookFileMetadata> {
    let epub = Epub::read(content).context("failed to parse EPUB archive")?;
    let meta = epub.metadata();

    let subtitle = meta
        .titles()
        .filter(|entry| entry.kind() == TitleKind::Subtitle)
        .find_map(|entry| {
            let cleaned = sanitize_singleline_text(entry.value());
            BookSubtitle::parse(cleaned).ok()
        });

    let authors = extract_epub_authors(&meta);

    let publisher = meta.publishers().find_map(|entry| {
        let cleaned = sanitize_singleline_text(entry.value());
        BookPublisher::parse(cleaned).ok()
    });

    let published_date = extract_epub_published_date(&meta);

    let language = meta.languages().find_map(|entry| {
        let normalized = entry.value().trim().replace('_', "-");
        BookLanguage::parse(normalized).ok()
    });

    let description = meta.descriptions().find_map(|entry| {
        let cleaned = sanitize_multiline_text(entry.value());
        BookDescription::parse(cleaned).ok()
    });

    let identifier = meta
        .identifier()
        .into_iter()
        .chain(meta.identifiers())
        .find_map(|entry| {
            let raw = entry.value().trim();
            if raw.is_empty() {
                return None;
            }
            if let Ok(parsed) = BookIdentifier::parse(raw) {
                return Some(parsed);
            }
            if let Some(scheme) = entry.scheme() {
                let code = scheme.code().trim();
                if !code.is_empty()
                    && let Ok(parsed) = BookIdentifier::parse(format!("{code}:{raw}"))
                {
                    return Some(parsed);
                }
            }
            None
        });

    Ok(BookFileMetadata {
        page_count: None,
        subtitle,
        authors,
        publisher,
        published_date,
        language,
        description,
        identifier,
    })
}

fn extract_epub_authors(metadata: &EpubMetadata<'_>) -> Vec<BookAuthor> {
    let primary = collect_unique_authors(
        metadata.creators().filter(|entry| {
            let mut roles = entry.roles().peekable();
            roles.peek().is_none()
                || roles.any(|role| role.code().trim().eq_ignore_ascii_case("aut"))
        }),
        |entry| entry.value(),
    );
    if !primary.is_empty() {
        return primary;
    }
    collect_unique_authors(metadata.creators(), |entry| entry.value())
}

fn extract_epub_published_date(metadata: &EpubMetadata<'_>) -> Option<BookPublishedDate> {
    if let Some(entry) = metadata.published_entry()
        && let Some(parsed) = parse_iso_published_date(entry.value().trim())
    {
        return Some(parsed);
    }
    let dt = metadata.published()?;
    let d = dt.date();
    BookPublishedDate::parse(format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())).ok()
}

// -----------------------------------------------------------------------------
// PDF Metadata Extraction
// -----------------------------------------------------------------------------

fn extract_pdf_metadata(
    content: BookFileContentReader,
    pdfium: &Mutex<Pdfium>,
) -> anyhow::Result<BookFileMetadata> {
    let pdfium = pdfium
        .lock()
        .map_err(|_| anyhow::anyhow!("Pdfium lock poisoned"))?;
    let doc = pdfium
        .load_pdf_from_reader(content, None)
        .context("failed to load PDF document with Pdfium")?;
    let meta = doc.metadata();
    let page_count = u32::try_from(doc.pages().len()).ok().filter(|&n| n > 0);

    let authors = meta
        .get(PdfDocumentMetadataTagType::Author)
        .map(|tag| parse_pdf_authors(tag.value()))
        .unwrap_or_default();

    let description = meta
        .get(PdfDocumentMetadataTagType::Subject)
        .map(|tag| sanitize_multiline_text(tag.value()))
        .and_then(|cleaned| BookDescription::parse(cleaned).ok());

    let published_date = meta
        .get(PdfDocumentMetadataTagType::CreationDate)
        .and_then(|tag| parse_pdf_creation_date(tag.value()));

    Ok(BookFileMetadata {
        page_count,
        subtitle: None,
        authors,
        publisher: None,
        published_date,
        language: None,
        description,
        identifier: None,
    })
}

pub(super) fn parse_pdf_authors(raw: &str) -> Vec<BookAuthor> {
    collect_unique_authors(raw.split([';', '；']), |part| part)
}

pub(super) fn parse_pdf_creation_date(raw: &str) -> Option<BookPublishedDate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("D:")
        .or_else(|| trimmed.strip_prefix("d:"))
        .unwrap_or(trimmed);

    if let Some(parsed) = parse_iso_published_date(stripped) {
        return Some(parsed);
    }

    let digits: String = stripped
        .bytes()
        .take_while(u8::is_ascii_digit)
        .take(8)
        .map(char::from)
        .collect();
    if digits.len() >= 8 {
        BookPublishedDate::parse(format!(
            "{}-{}-{}",
            &digits[0..4],
            &digits[4..6],
            &digits[6..8]
        ))
        .ok()
    } else if digits.len() >= 6 {
        BookPublishedDate::parse(format!("{}-{}", &digits[0..4], &digits[4..6])).ok()
    } else if digits.len() >= 4 {
        BookPublishedDate::parse(&digits[0..4]).ok()
    } else {
        None
    }
}

// -----------------------------------------------------------------------------
// Shared Metadata Parsing & Text Sanitization
// -----------------------------------------------------------------------------

fn collect_unique_authors<T>(
    entries: impl IntoIterator<Item = T>,
    mut raw_value: impl FnMut(&T) -> &str,
) -> Vec<BookAuthor> {
    let mut seen = HashSet::new();
    let mut authors = Vec::new();
    for entry in entries {
        let cleaned = sanitize_singleline_text(raw_value(&entry));
        if let Ok(author) = BookAuthor::parse(cleaned)
            && seen.insert(author.clone())
        {
            authors.push(author);
            if authors.len() >= MAX_BOOK_AUTHORS {
                break;
            }
        }
    }
    authors
}

fn parse_iso_published_date(raw: &str) -> Option<BookPublishedDate> {
    if let Ok(parsed) = BookPublishedDate::parse(raw) {
        return Some(parsed);
    }
    if raw.len() > 10
        && matches!(raw.as_bytes()[10], b'T' | b't' | b' ')
        && let Ok(parsed) = BookPublishedDate::parse(&raw[..10])
    {
        return Some(parsed);
    }
    None
}

fn sanitize_singleline_text(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    if normalized.ends_with(' ') {
        normalized.pop();
    }
    normalized
}

pub(super) fn sanitize_multiline_text(raw: &str) -> String {
    let normalized_newlines = raw.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned: String = normalized_newlines
        .chars()
        .filter(|&c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    cleaned.trim().to_owned()
}
