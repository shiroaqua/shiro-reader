mod common;

use common::{
    InMemoryCas, KernelWorld, all_permutations, book_id, bookmark_id, env,
    epub_highlight_locator, fsize, hash, highlight_appearance, hlc, pdf_bookmark_locator, span_id,
    title, ts,
};
use proptest::prelude::*;
use shiro_domain::{
    AnnotationId, BookId, BookType, BookmarkLabel, BookmarkLocator, ContentHash, EpubPointCfi,
    EpubPointTarget, EpubResourcePath, FileSize, HighlightAppearance, HighlightColor,
    HighlightLocator, NormalizedRect, PageCount, PdfPageRects, PdfSelectionTarget, SectionKey,
    SpanQuote,
};
use shiro_protocol::{AttrKey, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind};

fn seed_book(cas: &InMemoryCas, id: BookId, h: ContentHash, bt: BookType, sz: FileSize) -> KernelWorld {
    let mut w = KernelWorld::default();
    let out = w.apply_and_fold(cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
        book_id: id, file_hash: h, book_type: bt, file_size: sz,
        page_count: PageCount::new(20), title: title("Annotated"), group_id: None,
    }));
    assert!(matches!(out, AdjudicationOutcome::OrthogonalMerge(_)));
    w
}

#[test]
fn colocated_independent_uuidv7_bookmarks_and_spans_coexist_without_overwrite() {
    let cas = InMemoryCas::default()
        .with_entry(hash(1), BookType::Epub, fsize(512))
        .with_entry(hash(2), BookType::Pdf, fsize(1024));
    let epub_b = book_id(1);
    let pdf_b = book_id(2);
    let mut w = seed_book(&cas, epub_b, hash(1), BookType::Epub, fsize(512));
    let add_pdf = w.apply_and_fold(&cas, &env(2, 11, hlc(11, 0, 2), LibraryCommand::AddBook {
        book_id: pdf_b, file_hash: hash(2), book_type: BookType::Pdf, file_size: fsize(1024),
        page_count: PageCount::new(20), title: title("Annotated PDF"), group_id: None,
    }));
    assert!(matches!(add_pdf, AdjudicationOutcome::OrthogonalMerge(_)));

    // 3 bookmarks on the exact same PDF locator + 3 on the exact same EPUB locator
    let same_pdf_loc = pdf_bookmark_locator(7);
    let same_epub_loc = BookmarkLocator::Epub {
        resource_path: EpubResourcePath::parse("ch1.xhtml".into()).unwrap(),
        fragment: None,
        target: EpubPointTarget::Cfi(EpubPointCfi::parse("epubcfi(/6/2!/4/2:0)".into()).unwrap()),
    };
    for i in 1u64..=3 {
        let id = u128::from(i);
        let out = w.apply_and_fold(&cas, &env(10 + id, 100, hlc(100 + i, 0, id), LibraryCommand::AddBookmark {
            bookmark_id: bookmark_id(id), book_id: pdf_b, locator: same_pdf_loc.clone(),
            progression: None, label: Some(BookmarkLabel::parse(format!("Note-{i}")).unwrap()),
        }));
        assert!(matches!(out, AdjudicationOutcome::OrthogonalMerge(_)));
    }
    for i in 4u64..=6 {
        let id = u128::from(i);
        let out = w.apply_and_fold(&cas, &env(10 + id, 100, hlc(100 + i, 0, id), LibraryCommand::AddBookmark {
            bookmark_id: bookmark_id(id), book_id: epub_b, locator: same_epub_loc.clone(),
            progression: None, label: (i == 4).then(|| BookmarkLabel::parse("EpubNote".into()).unwrap()),
        }));
        assert!(matches!(out, AdjudicationOutcome::OrthogonalMerge(_)));
    }
    assert_eq!(w.snapshot.bookmarks.len(), 6);

    // Deleting 1 PDF bookmark and 1 EPUB bookmark must not disturb co-located siblings
    for (seq, b, bm) in [(20u128, pdf_b, bookmark_id(1)), (21, epub_b, bookmark_id(5))] {
        let out = w.apply_and_fold(&cas, &env(seq, 200, hlc(200, 0, seq), LibraryCommand::DeleteBookmark {
            book_id: b, bookmark_id: bm,
        }));
        assert!(matches!(out, AdjudicationOutcome::OrthogonalMerge(_)));
    }
    assert_eq!(w.snapshot.bookmarks.len(), 4);
    assert!(!w.snapshot.bookmarks.contains_key(&bookmark_id(1)));
    assert!(!w.snapshot.bookmarks.contains_key(&bookmark_id(5)));
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(2)].locator, same_pdf_loc);
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(2)].label, Some(BookmarkLabel::parse("Note-2".into()).unwrap()));
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(2)].created_at, ts(100));
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(2)].updated_at, ts(100));
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(3)].locator, same_pdf_loc);
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(4)].locator, same_epub_loc);
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(6)].locator, same_epub_loc);

    // Bookmark update advances updated_at monotonically while preserving created_at (and never regresses on older occurred_at)
    assert!(matches!(
        w.apply_and_fold(&cas, &env(22, 220, hlc(220, 0, 2), LibraryCommand::UpdateBookmarkLabel {
            book_id: pdf_b, bookmark_id: bookmark_id(2), label: Some(BookmarkLabel::parse("Note-2b".into()).unwrap()),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(2)].created_at, ts(100));
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(2)].updated_at, ts(220));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(23, 120, hlc(225, 0, 2), LibraryCommand::UpdateBookmarkLabel {
            book_id: pdf_b, bookmark_id: bookmark_id(2), label: Some(BookmarkLabel::parse("Note-2c".into()).unwrap()),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(2)].created_at, ts(100));
    assert_eq!(w.snapshot.bookmarks[&bookmark_id(2)].updated_at, ts(220));

    // 3 exact-same + 1 overlapping + 1 nested EPUB HighlightLocator spans with identical quote & appearance
    let ch1_path = EpubResourcePath::parse("ch1.xhtml".into()).unwrap();
    let same_hl = epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:12)");
    let locators = [
        same_hl.clone(),
        same_hl.clone(),
        same_hl,
        epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:4,/1:18)"),
        epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:2,/1:8)"),
    ];
    let quote = SpanQuote::parse("exact same quote".into()).unwrap();
    let app = highlight_appearance("#FFEE0080");
    for (idx, loc) in locators.iter().enumerate() {
        let i = (idx as u64) + 1;
        let id = u128::from(i);
        let out = w.apply_and_fold(&cas, &env(30 + id, 150, hlc(150 + i, 0, id), LibraryCommand::AddBookSpan {
            span_id: span_id(id), book_id: epub_b, locator: loc.clone(),
            progression: None, quote: quote.clone(), appearance: app.clone(),
        }));
        assert!(matches!(out, AdjudicationOutcome::OrthogonalMerge(_)));
    }
    assert_eq!(w.snapshot.spans.len(), 5);

    let del_sp = w.apply_and_fold(&cas, &env(40, 250, hlc(250, 0, 1), LibraryCommand::DeleteBookSpan {
        book_id: epub_b, span_id: span_id(2),
    }));
    assert!(matches!(del_sp, AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w.snapshot.spans.len(), 4);
    assert!(!w.snapshot.spans.contains_key(&span_id(2)));
    for (kept, expected_loc) in [(1u128, &locators[0]), (3, &locators[2]), (4, &locators[3]), (5, &locators[4])] {
        let snap = &w.snapshot.spans[&span_id(kept)];
        assert_eq!(&snap.locator, expected_loc);
        assert_eq!(snap.quote, quote);
        assert_eq!(snap.appearance, app);
        assert_eq!(snap.section_keys, vec![SectionKey::Epub(ch1_path.clone())]);
        assert_eq!(snap.created_at, ts(150));
        assert_eq!(snap.updated_at, ts(150));
    }

    // Restyle span advances updated_at monotonically without changing created_at (and never regresses on older occurred_at)
    assert!(matches!(
        w.apply_and_fold(&cas, &env(41, 260, hlc(260, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: epub_b, span_id: span_id(1), appearance: highlight_appearance("#00FF0080"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.spans[&span_id(1)].created_at, ts(150));
    assert_eq!(w.snapshot.spans[&span_id(1)].updated_at, ts(260));
    assert!(matches!(
        w.apply_and_fold(&cas, &env(42, 120, hlc(265, 0, 1), LibraryCommand::RestyleBookSpan {
            book_id: epub_b, span_id: span_id(1), appearance: highlight_appearance("#0000FF80"),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.spans[&span_id(1)].created_at, ts(150));
    assert_eq!(w.snapshot.spans[&span_id(1)].updated_at, ts(260));

    // PDF HighlightLocator::Pdf spans: single-page, overlapping same-page coexistence, and multi-page deduplicated sorted section_keys
    let r1 = NormalizedRect::try_new(0.1, 0.2, 0.4, 0.08).unwrap();
    let r2 = NormalizedRect::try_new(0.15, 0.22, 0.35, 0.08).unwrap();
    let pdf_single_a = HighlightLocator::Pdf {
        selection: PdfSelectionTarget {
            pages: vec![PdfPageRects { page_index: 3, rects: vec![r1, r2] }],
        },
    };
    let pdf_single_overlap = HighlightLocator::Pdf {
        selection: PdfSelectionTarget {
            pages: vec![PdfPageRects { page_index: 3, rects: vec![r2] }],
        },
    };
    let pdf_multi_unordered = HighlightLocator::Pdf {
        selection: PdfSelectionTarget {
            pages: vec![
                PdfPageRects { page_index: 7, rects: vec![r1] },
                PdfPageRects { page_index: 2, rects: vec![r1] },
                PdfPageRects { page_index: 7, rects: vec![r2] },
                PdfPageRects { page_index: 4, rects: vec![r1] },
            ],
        },
    };
    for (seq, sid, loc, expected_keys) in [
        (50u128, span_id(101), pdf_single_a, vec![SectionKey::Pdf(3)]),
        (51, span_id(102), pdf_single_overlap, vec![SectionKey::Pdf(3)]),
        (52, span_id(103), pdf_multi_unordered, vec![SectionKey::Pdf(2), SectionKey::Pdf(4), SectionKey::Pdf(7)]),
    ] {
        assert!(matches!(
            w.apply_and_fold(&cas, &env(seq, 160, hlc(160 + seq as u64, 0, 1), LibraryCommand::AddBookSpan {
                span_id: sid, book_id: pdf_b, locator: loc,
                progression: None, quote: SpanQuote::parse("pdf-quote".into()).unwrap(), appearance: app.clone(),
            })),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        let pdf_snap = &w.snapshot.spans[&sid];
        assert_eq!(pdf_snap.section_keys, expected_keys);
        assert_eq!(pdf_snap.created_at, ts(160));
        assert_eq!(pdf_snap.updated_at, ts(160));
    }
    // Overlapping PDF spans on page 3 coexist orthogonally under independent UUIDv7 SpanIds
    assert!(w.snapshot.spans.contains_key(&span_id(101)));
    assert!(w.snapshot.spans.contains_key(&span_id(102)));
    assert!(w.snapshot.spans.contains_key(&span_id(103)));
}

#[test]
fn delete_wins_suppresses_lower_equal_and_strictly_higher_hlc_updates() {
    let cas = InMemoryCas::default().with_entry(hash(1), BookType::Epub, fsize(512));
    let b = book_id(1);
    let bm = bookmark_id(1);
    let sp = span_id(1);
    let expected_del = hlc(700, 0, 5);

    // Bookmark: HLC <, ==, and > delete HLC across all 5! = 120 permutations
    let mut base_bm = seed_book(&cas, b, hash(1), BookType::Epub, fsize(512));
    let add_bm = base_bm.apply_and_fold(&cas, &env(2, 20, hlc(20, 0, 1), LibraryCommand::AddBookmark {
        bookmark_id: bm, book_id: b, progression: None,
        locator: BookmarkLocator::Epub {
            resource_path: EpubResourcePath::parse("ch1.xhtml".into()).unwrap(),
            fragment: None,
            target: EpubPointTarget::Cfi(EpubPointCfi::parse("epubcfi(/6/2!/4/2:0)".into()).unwrap()),
        },
        label: Some(BookmarkLabel::parse("Init".into()).unwrap()),
    }));
    assert!(matches!(add_bm, AdjudicationOutcome::OrthogonalMerge(_)));
    let bm_ops = vec![
        env(10, 100, hlc(100, 0, 2), LibraryCommand::UpdateBookmarkLabel {
            book_id: b, bookmark_id: bm, label: Some(BookmarkLabel::parse("Low".into()).unwrap()),
        }),
        env(11, 500, hlc(500, 0, 4), LibraryCommand::UpdateBookmarkLabel {
            book_id: b, bookmark_id: bm, label: Some(BookmarkLabel::parse("Eq".into()).unwrap()),
        }),
        env(12, 9_999, hlc(9_999, 0, 9), LibraryCommand::UpdateBookmarkLabel {
            book_id: b, bookmark_id: bm, label: Some(BookmarkLabel::parse("High".into()).unwrap()),
        }),
        env(13, 500, hlc(500, 0, 4), LibraryCommand::DeleteBookmark { book_id: b, bookmark_id: bm }),
        env(14, 700, hlc(700, 0, 5), LibraryCommand::DeleteBookmark { book_id: b, bookmark_id: bm }),
    ];
    let mut ref_bm: Option<KernelWorld> = None;
    for perm in all_permutations(&bm_ops) {
        let mut w = base_bm.replay_sequence(&cas, &perm);
        assert!(!w.snapshot.bookmarks.contains_key(&bm), "zombie bookmark resurrection");
        assert_eq!(w.tombstones.annotations.get(&(b, AnnotationId::Bookmark(bm))), Some(&expected_del));
        assert_eq!(w.attr_hlc.get(AttrKey::BookmarkCreate { book_id: b, bookmark_id: bm }), None);
        assert_eq!(w.attr_hlc.get(AttrKey::BookmarkLabel { book_id: b, bookmark_id: bm }), None);
        if let Some(ref first) = ref_bm {
            assert_eq!(&w, first);
        } else {
            let late = w.apply_and_fold(&cas, &env(99, 99_999, hlc(99_999, 0, 9), LibraryCommand::UpdateBookmarkLabel {
                book_id: b, bookmark_id: bm, label: Some(BookmarkLabel::parse("Zombie".into()).unwrap()),
            }));
            assert_eq!(late, AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None,
            });
            ref_bm = Some(w);
        }
    }

    // BookSpan: HLC <, ==, and > delete HLC across all 5! = 120 permutations
    let mut base_sp = seed_book(&cas, b, hash(1), BookType::Epub, fsize(512));
    let add_sp = base_sp.apply_and_fold(&cas, &env(2, 20, hlc(20, 0, 1), LibraryCommand::AddBookSpan {
        span_id: sp, book_id: b, locator: epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:5)"),
        progression: None, quote: SpanQuote::parse("q".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
    }));
    assert!(matches!(add_sp, AdjudicationOutcome::OrthogonalMerge(_)));
    let wavy = HighlightAppearance::WavyUnderline { color: HighlightColor::parse("#FF223380".into()).unwrap() };
    let sp_ops = vec![
        env(20, 100, hlc(100, 0, 2), LibraryCommand::RestyleBookSpan { book_id: b, span_id: sp, appearance: wavy.clone() }),
        env(21, 500, hlc(500, 0, 4), LibraryCommand::RestyleBookSpan {
            book_id: b, span_id: sp, appearance: HighlightAppearance::Strikethrough { color: None },
        }),
        env(22, 9_999, hlc(9_999, 0, 9), LibraryCommand::RestyleBookSpan {
            book_id: b, span_id: sp, appearance: highlight_appearance("#11223380"),
        }),
        env(23, 500, hlc(500, 0, 4), LibraryCommand::DeleteBookSpan { book_id: b, span_id: sp }),
        env(24, 700, hlc(700, 0, 5), LibraryCommand::DeleteBookSpan { book_id: b, span_id: sp }),
    ];
    let mut ref_sp: Option<KernelWorld> = None;
    for perm in all_permutations(&sp_ops) {
        let mut w = base_sp.replay_sequence(&cas, &perm);
        assert!(!w.snapshot.spans.contains_key(&sp), "zombie span resurrection");
        assert_eq!(w.tombstones.annotations.get(&(b, AnnotationId::Span(sp))), Some(&expected_del));
        assert_eq!(w.attr_hlc.get(AttrKey::SpanCreate { book_id: b, span_id: sp }), None);
        assert_eq!(w.attr_hlc.get(AttrKey::SpanAppearance { book_id: b, span_id: sp }), None);
        if let Some(ref first) = ref_sp {
            assert_eq!(&w, first);
        } else {
            let late = w.apply_and_fold(&cas, &env(99, 99_999, hlc(99_999, 0, 9), LibraryCommand::RestyleBookSpan {
                book_id: b, span_id: sp, appearance: wavy.clone(),
            }));
            assert_eq!(late, AdjudicationOutcome::SemanticReconciliation {
                kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None,
            });
            ref_sp = Some(w);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn prop_bookmark_and_span_delete_wins_across_all_permutations_even_against_higher_hlc_updates(
        upd1_wall in 50u64..10_000,
        upd2_wall in 50u64..10_000,
        del1_wall in 50u64..10_000,
        del2_wall in 50u64..10_000,
    ) {
        let cas = InMemoryCas::default()
            .with_entry(hash(1), BookType::Epub, fsize(512))
            .with_entry(hash(2), BookType::Pdf, fsize(1024));
        let (epub_b, pdf_b, bm, sp) = (book_id(1), book_id(2), bookmark_id(1), span_id(1));

        // A) Bookmark Delete-Wins across all 4! = 24 permutations
        let mut base_bm = seed_book(&cas, pdf_b, hash(2), BookType::Pdf, fsize(1024));
        let add_bm = base_bm.apply_and_fold(&cas, &env(2, 20, hlc(20, 0, 1), LibraryCommand::AddBookmark {
            bookmark_id: bm, book_id: pdf_b, locator: pdf_bookmark_locator(1),
            progression: None, label: Some(BookmarkLabel::parse("Init".into()).unwrap()),
        }));
        prop_assert!(matches!(add_bm, AdjudicationOutcome::OrthogonalMerge(_)));
        let bm_ops = vec![
            env(10, 500, hlc(upd1_wall, 0, 2), LibraryCommand::UpdateBookmarkLabel {
                book_id: pdf_b, bookmark_id: bm, label: Some(BookmarkLabel::parse("EditA".into()).unwrap()),
            }),
            env(11, 510, hlc(upd2_wall, 0, 3), LibraryCommand::UpdateBookmarkLabel {
                book_id: pdf_b, bookmark_id: bm, label: None,
            }),
            env(12, 520, hlc(del1_wall, 0, 4), LibraryCommand::DeleteBookmark { book_id: pdf_b, bookmark_id: bm }),
            env(13, 530, hlc(del2_wall, 0, 5), LibraryCommand::DeleteBookmark { book_id: pdf_b, bookmark_id: bm }),
        ];
        let expected_del_bm = hlc(del1_wall, 0, 4).max(hlc(del2_wall, 0, 5));
        let mut first_bm: Option<KernelWorld> = None;
        for perm in all_permutations(&bm_ops) {
            let final_w = base_bm.replay_sequence(&cas, &perm);
            prop_assert!(!final_w.snapshot.bookmarks.contains_key(&bm), "zombie bookmark resurrection!");
            prop_assert_eq!(final_w.tombstones.annotations.get(&(pdf_b, AnnotationId::Bookmark(bm))), Some(&expected_del_bm));
            prop_assert_eq!(final_w.attr_hlc.get(AttrKey::BookmarkCreate { book_id: pdf_b, bookmark_id: bm }), None);
            prop_assert_eq!(final_w.attr_hlc.get(AttrKey::BookmarkLabel { book_id: pdf_b, bookmark_id: bm }), None);
            if let Some(ref expected) = first_bm { prop_assert_eq!(&final_w, expected); } else { first_bm = Some(final_w); }
        }

        // B) BookSpan Delete-Wins across all 4! = 24 permutations
        let mut base_sp = seed_book(&cas, epub_b, hash(1), BookType::Epub, fsize(512));
        let add_sp = base_sp.apply_and_fold(&cas, &env(2, 20, hlc(20, 0, 1), LibraryCommand::AddBookSpan {
            span_id: sp, book_id: epub_b, locator: epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:5)"),
            progression: None, quote: SpanQuote::parse("q".into()).unwrap(), appearance: highlight_appearance("#FFEE0080"),
        }));
        prop_assert!(matches!(add_sp, AdjudicationOutcome::OrthogonalMerge(_)));
        let wavy = HighlightAppearance::WavyUnderline { color: HighlightColor::parse("#FF223380".into()).unwrap() };
        let sp_ops = vec![
            env(20, 500, hlc(upd1_wall, 0, 2), LibraryCommand::RestyleBookSpan { book_id: epub_b, span_id: sp, appearance: wavy }),
            env(21, 510, hlc(upd2_wall, 0, 3), LibraryCommand::RestyleBookSpan {
                book_id: epub_b, span_id: sp, appearance: HighlightAppearance::Strikethrough { color: None },
            }),
            env(22, 520, hlc(del1_wall, 0, 4), LibraryCommand::DeleteBookSpan { book_id: epub_b, span_id: sp }),
            env(23, 530, hlc(del2_wall, 0, 5), LibraryCommand::DeleteBookSpan { book_id: epub_b, span_id: sp }),
        ];
        let expected_del_sp = hlc(del1_wall, 0, 4).max(hlc(del2_wall, 0, 5));
        let mut first_sp: Option<KernelWorld> = None;
        for perm in all_permutations(&sp_ops) {
            let final_w = base_sp.replay_sequence(&cas, &perm);
            prop_assert!(!final_w.snapshot.spans.contains_key(&sp), "zombie span resurrection!");
            prop_assert_eq!(final_w.tombstones.annotations.get(&(epub_b, AnnotationId::Span(sp))), Some(&expected_del_sp));
            prop_assert_eq!(final_w.attr_hlc.get(AttrKey::SpanCreate { book_id: epub_b, span_id: sp }), None);
            prop_assert_eq!(final_w.attr_hlc.get(AttrKey::SpanAppearance { book_id: epub_b, span_id: sp }), None);
            if let Some(ref expected) = first_sp { prop_assert_eq!(&final_w, expected); } else { first_sp = Some(final_w); }
        }
    }
}
