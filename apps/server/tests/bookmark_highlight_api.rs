mod support;

use axum::http::Method;
use serde_json::json;
use shiro_http_contract::paths;
use shiro_reader_server::application::library::book::dto::{
    BookmarkLocatorDto, BookmarkOutput, ChangeHighlightAppearanceRequest, CreateBookmarkRequest,
    CreateHighlightRequest, EpubPointTargetDto, EpubRangeTargetDto, HighlightAppearanceDto,
    HighlightLocatorDto, HighlightOutput, HighlightStyleDto, NormalizedRectDto, PdfDestDto,
    PdfPageRectsDto, PdfSelectionTargetDto,
};
use support::*;

fn epub_bookmark_locator(href: &str, cfi: &str) -> BookmarkLocatorDto {
    BookmarkLocatorDto::Epub {
        spine_index: Some(0),
        href: href.to_owned(),
        target: EpubPointTargetDto::Cfi {
            cfi: cfi.to_owned(),
        },
    }
}

fn epub_unit_offset_bookmark(href: &str, offset: f32) -> BookmarkLocatorDto {
    BookmarkLocatorDto::Epub {
        spine_index: Some(0),
        href: href.to_owned(),
        target: EpubPointTargetDto::UnitOffset { offset },
    }
}

fn pdf_bookmark_locator(page_index: u32, normalized_top: f32) -> BookmarkLocatorDto {
    BookmarkLocatorDto::Pdf {
        page_index,
        target: PdfDestDto::Xyz {
            left: Some(0.0),
            top: Some(520.0),
            zoom: Some(1.25),
            normalized_top: Some(normalized_top),
        },
    }
}

fn epub_highlight_locator(href: &str, cfi: &str) -> HighlightLocatorDto {
    HighlightLocatorDto::Epub {
        spine_index: Some(1),
        href: href.to_owned(),
        target: EpubRangeTargetDto {
            cfi: cfi.to_owned(),
        },
    }
}

fn pdf_cross_page_highlight(start_page: u32, next_page: u32) -> HighlightLocatorDto {
    HighlightLocatorDto::Pdf {
        page_index: start_page,
        target: PdfSelectionTargetDto {
            rects: vec![NormalizedRectDto {
                left: 0.1,
                top: 0.75,
                width: 0.7,
                height: 0.05,
            }],
            extra_pages: vec![PdfPageRectsDto {
                page_index: next_page,
                rects: vec![NormalizedRectDto {
                    left: 0.1,
                    top: 0.1,
                    width: 0.6,
                    height: 0.04,
                }],
            }],
        },
    }
}

#[tokio::test]
async fn bookmark_crud_section_filtering_dedup_and_error_contracts() {
    let app = TestApp::new().await;
    let reader = app.session("BookmarkReader").await;
    let other = app.session("OtherBookmarkReader").await;

    app.upload(&reader, SampleFile::Epub).await;
    app.upload(&reader, SampleFile::Pdf).await;
    let epub = app.add_book(&reader, "Bookmark EPUB", SampleFile::Epub).await;
    let pdf = app.add_book(&reader, "Bookmark PDF", SampleFile::Pdf).await;

    // 1. Create EPUB CFI bookmark with non-normalized href -> normalized on storage & response
    let create_epub_req = CreateBookmarkRequest {
        locator: epub_bookmark_locator("./EPUB/chapter1.xhtml", "epubcfi(/6/4[ch1]!/4/2/1:12)"),
        progression: Some(0.15),
        label: Some("Chapter 1 start".to_owned()),
    };
    let resp = app
        .send(
            Method::POST,
            &paths::book_bookmarks(&epub.data.id),
            Some(serde_json::to_value(&create_epub_req).unwrap()),
            Some(&reader),
        )
        .await;
    resp.assert_status(201);
    let b1: BookmarkOutput = resp.json_as();
    assert_eq!(b1.book_id, epub.data.id);
    assert_eq!(b1.label.as_deref(), Some("Chapter 1 start"));
    assert_eq!(b1.progression, Some(0.15));
    assert!(matches!(
        &b1.locator,
        BookmarkLocatorDto::Epub { href, .. } if href == "EPUB/chapter1.xhtml"
    ));

    // Duplicate at exact same normalized locator returns 409 BookmarkAlreadyExists
    app.send(
        Method::POST,
        &paths::book_bookmarks(&epub.data.id),
        Some(serde_json::to_value(&CreateBookmarkRequest {
            locator: epub_bookmark_locator("/EPUB/chapter1.xhtml", "epubcfi(/6/4[ch1]!/4/2/1:12)"),
            progression: Some(0.16),
            label: None,
        })
        .unwrap()),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::BookmarkAlreadyExists);

    // 2. Create second EPUB unit_offset bookmark in chapter2
    let b2_resp = app
        .send(
            Method::POST,
            &paths::book_bookmarks(&epub.data.id),
            Some(
                serde_json::to_value(&CreateBookmarkRequest {
                    locator: epub_unit_offset_bookmark("EPUB/chapter2.xhtml", 0.5),
                    progression: Some(0.4),
                    label: None,
                })
                .unwrap(),
            ),
            Some(&reader),
        )
        .await;
    b2_resp.assert_status(201);
    let b2: BookmarkOutput = b2_resp.json_as();

    // List all & filter by non-normalized ?href=./EPUB/chapter1.xhtml
    let all_epub: Vec<BookmarkOutput> = app
        .send(
            Method::GET,
            &paths::book_bookmarks(&epub.data.id),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert_eq!(all_epub.len(), 2);

    let ch1_only: Vec<BookmarkOutput> = app
        .send(
            Method::GET,
            &format!(
                "{}?href=.%2FEPUB%2Fchapter1.xhtml",
                paths::book_bookmarks(&epub.data.id)
            ),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert_eq!(ch1_only, vec![b1.clone()]);

    // Get single bookmark
    let fetched: BookmarkOutput = app
        .send(
            Method::GET,
            &paths::book_bookmark(&epub.data.id, &b1.id),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert_eq!(fetched, b1);

    // 3. Label change & clear
    app.send(
        Method::PATCH,
        &paths::book_bookmark_label(&epub.data.id, &b1.id),
        Some(json!({ "label": "Chapter 1 start" })),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::BookmarkLabelUnchanged);

    app.send(
        Method::PATCH,
        &paths::book_bookmark_label(&epub.data.id, &b1.id),
        Some(json!({ "label": "   " })),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::InvalidBookmarkLabel);

    let renamed_resp = app
        .send(
            Method::PATCH,
            &paths::book_bookmark_label(&epub.data.id, &b1.id),
            Some(json!({ "label": "Updated label" })),
            Some(&reader),
        )
        .await;
    renamed_resp.assert_status(200);
    let renamed: BookmarkOutput = renamed_resp.json_as();
    assert_eq!(renamed.label.as_deref(), Some("Updated label"));

    let cleared_resp = app
        .send(
            Method::DELETE,
            &paths::book_bookmark_label(&epub.data.id, &b1.id),
            None,
            Some(&reader),
        )
        .await;
    cleared_resp.assert_status(200);
    let cleared: BookmarkOutput = cleared_resp.json_as();
    assert_eq!(cleared.label, None);

    app.send(
        Method::DELETE,
        &paths::book_bookmark_label(&epub.data.id, &b1.id),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::BookmarkLabelUnchanged);

    // 4. PDF bookmark creation & ?page_index= filter
    let pdf_b_resp = app
        .send(
            Method::POST,
            &paths::book_bookmarks(&pdf.data.id),
            Some(
                serde_json::to_value(&CreateBookmarkRequest {
                    locator: pdf_bookmark_locator(2, 0.35),
                    progression: Some(0.25),
                    label: Some("Diagram page".to_owned()),
                })
                .unwrap(),
            ),
            Some(&reader),
        )
        .await;
    pdf_b_resp.assert_status(201);
    let pdf_b: BookmarkOutput = pdf_b_resp.json_as();

    let pdf_p2: Vec<BookmarkOutput> = app
        .send(
            Method::GET,
            &format!("{}?page_index=2", paths::book_bookmarks(&pdf.data.id)),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert_eq!(pdf_p2, vec![pdf_b.clone()]);

    let pdf_p3: Vec<BookmarkOutput> = app
        .send(
            Method::GET,
            &format!("{}?page_index=3", paths::book_bookmarks(&pdf.data.id)),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert!(pdf_p3.is_empty());

    // 5. Validation & isolation checks
    app.send(
        Method::GET,
        &format!(
            "{}?href=EPUB/chapter1.xhtml&page_index=0",
            paths::book_bookmarks(&epub.data.id)
        ),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::ConflictingSectionFilter);

    app.send(
        Method::GET,
        &format!("{}?page_index=0", paths::book_bookmarks(&epub.data.id)),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::LocatorFormatMismatch);

    app.send(
        Method::GET,
        &format!("{}?href=../etc/passwd", paths::book_bookmarks(&epub.data.id)),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::InvalidEpubResourcePath);

    app.send(
        Method::POST,
        &paths::book_bookmarks(&epub.data.id),
        Some(
            serde_json::to_value(&CreateBookmarkRequest {
                locator: pdf_bookmark_locator(0, 0.1),
                progression: None,
                label: None,
            })
            .unwrap(),
        ),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::LocatorFormatMismatch);

    // Sample PDF has 8 pages (0..=7); page_index 8 must be rejected with 400
    app.send(
        Method::POST,
        &paths::book_bookmarks(&pdf.data.id),
        Some(
            serde_json::to_value(&CreateBookmarkRequest {
                locator: pdf_bookmark_locator(8, 0.1),
                progression: None,
                label: None,
            })
            .unwrap(),
        ),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::InvalidPdfDestination);

    app.send(
        Method::POST,
        &paths::book_bookmarks(&epub.data.id),
        Some(
            serde_json::to_value(&CreateBookmarkRequest {
                locator: epub_bookmark_locator("EPUB/chapter1.xhtml", "bad-cfi"),
                progression: None,
                label: None,
            })
            .unwrap(),
        ),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::InvalidEpubCfi);

    // Cross-book bookmark lookup returns 404 BookmarkNotFound
    app.send(
        Method::GET,
        &paths::book_bookmark(&pdf.data.id, &b1.id),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::BookmarkNotFound);

    // Anonymous & cross-user isolation
    app.send(
        Method::GET,
        &paths::book_bookmarks(&epub.data.id),
        None,
        None,
    )
    .await
    .assert_error(HttpError::MissingBearer);

    app.send(
        Method::GET,
        &paths::book_bookmarks(&epub.data.id),
        None,
        Some(&other),
    )
    .await
    .assert_error(HttpError::BookNotFound);

    // 6. Delete bookmark -> 204, then 404
    app.send(
        Method::DELETE,
        &paths::book_bookmark(&epub.data.id, &b2.id),
        None,
        Some(&reader),
    )
    .await
    .assert_empty(204);

    app.send(
        Method::GET,
        &paths::book_bookmark(&epub.data.id, &b2.id),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::BookmarkNotFound);

    app.send(
        Method::GET,
        &paths::book_bookmark(&epub.data.id, INVALID_ID),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::InvalidBookmarkId);
}

#[tokio::test]
async fn highlight_crud_cross_page_filter_merge_and_book_lifecycle() {
    let app = TestApp::new().await;
    let reader = app.session("HighlightReader").await;
    let other = app.session("OtherHighlightReader").await;

    app.upload(&reader, SampleFile::Epub).await;
    app.upload(&reader, SampleFile::Pdf).await;
    let epub = app
        .add_book(&reader, "Highlight EPUB", SampleFile::Epub)
        .await;
    let pdf = app.add_book(&reader, "Highlight PDF", SampleFile::Pdf).await;

    // 1. Create EPUB highlight & verify idempotency on exact (locator, appearance)
    let shared_locator =
        epub_highlight_locator("EPUB/chapter1.xhtml", "epubcfi(/6/4[ch1]!/4/2,/1:0,/3:15)");
    let yellow_resp = app
        .send(
            Method::POST,
            &paths::book_highlights(&epub.data.id),
            Some(
                serde_json::to_value(&CreateHighlightRequest {
                    locator: shared_locator.clone(),
                    progression: Some(0.12),
                    quote: "Important quote".to_owned(),
                    appearance: HighlightAppearanceDto {
                        style: HighlightStyleDto::Highlight,
                        color: Some("#ffeb3b".to_owned()),
                    },
                })
                .unwrap(),
            ),
            Some(&reader),
        )
        .await;
    yellow_resp.assert_status(201);
    let h1: HighlightOutput = yellow_resp.json_as();
    assert_eq!(h1.appearance.color.as_deref(), Some("#FFEB3BFF"));

    // Same normalized locator + same appearance returns existing highlight idempotently
    let dup_resp = app
        .send(
            Method::POST,
            &paths::book_highlights(&epub.data.id),
            Some(
                serde_json::to_value(&CreateHighlightRequest {
                    locator: epub_highlight_locator(
                        "./EPUB/chapter1.xhtml",
                        "epubcfi(/6/4[ch1]!/4/2,/1:0,/3:15)",
                    ),
                    progression: Some(0.12),
                    quote: "Important quote".to_owned(),
                    appearance: HighlightAppearanceDto {
                        style: HighlightStyleDto::Highlight,
                        color: Some("#FFEB3BFF".to_owned()),
                    },
                })
                .unwrap(),
            ),
            Some(&reader),
        )
        .await;
    dup_resp.assert_status(201);
    let h1_dup: HighlightOutput = dup_resp.json_as();
    assert_eq!(h1_dup.id, h1.id);

    // Different appearance at same locator coexists
    let h2: HighlightOutput = app
        .send(
            Method::POST,
            &paths::book_highlights(&epub.data.id),
            Some(
                serde_json::to_value(&CreateHighlightRequest {
                    locator: shared_locator,
                    progression: Some(0.12),
                    quote: "Important quote".to_owned(),
                    appearance: HighlightAppearanceDto {
                        style: HighlightStyleDto::Strikethrough,
                        color: None,
                    },
                })
                .unwrap(),
            ),
            Some(&reader),
        )
        .await
        .json_as();
    assert_ne!(h2.id, h1.id);
    assert_eq!(h2.appearance.color, None);

    // 2. Appearance validation errors & merge-on-collision
    app.send(
        Method::PATCH,
        &paths::book_highlight_appearance(&epub.data.id, &h1.id),
        Some(
            serde_json::to_value(&ChangeHighlightAppearanceRequest {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3B".to_owned()),
            })
            .unwrap(),
        ),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::HighlightAppearanceUnchanged);

    app.send(
        Method::PATCH,
        &paths::book_highlight_appearance(&epub.data.id, &h2.id),
        Some(
            serde_json::to_value(&ChangeHighlightAppearanceRequest {
                style: HighlightStyleDto::Underline,
                color: None,
            })
            .unwrap(),
        ),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::HighlightMissingColor);

    app.send(
        Method::POST,
        &paths::book_highlights(&epub.data.id),
        Some(
            serde_json::to_value(&CreateHighlightRequest {
                locator: epub_highlight_locator(
                    "EPUB/chapter2.xhtml",
                    "epubcfi(/6/6[ch2]!/4/2,/1:0,/1:5)",
                ),
                progression: None,
                quote: "Too transparent".to_owned(),
                appearance: HighlightAppearanceDto {
                    style: HighlightStyleDto::Highlight,
                    color: Some("#FF000010".to_owned()),
                },
            })
            .unwrap(),
        ),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::HighlightColorTooTransparent);

    app.send(
        Method::POST,
        &paths::book_highlights(&epub.data.id),
        Some(
            serde_json::to_value(&CreateHighlightRequest {
                locator: epub_highlight_locator(
                    "EPUB/chapter2.xhtml",
                    "epubcfi(/6/6[ch2]!/4/2,/1:0,/1:5)",
                ),
                progression: None,
                quote: "   ".to_owned(),
                appearance: HighlightAppearanceDto {
                    style: HighlightStyleDto::Strikethrough,
                    color: None,
                },
            })
            .unwrap(),
        ),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::InvalidHighlightQuote);

    // Updating h2 to match h1's appearance merges into h1 and removes h2
    let merged_resp = app
        .send(
            Method::PATCH,
            &paths::book_highlight_appearance(&epub.data.id, &h2.id),
            Some(
                serde_json::to_value(&ChangeHighlightAppearanceRequest {
                    style: HighlightStyleDto::Highlight,
                    color: Some("#FFEB3B".to_owned()),
                })
                .unwrap(),
            ),
            Some(&reader),
        )
        .await;
    merged_resp.assert_status(200);
    let merged: HighlightOutput = merged_resp.json_as();
    assert_eq!(merged.id, h1.id);

    app.send(
        Method::GET,
        &paths::book_highlight(&epub.data.id, &h2.id),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::HighlightNotFound);

    // 3. Cross-page PDF highlight queries via ?page_index= for both start & extra page
    let pdf_hl_resp = app
        .send(
            Method::POST,
            &paths::book_highlights(&pdf.data.id),
            Some(
                serde_json::to_value(&CreateHighlightRequest {
                    locator: pdf_cross_page_highlight(3, 4),
                    progression: Some(0.5),
                    quote: "Cross-page sentence".to_owned(),
                    appearance: HighlightAppearanceDto {
                        style: HighlightStyleDto::WavyUnderline,
                        color: Some("#2196f3".to_owned()),
                    },
                })
                .unwrap(),
            ),
            Some(&reader),
        )
        .await;
    pdf_hl_resp.assert_status(201);
    let pdf_hl: HighlightOutput = pdf_hl_resp.json_as();

    let page3: Vec<HighlightOutput> = app
        .send(
            Method::GET,
            &format!("{}?page_index=3", paths::book_highlights(&pdf.data.id)),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert_eq!(page3, vec![pdf_hl.clone()]);

    let page4: Vec<HighlightOutput> = app
        .send(
            Method::GET,
            &format!("{}?page_index=4", paths::book_highlights(&pdf.data.id)),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert_eq!(page4, vec![pdf_hl.clone()]);

    let page5: Vec<HighlightOutput> = app
        .send(
            Method::GET,
            &format!("{}?page_index=5", paths::book_highlights(&pdf.data.id)),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert!(page5.is_empty());

    // Out-of-range extra_page fails with 400 InvalidPdfSelection
    app.send(
        Method::POST,
        &paths::book_highlights(&pdf.data.id),
        Some(
            serde_json::to_value(&CreateHighlightRequest {
                locator: pdf_cross_page_highlight(6, 8),
                progression: None,
                quote: "Out of range".to_owned(),
                appearance: HighlightAppearanceDto {
                    style: HighlightStyleDto::Highlight,
                    color: Some("#FFEB3B".to_owned()),
                },
            })
            .unwrap(),
        ),
        Some(&reader),
    )
    .await
    .assert_error(HttpError::InvalidPdfSelection);

    // 4. Cross-user, cross-book, soft-delete, restore, and permanent delete cascade
    app.send(
        Method::GET,
        &paths::book_highlights(&pdf.data.id),
        None,
        Some(&other),
    )
    .await
    .assert_error(HttpError::BookNotFound);

    app.send(
        Method::GET,
        &paths::book_highlight(&epub.data.id, &pdf_hl.id),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::HighlightNotFound);

    epub.delete().await.assert_empty(204);
    app.send(
        Method::GET,
        &paths::book_highlights(&epub.data.id),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::BookAlreadyDeleted);

    app.restore_book(&reader, &epub.data.id)
        .await
        .assert_empty(204);
    let restored: Vec<HighlightOutput> = app
        .send(
            Method::GET,
            &paths::book_highlights(&epub.data.id),
            None,
            Some(&reader),
        )
        .await
        .json_as();
    assert_eq!(restored, vec![h1.clone()]);

    // Delete highlight directly -> 204
    app.send(
        Method::DELETE,
        &paths::book_highlight(&epub.data.id, &h1.id),
        None,
        Some(&reader),
    )
    .await
    .assert_empty(204);

    // Permanent delete cascades remaining PDF highlights
    pdf.delete().await.assert_empty(204);
    app.permanently_delete_book(&reader, &pdf.data.id)
        .await
        .assert_empty(204);
    app.send(
        Method::GET,
        &paths::book_highlights(&pdf.data.id),
        None,
        Some(&reader),
    )
    .await
    .assert_error(HttpError::BookNotFound);
}
