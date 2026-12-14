mod common;

use common::{
    InMemoryCas, KernelWorld, book_id, bookmark_id, env, epub_highlight_locator, fsize, hash,
    highlight_appearance, hlc, pdf_bookmark_locator, span_id, title, ts,
};
use shiro_domain::{
    AnnotationId, BookType, BookmarkLabel, EntityRef, EpubResourcePath, HighlightAppearance,
    HighlightColor, HighlightLocator, NormalizedRect, PageCount, PdfPageRects, PdfSelectionTarget,
    SectionKey, SpanQuote,
};
use shiro_protocol::{AttrKey, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, AttrClearScope, ReconciliationKind, RejectionReason};

#[test]
fn row13_and_row14_all_6_annotation_commands_tri_state_full_cells() {
    let b1 = book_id(1);
    let b2 = book_id(2);
    let b_missing = book_id(99);
    let bm1 = bookmark_id(1);
    let bm2 = bookmark_id(2);
    let bm_missing = bookmark_id(99);
    let sp1 = span_id(1);
    let sp2 = span_id(2);
    let sp_pdf = span_id(30);
    let sp_missing = span_id(99);
    let h1 = hash(4);
    let h_pdf = hash(5);
    let cas = InMemoryCas::default()
        .with_entry(h1, BookType::Epub, fsize(400))
        .with_entry(h_pdf, BookType::Pdf, fsize(800));
    let mut w = KernelWorld::default();

    // Row 13 & Row 14 State ③: unknown book_id across ALL 6 annotation commands -> EntityNotFound(Book)
    assert_eq!(
        w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::AddBookmark {
            bookmark_id: bm1, book_id: b_missing, locator: pdf_bookmark_locator(1), progression: None, label: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::AddBookSpan {
            span_id: sp1, book_id: b_missing,
            locator: epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:5)"),
            progression: None, quote: SpanQuote::parse("hello".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(3, 10, hlc(10, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b_missing, bookmark_id: bm1, label: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(4, 10, hlc(10, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b_missing, span_id: sp1, appearance: highlight_appearance("#00FF0080"),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(5, 10, hlc(10, 0, 1), LibraryCommand::DeleteBookmark {
            book_id: b_missing, bookmark_id: bm1,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(6, 10, hlc(10, 0, 1), LibraryCommand::DeleteBookSpan {
            book_id: b_missing, span_id: sp1,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );

    // Seed live books b1 & b2 + bm1/bm2 + sp1/sp2
    assert!(matches!(
        w.apply_and_fold(&cas, &env(7, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
            book_id: b1, file_hash: h1, book_type: BookType::Epub, file_size: fsize(400),
            page_count: PageCount::new(12), title: title("Notes"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(71, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
            book_id: b2, file_hash: h_pdf, book_type: BookType::Pdf, file_size: fsize(800),
            page_count: PageCount::new(20), title: title("OtherPdf"), group_id: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));

    // Row 13 State ① & State ② IdempotentNoop for BOTH AddBookmark and AddBookSpan + timestamps & section_keys
    let add_bm1 = env(8, 20, hlc(20, 0, 1), LibraryCommand::AddBookmark {
        bookmark_id: bm1, book_id: b1, locator: pdf_bookmark_locator(3),
        progression: None, label: Some(BookmarkLabel::parse("Ch1".into()).unwrap()),
    });
    assert!(matches!(w.apply_and_fold(&cas, &add_bm1), AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w.snapshot.bookmarks[&bm1].created_at, ts(20));
    assert_eq!(w.snapshot.bookmarks[&bm1].updated_at, ts(20));
    assert_eq!(w.attr_hlc.get(AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm1 }), Some(hlc(20, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookmarkLabel { book_id: b1, bookmark_id: bm1 }), Some(hlc(20, 0, 1)));
    assert_eq!(
        w.apply_and_fold(&cas, &add_bm1),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::IdempotentNoop, effect: None }
    );
    let add_sp1 = env(9, 20, hlc(20, 0, 1), LibraryCommand::AddBookSpan {
        span_id: sp1, book_id: b1,
        locator: epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:5)"),
        progression: None, quote: SpanQuote::parse("quote".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
    });
    assert!(matches!(w.apply_and_fold(&cas, &add_sp1), AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w.snapshot.spans[&sp1].created_at, ts(20));
    assert_eq!(w.snapshot.spans[&sp1].updated_at, ts(20));
    assert_eq!(
        w.snapshot.spans[&sp1].section_keys,
        vec![SectionKey::Epub(EpubResourcePath::parse("ch1.xhtml".into()).unwrap())]
    );
    assert_eq!(w.attr_hlc.get(AttrKey::SpanCreate { book_id: b1, span_id: sp1 }), Some(hlc(20, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::SpanAppearance { book_id: b1, span_id: sp1 }), Some(hlc(20, 0, 1)));
    assert_eq!(
        w.apply_and_fold(&cas, &add_sp1),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::IdempotentNoop, effect: None }
    );
    // Multi-page PDF span on b2 derives deduplicated sorted SectionKey::Pdf entries
    let pdf_rect = NormalizedRect::try_new(0.1, 0.2, 0.3, 0.1).unwrap();
    assert!(matches!(
        w.apply_and_fold(&cas, &env(91, 22, hlc(22, 0, 1), LibraryCommand::AddBookSpan {
            span_id: sp_pdf,
            book_id: b2,
            locator: HighlightLocator::Pdf {
                selection: PdfSelectionTarget {
                    pages: vec![
                        PdfPageRects { page_index: 5, rects: vec![pdf_rect] },
                        PdfPageRects { page_index: 2, rects: vec![pdf_rect] },
                        PdfPageRects { page_index: 5, rects: vec![pdf_rect] },
                    ],
                },
            },
            progression: None,
            quote: SpanQuote::parse("pdf-multi".into()).unwrap(),
            appearance: highlight_appearance("#FFEE0080"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.spans[&sp_pdf].section_keys, vec![SectionKey::Pdf(2), SectionKey::Pdf(5)]);
    assert_eq!(w.snapshot.spans[&sp_pdf].created_at, ts(22));
    assert_eq!(w.snapshot.spans[&sp_pdf].updated_at, ts(22));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(10, 21, hlc(21, 0, 1), LibraryCommand::AddBookmark {
            bookmark_id: bm2, book_id: b1, locator: pdf_bookmark_locator(4), progression: None, label: None,
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(11, 21, hlc(21, 0, 1), LibraryCommand::AddBookSpan {
            span_id: sp2, book_id: b1,
            locator: epub_highlight_locator("ch2.xhtml", "epubcfi(/6/4,/1:0,/1:5)"),
            progression: None, quote: SpanQuote::parse("q2".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));

    // Cross-book BookSlice(B) isolation: targeting b2 with bm1/sp1 owned by b1 MUST reject EntityNotFound with zero side effects
    let before_cross_book = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(111, 24, hlc(24, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b2, bookmark_id: bm1, label: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Bookmark(bm1) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(112, 24, hlc(24, 0, 1), LibraryCommand::DeleteBookmark {
            book_id: b2, bookmark_id: bm1,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Bookmark(bm1) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(113, 24, hlc(24, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b2, span_id: sp1, appearance: highlight_appearance("#00FF0080"),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Span(sp1) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(114, 24, hlc(24, 0, 1), LibraryCommand::DeleteBookSpan {
            book_id: b2, span_id: sp1,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Span(sp1) })
    );
    assert_eq!(w, before_cross_book, "cross-book annotation commands must produce 100% zero side effects");

    // Row 14 State ③ unknown bookmark_id / span_id on live b1 across all 4 edit/delete commands
    assert_eq!(
        w.apply_and_fold(&cas, &env(12, 25, hlc(25, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b1, bookmark_id: bm_missing, label: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Bookmark(bm_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(13, 25, hlc(25, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp_missing, appearance: highlight_appearance("#00FF0080"),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Span(sp_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(14, 25, hlc(25, 0, 1), LibraryCommand::DeleteBookmark {
            book_id: b1, bookmark_id: bm_missing,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Bookmark(bm_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(15, 25, hlc(25, 0, 1), LibraryCommand::DeleteBookSpan {
            book_id: b1, span_id: sp_missing,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Span(sp_missing) })
    );

    // Row 14 State ① (timestamps monotonic) & State ② StaleHlcAbsorbed (< and ==) for UpdateBookmarkLabel & RestyleBookSpan
    let updated_label = BookmarkLabel::parse("Updated".into()).unwrap();
    assert!(matches!(
        w.apply_and_fold(&cas, &env(16, 30, hlc(30, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b1, bookmark_id: bm1, label: Some(updated_label.clone()),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.bookmarks[&bm1].label.as_ref(), Some(&updated_label));
    assert_eq!(w.snapshot.bookmarks[&bm1].created_at, ts(20));
    assert_eq!(w.snapshot.bookmarks[&bm1].updated_at, ts(30));
    let before_stale_bm = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(17, 31, hlc(25, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b1, bookmark_id: bm1, label: None,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(171, 99, hlc(30, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b1, bookmark_id: bm1, label: None,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_stale_bm);
    // Higher HLC with older occurred_at (15 < 30) keeps updated_at monotonic at 30
    let label2 = BookmarkLabel::parse("Updated2".into()).unwrap();
    assert!(matches!(
        w.apply_and_fold(&cas, &env(172, 15, hlc(31, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b1, bookmark_id: bm1, label: Some(label2.clone()),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.bookmarks[&bm1].label.as_ref(), Some(&label2));
    assert_eq!(w.snapshot.bookmarks[&bm1].created_at, ts(20));
    assert_eq!(w.snapshot.bookmarks[&bm1].updated_at, ts(30));

    let underline = HighlightAppearance::Underline { color: HighlightColor::parse("#1122FF80".into()).unwrap() };
    assert!(matches!(
        w.apply_and_fold(&cas, &env(18, 32, hlc(32, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp1, appearance: underline.clone(),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.spans[&sp1].appearance, underline);
    assert_eq!(w.snapshot.spans[&sp1].created_at, ts(20));
    assert_eq!(w.snapshot.spans[&sp1].updated_at, ts(32));
    let before_stale_sp = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(19, 33, hlc(25, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp1, appearance: highlight_appearance("#AA000080"),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(191, 99, hlc(32, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp1, appearance: highlight_appearance("#AA000080"),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_stale_sp);
    // Higher HLC with older occurred_at (15 < 32) keeps updated_at monotonic at 32
    let wavy = HighlightAppearance::WavyUnderline { color: HighlightColor::parse("#22AA4480".into()).unwrap() };
    assert!(matches!(
        w.apply_and_fold(&cas, &env(192, 15, hlc(33, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp1, appearance: wavy.clone(),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.spans[&sp1].appearance, wavy);
    assert_eq!(w.snapshot.spans[&sp1].created_at, ts(20));
    assert_eq!(w.snapshot.spans[&sp1].updated_at, ts(32));

    // Row 14 DeleteBookmark -> State ① clears ONLY bm1 Annotation HLC (preserves sibling bm2/sp1/sp2) + duplicate DeleteWinsAbsorbed
    match w.apply_and_fold(&cas, &env(20, 40, hlc(40, 0, 1), LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm1 })) {
        AdjudicationOutcome::OrthogonalMerge(eff) => {
            assert!(eff.hlc_delta.cleared_scopes.contains(&AttrClearScope::Annotation {
                book_id: b1, annotation_id: AnnotationId::Bookmark(bm1),
            }));
        }
        other => panic!("expected OrthogonalMerge on DeleteBookmark, got {other:?}"),
    }
    assert!(!w.snapshot.bookmarks.contains_key(&bm1));
    assert_eq!(w.attr_hlc.get(AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm1 }), None);
    assert_eq!(w.attr_hlc.get(AttrKey::BookmarkLabel { book_id: b1, bookmark_id: bm1 }), None);
    assert_eq!(w.attr_hlc.get(AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm2 }), Some(hlc(21, 0, 1)), "sibling bookmark HLC must survive");
    assert_eq!(w.attr_hlc.get(AttrKey::BookmarkLabel { book_id: b1, bookmark_id: bm2 }), Some(hlc(21, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::SpanCreate { book_id: b1, span_id: sp1 }), Some(hlc(20, 0, 1)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(21, 45, hlc(45, 0, 1), LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w.tombstones.annotations.get(&(b1, AnnotationId::Bookmark(bm1))), Some(&hlc(45, 0, 1)));
    let before_dup_bm_le = w.clone();
    assert!(matches!(
        w.apply_and_fold(&cas, &env(33, 46, hlc(41, 0, 1), LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w, before_dup_bm_le, "duplicate DeleteBookmark with env.hlc < deleted_hlc must not alter state");
    assert!(matches!(
        w.apply_and_fold(&cas, &env(331, 47, hlc(45, 0, 1), LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w, before_dup_bm_le, "duplicate DeleteBookmark with env.hlc == deleted_hlc must not alter state");
    assert_eq!(w.tombstones.annotations.get(&(b1, AnnotationId::Bookmark(bm1))), Some(&hlc(45, 0, 1)));
    assert_eq!(
        w.apply_and_fold(&cas, &env(22, 50, hlc(50, 0, 1), LibraryCommand::UpdateBookmarkLabel {
            book_id: b1, bookmark_id: bm1, label: None,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );

    // Row 14 DeleteBookSpan -> State ① clears ONLY sp1 Annotation(Span) HLC (preserves sibling sp2/bm2) + duplicate DeleteWinsAbsorbed
    match w.apply_and_fold(&cas, &env(23, 42, hlc(42, 0, 1), LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp1 })) {
        AdjudicationOutcome::OrthogonalMerge(eff) => {
            assert!(eff.hlc_delta.cleared_scopes.contains(&AttrClearScope::Annotation {
                book_id: b1, annotation_id: AnnotationId::Span(sp1),
            }));
        }
        other => panic!("expected OrthogonalMerge on DeleteBookSpan, got {other:?}"),
    }
    assert!(!w.snapshot.spans.contains_key(&sp1));
    assert_eq!(w.attr_hlc.get(AttrKey::SpanCreate { book_id: b1, span_id: sp1 }), None);
    assert_eq!(w.attr_hlc.get(AttrKey::SpanAppearance { book_id: b1, span_id: sp1 }), None);
    assert_eq!(w.attr_hlc.get(AttrKey::SpanCreate { book_id: b1, span_id: sp2 }), Some(hlc(21, 0, 1)), "sibling span HLC must survive");
    assert_eq!(w.attr_hlc.get(AttrKey::SpanAppearance { book_id: b1, span_id: sp2 }), Some(hlc(21, 0, 1)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookmarkCreate { book_id: b1, bookmark_id: bm2 }), Some(hlc(21, 0, 1)));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(24, 46, hlc(46, 0, 1), LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w.tombstones.annotations.get(&(b1, AnnotationId::Span(sp1))), Some(&hlc(46, 0, 1)));
    let before_dup_sp_le = w.clone();
    assert!(matches!(
        w.apply_and_fold(&cas, &env(34, 47, hlc(43, 0, 1), LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w, before_dup_sp_le, "duplicate DeleteBookSpan with env.hlc < deleted_hlc must not alter state");
    assert!(matches!(
        w.apply_and_fold(&cas, &env(341, 48, hlc(46, 0, 1), LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp1 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, .. }
    ));
    assert_eq!(w, before_dup_sp_le, "duplicate DeleteBookSpan with env.hlc == deleted_hlc must not alter state");
    assert_eq!(w.tombstones.annotations.get(&(b1, AnnotationId::Span(sp1))), Some(&hlc(46, 0, 1)));
    assert_eq!(
        w.apply_and_fold(&cas, &env(25, 51, hlc(51, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp1, appearance: highlight_appearance("#FF000080"),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );

    // DeleteBook(b1) -> Add* returns State ③ BookPurged; Update/Restyle/DeleteBookmark/DeleteBookSpan hit Tombstone::Book -> State ② DeleteWinsAbsorbed
    assert!(matches!(
        w.apply_and_fold(&cas, &env(26, 60, hlc(60, 0, 1), LibraryCommand::DeleteBook { book_id: b1 })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(
        w.apply_and_fold(&cas, &env(27, 70, hlc(70, 0, 1), LibraryCommand::AddBookmark {
            bookmark_id: bookmark_id(3), book_id: b1, locator: pdf_bookmark_locator(9), progression: None, label: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::BookPurged { book_id: b1 })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(28, 70, hlc(70, 0, 1), LibraryCommand::AddBookSpan {
            span_id: span_id(3), book_id: b1,
            locator: epub_highlight_locator("ch3.xhtml", "epubcfi(/6/6,/1:0,/1:9)"),
            progression: None, quote: SpanQuote::parse("late".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::BookPurged { book_id: b1 })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(29, 75, hlc(75, 0, 1), LibraryCommand::UpdateBookmarkLabel { book_id: b1, bookmark_id: bm2, label: None })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(30, 75, hlc(75, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: b1, span_id: sp2, appearance: highlight_appearance("#FF000080"),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(31, 76, hlc(76, 0, 1), LibraryCommand::DeleteBookmark { book_id: b1, bookmark_id: bm2 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(32, 76, hlc(76, 0, 1), LibraryCommand::DeleteBookSpan { book_id: b1, span_id: sp2 })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
}
