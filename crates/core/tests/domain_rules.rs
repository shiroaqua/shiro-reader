use uuid::Uuid;

use shiro_core::domain::library::{
    book::{
        entity::{Book, BookFields, Bookmark, BookmarkFields},
        errors::{BookDomainError, BookMetadataDomainError, BookmarkDomainError},
        locator::{
            BookAnchor, BookProgression, BookmarkLocator, EpubAnchor, EpubCfi, EpubFragment,
            EpubNavTarget, EpubPointCfi, EpubPointTarget, EpubRangeCfi, EpubResourcePath,
            HighlightLocator, NavigationLocator, NormalizedRect, PdfAnchor, PdfDestination,
            PdfPageRects, PdfSelectionTarget, ReadingUnitOffset, SectionKey,
        },
        navigation::{BookNavigation, ReadingUnitDraft, TocEntryDraft},
        value_objects::{
            BookAuthor, BookDescription, BookHash, BookId, BookIdentifier,
            BookIdentifierScheme, BookLanguage, BookPublishedDate, BookPublisher, BookStatus,
            BookSubtitle, BookSyncState, BookTitle, BookType, BookmarkId, BookmarkLabel,
            MAX_BOOKMARK_LABEL_CHARS, MAX_BOOK_AUTHORS, TocEntryFlags,
        },
    },
    group::{
        entity::{BookGroup, BookGroupFields},
        errors::GroupDomainError,
        tree::GroupTree,
        value_objects::{GroupId, GroupName, GroupStatus},
    },
    span::{
        entity::{BookSpan, BookSpanFields},
        errors::BookSpanDomainError,
        value_objects::{
            BookSpanId, HighlightAppearance, HighlightColor, HighlightStyle,
            MAX_SPAN_QUOTE_CHARS, SpanQuote,
        },
    },
    tag::{
        entity::TagDefinition,
        errors::TagDomainError,
        tree::TagTree,
        value_objects::{TagColor, TagId, TagName, TagUndefineStrategy, TagValueRule},
    },
};

#[test]
fn book_lifecycle_tracks_dirty_fields_and_enforces_state_invariants() {
    let hash = blake3::hash(b"sample-book-bytes");
    let mut book = Book::new(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Initial Title").unwrap(),
        BookHash::new(hash),
        BookType::EPUB,
        4096,
        BookSyncState::LocalOnly,
        None,
    );
    assert_eq!(book.status(), BookStatus::Active);
    assert_eq!(book.book_type(), BookType::EPUB);
    assert_eq!(book.file_size(), 4096);
    assert_eq!(book.sync_state(), BookSyncState::LocalOnly);

    // Renaming to the same title is rejected.
    assert_eq!(
        book.rename(BookTitle::parse("Initial Title").unwrap())
            .unwrap_err(),
        BookDomainError::TitleUnchanged
    );

    // Renaming updates only TITLE and UPDATED_AT.
    let change = book
        .rename(BookTitle::parse("Renamed Title").unwrap())
        .unwrap();
    assert_eq!(change.fields(), BookFields::TITLE | BookFields::UPDATED_AT);
    assert_eq!(change.entity().title().as_str(), "Renamed Title");

    // Restoring an active book fails.
    assert_eq!(
        book.restore(BookTitle::parse("Renamed Title").unwrap(), None)
            .unwrap_err(),
        BookDomainError::NotArchived
    );

    // Archiving flips status and tracks ARCHIVED_AT | ARCHIVED_ROOT_GROUP_ID | UPDATED_AT.
    let archive_change = book.archive().unwrap();
    assert_eq!(
        archive_change.fields(),
        BookFields::ARCHIVED_AT | BookFields::ARCHIVED_ROOT_GROUP_ID | BookFields::UPDATED_AT
    );
    assert!(matches!(book.status(), BookStatus::Archived { .. }));
    assert_eq!(
        book.archive().unwrap_err(),
        BookDomainError::AlreadyArchived
    );
    assert_eq!(
        book.rename(BookTitle::parse("Another").unwrap())
            .unwrap_err(),
        BookDomainError::AlreadyArchived
    );

    // Restoring with a conflict-resolved title marks TITLE as dirty too.
    let restore_change = book
        .restore(BookTitle::parse("Renamed Title (1)").unwrap(), None)
        .unwrap();
    assert_eq!(
        restore_change.fields(),
        BookFields::ARCHIVED_AT | BookFields::UPDATED_AT | BookFields::TITLE
    );
    assert_eq!(book.status(), BookStatus::Active);

    // Entity inner round-trip via reconstruct preserves every field without any ORM coupling.
    let cloned = book.clone();
    let inner = book.into_inner();
    let reconstructed = Book::reconstruct(
        inner.id,
        inner.title,
        inner.hash,
        inner.book_type,
        inner.file_size,
        inner.sync_state,
        inner.group_id,
        inner.created_at,
        inner.updated_at,
        inner.archived_at,
        inner.archived_root_group_id,
    );
    assert_eq!(reconstructed, cloned);
}

#[test]
fn tag_value_objects_validate_names_colors_and_regex_rules() {
    assert!(TagName::parse("tag.custom").is_ok());
    assert!(TagName::parse("文学2026").is_ok());
    assert_eq!(TagName::parse("").unwrap_err(), TagDomainError::MissingName);
    assert_eq!(
        TagName::parse("bad name").unwrap_err(),
        TagDomainError::InvalidNameFormat
    );

    assert!(TagColor::parse("#1a2B3c").is_ok());
    assert_eq!(
        TagColor::parse("#fff").unwrap_err(),
        TagDomainError::InvalidColor
    );
    assert_eq!(
        TagColor::parse("1234567").unwrap_err(),
        TagDomainError::InvalidColor
    );

    // Value regex cannot be set when allows_value is false.
    assert_eq!(
        TagValueRule::new(false, Some("^[0-9]+$".to_owned())).unwrap_err(),
        TagDomainError::ValueRegexNotAllowed
    );

    let flag_rule = TagValueRule::new(false, None).unwrap();
    assert!(flag_rule.validate(None).is_ok());
    assert_eq!(
        flag_rule.validate(Some("unexpected")).unwrap_err(),
        TagDomainError::ValueNotAllowed
    );

    // Trailing comment inside (?x) regex is handled safely.
    let regex_rule =
        TagValueRule::new(true, Some("(?x) [0-9]{4} # four-digit year".to_owned())).unwrap();
    assert!(regex_rule.validate(Some("2026")).is_ok());
    assert_eq!(
        regex_rule.validate(Some("2026-extra")).unwrap_err(),
        TagDomainError::ValueRegexMismatch
    );
    assert_eq!(
        regex_rule.validate(Some("")).unwrap_err(),
        TagDomainError::ValueRequired
    );
    assert_eq!(
        TagValueRule::new(true, Some("[unclosed".to_owned())).unwrap_err(),
        TagDomainError::InvalidValueRegex
    );
}

#[test]
fn tag_tree_rejects_cycles_and_plans_cascade_and_promote_deletes() {
    let color = TagColor::parse("#336699").unwrap();
    let rule = TagValueRule::new(false, None).unwrap();

    let root = TagDefinition::new(
        TagId::from_uuid(Uuid::now_v7()),
        TagName::parse("Root").unwrap(),
        None,
        color.clone(),
        rule.clone(),
    )
    .unwrap();
    let child = TagDefinition::new(
        TagId::from_uuid(Uuid::now_v7()),
        TagName::parse("Child").unwrap(),
        Some(root.id().clone()),
        color.clone(),
        rule.clone(),
    )
    .unwrap();
    let grandchild = TagDefinition::new(
        TagId::from_uuid(Uuid::now_v7()),
        TagName::parse("Grandchild").unwrap(),
        Some(child.id().clone()),
        color,
        rule,
    )
    .unwrap();

    let root_id = root.id().clone();
    let child_id = child.id().clone();
    let grandchild_id = grandchild.id().clone();

    let tree = TagTree::new(vec![root, child, grandchild]).unwrap();

    // Moving root under its own descendant is rejected as a cycle.
    assert_eq!(
        tree.plan_move(&root_id, Some(&grandchild_id)).unwrap_err(),
        TagDomainError::InvalidMove
    );
    // Moving to current parent is a no-op invalid move.
    assert_eq!(
        tree.plan_move(&child_id, Some(&root_id)).unwrap_err(),
        TagDomainError::InvalidMove
    );
    // Moving grandchild directly under root succeeds.
    let planned_move = tree.plan_move(&grandchild_id, Some(&root_id)).unwrap();
    assert_eq!(planned_move.id(), &grandchild_id);
    assert_eq!(planned_move.parent_id(), Some(&root_id));

    // Cascade undefine emits descendants before ancestors.
    let cascade = tree
        .plan_undefine(&root_id, TagUndefineStrategy::Cascade)
        .unwrap();
    assert_eq!(
        cascade.removed_ids(),
        &[grandchild_id.clone(), child_id.clone(), root_id.clone()]
    );
    assert!(cascade.promoted_children().is_empty());

    // Promote undefine re-parents direct children to the removed node's parent.
    let promote = tree
        .plan_undefine(&child_id, TagUndefineStrategy::Promote)
        .unwrap();
    assert_eq!(promote.removed_ids(), &[child_id]);
    assert_eq!(promote.promoted_children().len(), 1);
    assert_eq!(promote.promoted_children()[0].id(), &grandchild_id);
    assert_eq!(promote.promoted_children()[0].parent_id(), Some(&root_id));
}

#[test]
fn book_navigation_builds_invariants_and_queries() {
    let empty = BookNavigation::empty();
    assert!(empty.is_empty());
    assert!(empty.toc().is_empty());
    assert!(empty.reading_units().is_empty());
    assert_eq!(empty.total_weight(), 0);
    assert_eq!(empty.progression_at(0, ReadingUnitOffset::ZERO), None);
    assert_eq!(empty.active_toc_index(0, ReadingUnitOffset::ZERO), None);

    let href_cover = EpubResourcePath::normalize("/EPUB/../EPUB/cover.xhtml").unwrap();
    assert_eq!(href_cover.as_str(), "EPUB/cover.xhtml");
    let href_ch1 = EpubResourcePath::parse("EPUB/Text/ch1.xhtml").unwrap();
    let href_ch2 = EpubResourcePath::parse("EPUB/Text/ch2.xhtml").unwrap();

    let nav = BookNavigation::build(
        vec![
            TocEntryDraft {
                title: "  Part\tOne \n Overview ".to_owned(),
                locator: None, // pure grouping node
                unit_offset: ReadingUnitOffset::ZERO,
                flags: TocEntryFlags::DEFAULT_COLLAPSED,
                children: vec![
                    TocEntryDraft {
                        title: "Chapter 1".to_owned(),
                        locator: Some(
                            NavigationLocator::epub(
                                Some(1),
                                href_ch1.clone(),
                                EpubNavTarget::Fragment(EpubFragment::parse("intro").unwrap()),
                            )
                            .unwrap(),
                        ),
                        unit_offset: ReadingUnitOffset::ZERO,
                        flags: TocEntryFlags::empty(),
                        children: vec![TocEntryDraft {
                            title: "Section 1.1".to_owned(),
                            locator: Some(
                                NavigationLocator::epub(
                                    Some(1),
                                    href_ch1,
                                    EpubNavTarget::Cfi(
                                        EpubPointCfi::parse("epubcfi(/6/4!/4/2)").unwrap(),
                                    ),
                                )
                                .unwrap(),
                            ),
                            unit_offset: ReadingUnitOffset::new(0.5).unwrap(),
                            flags: TocEntryFlags::empty(),
                            children: vec![],
                        }],
                    },
                    TocEntryDraft {
                        title: "Chapter 2".to_owned(),
                        locator: Some(
                            NavigationLocator::epub(Some(2), href_ch2, EpubNavTarget::Start)
                                .unwrap(),
                        ),
                        unit_offset: ReadingUnitOffset::ZERO,
                        flags: TocEntryFlags::empty(),
                        children: vec![],
                    },
                ],
            },
            TocEntryDraft {
                title: "External Reference".to_owned(),
                locator: None,
                unit_offset: ReadingUnitOffset::ZERO,
                flags: TocEntryFlags::EXTERNAL_LINK,
                children: vec![],
            },
        ],
        vec![
            ReadingUnitDraft {
                is_linear: false,
                weight: 999,
                display_label: Some("  EPUB/cover.xhtml ".to_owned()),
            },
            ReadingUnitDraft {
                is_linear: true,
                weight: 100,
                display_label: Some("EPUB/Text/ch1.xhtml".to_owned()),
            },
            ReadingUnitDraft {
                is_linear: true,
                weight: 300,
                display_label: Some("   ".to_owned()),
            },
        ],
    )
    .unwrap();

    assert!(!nav.is_empty());
    assert_eq!(nav.total_weight(), 400);
    assert_eq!(nav.reading_units().len(), 3);
    assert_eq!(nav.reading_units()[0].index(), 0);
    assert!(!nav.reading_units()[0].is_linear());
    assert_eq!(nav.reading_units()[0].cumulative_weight(), 0);
    assert_eq!(
        nav.reading_units()[0].display_label(),
        Some("EPUB/cover.xhtml")
    );
    assert_eq!(nav.reading_units()[1].cumulative_weight(), 0);
    assert_eq!(nav.reading_units()[2].cumulative_weight(), 100);
    assert_eq!(nav.reading_units()[2].display_label(), None);

    // Pre-order TOC: [0: Part One, 1: Ch1, 2: Sec 1.1, 3: Ch2, 4: External]
    assert_eq!(nav.toc().len(), 5);
    assert_eq!(nav.toc()[0].title(), "Part One Overview");
    assert_eq!(nav.toc()[0].parent(), None);
    assert_eq!(nav.toc()[0].depth(), 0);
    assert_eq!(nav.toc()[0].subtree_end(), 4);
    assert_eq!(nav.toc()[0].flags(), TocEntryFlags::DEFAULT_COLLAPSED);
    assert_eq!(nav.toc()[0].start_progression(), None);

    assert_eq!(nav.toc()[1].parent(), Some(0));
    assert_eq!(nav.toc()[1].depth(), 1);
    assert_eq!(nav.toc()[1].subtree_end(), 3);
    assert_eq!(nav.toc()[1].unit_index(), Some(1));
    assert_eq!(nav.toc()[1].start_progression(), Some(BookProgression::ZERO));

    assert_eq!(nav.toc()[2].parent(), Some(1));
    assert_eq!(nav.toc()[2].depth(), 2);
    assert_eq!(nav.toc()[2].subtree_end(), 3);
    assert_eq!(
        nav.toc()[2].start_progression().unwrap().value(),
        50.0 / 400.0
    );

    assert_eq!(nav.toc()[3].parent(), Some(0));
    assert_eq!(nav.toc()[3].depth(), 1);
    assert_eq!(nav.toc()[3].subtree_end(), 4);
    assert_eq!(
        nav.toc()[3].start_progression().unwrap().value(),
        100.0 / 400.0
    );

    assert_eq!(nav.toc()[4].parent(), None);
    assert_eq!(nav.toc()[4].flags(), TocEntryFlags::EXTERNAL_LINK);

    // children_of & subtree
    let root_children: Vec<_> = nav
        .children_of(None)
        .map(|(idx, node)| (idx, node.title()))
        .collect();
    assert_eq!(
        root_children,
        vec![(0, "Part One Overview"), (4, "External Reference")]
    );
    let part_children: Vec<_> = nav
        .children_of(Some(0))
        .map(|(idx, node)| (idx, node.title()))
        .collect();
    assert_eq!(part_children, vec![(1, "Chapter 1"), (3, "Chapter 2")]);
    assert_eq!(nav.subtree(1).unwrap().len(), 2);

    // progression_at & active_toc_index
    assert_eq!(nav.progression_at(0, ReadingUnitOffset::ZERO), None);
    assert_eq!(
        nav.progression_at(2, ReadingUnitOffset::new(0.5).unwrap())
            .unwrap()
            .value(),
        250.0 / 400.0
    );
    assert_eq!(nav.active_toc_index(0, ReadingUnitOffset::ZERO), None);
    assert_eq!(
        nav.active_toc_index(1, ReadingUnitOffset::new(0.25).unwrap()),
        Some(1)
    );
    assert_eq!(
        nav.active_toc_index(1, ReadingUnitOffset::new(0.5).unwrap()),
        Some(2)
    );
    assert_eq!(
        nav.active_toc_index(2, ReadingUnitOffset::new(0.9).unwrap()),
        Some(3)
    );
}

#[test]
fn book_navigation_validates_value_objects_and_unit_bounds() {
    assert_eq!(
        ReadingUnitOffset::new(-0.01).unwrap_err(),
        BookDomainError::InvalidReadingUnitOffset
    );
    assert_eq!(
        ReadingUnitOffset::new(1.01).unwrap_err(),
        BookDomainError::InvalidReadingUnitOffset
    );
    assert_eq!(
        ReadingUnitOffset::new(f32::NAN).unwrap_err(),
        BookDomainError::InvalidReadingUnitOffset
    );
    assert_eq!(ReadingUnitOffset::clamped(f32::INFINITY), None);
    assert_eq!(
        ReadingUnitOffset::clamped(1.5),
        Some(ReadingUnitOffset::ONE)
    );

    assert_eq!(
        BookProgression::new(-0.1).unwrap_err(),
        BookDomainError::InvalidBookProgression
    );
    assert_eq!(
        BookProgression::new(1.1).unwrap_err(),
        BookDomainError::InvalidBookProgression
    );
    assert_eq!(BookProgression::clamped(f64::NAN), None);

    assert_eq!(
        EpubResourcePath::parse("/leading.xhtml").unwrap_err(),
        BookDomainError::InvalidEpubResourcePath
    );
    assert_eq!(
        EpubResourcePath::parse("OEBPS/../ch1.xhtml").unwrap_err(),
        BookDomainError::InvalidEpubResourcePath
    );
    assert_eq!(
        EpubResourcePath::normalize("../../escape.xhtml").unwrap_err(),
        BookDomainError::InvalidEpubResourcePath
    );
    assert_eq!(
        EpubResourcePath::normalize("a/b#frag").unwrap_err(),
        BookDomainError::InvalidEpubResourcePath
    );
    assert_eq!(
        EpubResourcePath::normalize("").unwrap_err(),
        BookDomainError::InvalidEpubResourcePath
    );
    assert_eq!(
        EpubResourcePath::normalize("/").unwrap_err(),
        BookDomainError::InvalidEpubResourcePath
    );
    assert_eq!(
        EpubResourcePath::normalize("OEBPS/dir/").unwrap_err(),
        BookDomainError::InvalidEpubResourcePath
    );
    assert_eq!(
        EpubResourcePath::normalize("/OEBPS/C%23_Ch1.xhtml")
            .unwrap()
            .as_str(),
        "OEBPS/C%23_Ch1.xhtml"
    );

    assert_eq!(
        PdfDestination::xyz(Some(f32::NAN), None, None, None).unwrap_err(),
        BookDomainError::InvalidPdfDestination
    );
    assert_eq!(
        PdfDestination::xyz(None, None, Some(0.0), None).unwrap_err(),
        BookDomainError::InvalidPdfDestination
    );
    assert_eq!(
        PdfDestination::fit_h(Some(f32::INFINITY), None).unwrap_err(),
        BookDomainError::InvalidPdfDestination
    );

    let href = EpubResourcePath::parse("ch1.xhtml").unwrap();
    assert_eq!(
        EpubFragment::parse("#sec").unwrap_err(),
        BookDomainError::InvalidEpubFragment
    );
    assert_eq!(
        EpubFragment::parse("").unwrap_err(),
        BookDomainError::InvalidEpubFragment
    );
    assert_eq!(
        EpubFragment::parse(" sec ").unwrap_err(),
        BookDomainError::InvalidEpubFragment
    );
    assert_eq!(
        EpubFragment::parse("sec\n1").unwrap_err(),
        BookDomainError::InvalidEpubFragment
    );

    assert_eq!(
        EpubPointCfi::parse("   ").unwrap_err(),
        BookDomainError::InvalidEpubCfi
    );
    assert_eq!(
        EpubPointCfi::parse("epubcfi(/6/2!/4/2,/1:0,/1:5)").unwrap_err(),
        BookDomainError::InvalidEpubCfi
    );
    assert_eq!(
        EpubRangeCfi::parse("epubcfi(/6/2!/4/2/1:0)").unwrap_err(),
        BookDomainError::InvalidEpubCfi
    );

    let pdf_loc = NavigationLocator::pdf(3, PdfDestination::FitPage).unwrap();
    assert_eq!(pdf_loc.unit_index(), Some(3));
    assert_eq!(pdf_loc.default_unit_offset(), ReadingUnitOffset::ZERO);
    assert_eq!(pdf_loc.book_type(), BookType::PDF);
    assert_eq!(pdf_loc.section_key(), SectionKey::Pdf(3));
    assert_eq!(pdf_loc.epub_href(), None);

    let epub_loc =
        NavigationLocator::epub(Some(0), href, EpubNavTarget::Start).unwrap();
    assert_eq!(epub_loc.book_type(), BookType::EPUB);
    assert_eq!(
        epub_loc.section_key(),
        SectionKey::Epub(EpubResourcePath::parse("ch1.xhtml").unwrap())
    );
    assert_eq!(epub_loc.epub_href().unwrap().as_str(), "ch1.xhtml");

    let oob_err = BookNavigation::build(
        vec![TocEntryDraft {
            title: "Out of Bounds".to_owned(),
            locator: Some(pdf_loc),
            unit_offset: ReadingUnitOffset::ZERO,
            flags: TocEntryFlags::empty(),
            children: vec![],
        }],
        vec![ReadingUnitDraft {
            is_linear: true,
            weight: 1,
            display_label: None,
        }],
    )
    .unwrap_err();
    assert_eq!(
        oob_err,
        BookDomainError::ReadingUnitOutOfBounds {
            index: 3,
            unit_count: 1
        }
    );
}

#[test]
fn active_toc_index_handles_non_monotonic_toc_and_nonlinear_units() {
    let nav = BookNavigation::build(
        vec![
            TocEntryDraft {
                title: "Cover".to_owned(),
                locator: Some(
                    NavigationLocator::epub(
                        Some(0),
                        EpubResourcePath::parse("EPUB/cover.xhtml").unwrap(),
                        EpubNavTarget::Start,
                    )
                    .unwrap(),
                ),
                unit_offset: ReadingUnitOffset::ZERO,
                flags: TocEntryFlags::empty(),
                children: vec![],
            },
            TocEntryDraft {
                title: "Chapter 1".to_owned(),
                locator: Some(
                    NavigationLocator::epub(
                        Some(2),
                        EpubResourcePath::parse("EPUB/ch1.xhtml").unwrap(),
                        EpubNavTarget::Start,
                    )
                    .unwrap(),
                ),
                unit_offset: ReadingUnitOffset::ZERO,
                flags: TocEntryFlags::empty(),
                children: vec![TocEntryDraft {
                    title: "Section 1.0".to_owned(),
                    locator: Some(
                        NavigationLocator::epub(
                            Some(2),
                            EpubResourcePath::parse("EPUB/ch1.xhtml").unwrap(),
                            EpubNavTarget::Fragment(EpubFragment::parse("top").unwrap()),
                        )
                        .unwrap(),
                    ),
                    unit_offset: ReadingUnitOffset::ZERO,
                    flags: TocEntryFlags::empty(),
                    children: vec![],
                }],
            },
            TocEntryDraft {
                title: "Chapter 2".to_owned(),
                locator: Some(
                    NavigationLocator::epub(
                        Some(3),
                        EpubResourcePath::parse("EPUB/ch2.xhtml").unwrap(),
                        EpubNavTarget::Start,
                    )
                    .unwrap(),
                ),
                unit_offset: ReadingUnitOffset::ZERO,
                flags: TocEntryFlags::empty(),
                children: vec![],
            },
            TocEntryDraft {
                title: "Frontmatter Note".to_owned(),
                locator: Some(
                    NavigationLocator::epub(
                        Some(1),
                        EpubResourcePath::parse("EPUB/front.xhtml").unwrap(),
                        EpubNavTarget::Start,
                    )
                    .unwrap(),
                ),
                unit_offset: ReadingUnitOffset::ZERO,
                flags: TocEntryFlags::empty(),
                children: vec![],
            },
        ],
        vec![
            ReadingUnitDraft {
                is_linear: false,
                weight: 10,
                display_label: Some("EPUB/cover.xhtml".to_owned()),
            },
            ReadingUnitDraft {
                is_linear: true,
                weight: 100,
                display_label: Some("EPUB/front.xhtml".to_owned()),
            },
            ReadingUnitDraft {
                is_linear: true,
                weight: 100,
                display_label: Some("EPUB/ch1.xhtml".to_owned()),
            },
            ReadingUnitDraft {
                is_linear: true,
                weight: 100,
                display_label: Some("EPUB/ch2.xhtml".to_owned()),
            },
            ReadingUnitDraft {
                is_linear: true,
                weight: 100,
                display_label: Some("EPUB/ch3.xhtml".to_owned()),
            },
        ],
    )
    .unwrap();

    // Non-monotonic trailing frontmatter node (unit 1) must not shadow Chapter 2 (unit 3).
    assert_eq!(nav.active_toc_index(4, ReadingUnitOffset::ZERO), Some(3));
    // Querying unit 1 matches the frontmatter note despite appearing last in TOC.
    assert_eq!(
        nav.active_toc_index(1, ReadingUnitOffset::new(0.5).unwrap()),
        Some(4)
    );
    // Identical position (2, 0.0) selects deeper/later pre-order node (Section 1.0).
    assert_eq!(nav.active_toc_index(2, ReadingUnitOffset::ZERO), Some(2));
    // Non-linear cover matches only when directly on unit 0.
    assert_eq!(nav.active_toc_index(0, ReadingUnitOffset::ZERO), Some(0));
    // Out-of-bounds unit index returns None.
    assert_eq!(nav.active_toc_index(99, ReadingUnitOffset::ZERO), None);
}

#[test]
fn book_anchor_validates_cfi_variants_pdf_selections_and_conversions() {
    // 1. Point CFI, section base CFI, and text assertions with commas/escapes.
    assert!(EpubPointCfi::parse("epubcfi(/6/4[chapter-1]!)").is_ok());
    assert!(EpubPointCfi::parse("epubcfi(/6/4[ch1]!/4/2/1:12[a,b^,c])").is_ok());
    assert!(EpubCfi::parse("epubcfi(/6/4!/4/2/1:0)").unwrap().is_point());

    for invalid in [
        "",
        " epubcfi(/6/4!)",
        "epubcfi(/6/4!)\n",
        "epubcfi()",
        "epubcfi(6/4)",
        "epubcfi(/6/4!/4/-1)",
        "epubcfi(/6/4[unclosed!)",
        "epubcfi(/6/4[[nested]])",
        "epubcfi(/6/4!/4 /2)",
        "epubcfi(/6/4!/4^)",
        "epubcfi(/6/4!/4,/2)",
        "epubcfi(/6/4!/4,,)",
        "epubcfi(/6/4!/4,bad,/2)",
        "epubcfi(/6/4!/4,/2,bad)",
        "epubcfi(/6/4!/4,/2,/3,/4)",
    ] {
        assert_eq!(
            EpubCfi::parse(invalid).unwrap_err(),
            BookDomainError::InvalidEpubCfi,
            "expected InvalidEpubCfi for {invalid:?}"
        );
    }

    // 2. Range CFI parsing & start/end point extraction.
    let range = EpubRangeCfi::parse("epubcfi(/6/4[ch1]!/4/2,/1:0,/3:15)").unwrap();
    assert_eq!(
        range.start_point().as_str(),
        "epubcfi(/6/4[ch1]!/4/2/1:0)"
    );
    assert_eq!(
        range.end_point().as_str(),
        "epubcfi(/6/4[ch1]!/4/2/3:15)"
    );

    let same_node_range = EpubRangeCfi::parse("epubcfi(/6/4!/4/2/1,:2,:9)").unwrap();
    assert_eq!(
        same_node_range.start_point().as_str(),
        "epubcfi(/6/4!/4/2/1:2)"
    );
    assert_eq!(
        same_node_range.end_point().as_str(),
        "epubcfi(/6/4!/4/2/1:9)"
    );

    let half_empty_range = EpubRangeCfi::parse("epubcfi(/6/4!/4,,/2:5)").unwrap();
    assert_eq!(half_empty_range.start_point().as_str(), "epubcfi(/6/4!/4)");
    assert_eq!(half_empty_range.end_point().as_str(), "epubcfi(/6/4!/4/2:5)");

    let wrapped: EpubCfi = range.clone().into();
    assert!(wrapped.is_range());
    assert!(!wrapped.is_point());
    assert!(wrapped.clone().into_point().is_err());
    assert_eq!(wrapped.into_range().unwrap(), range);

    // 3. HighlightLocator <-> BookmarkLocator <-> NavigationLocator conversions (EPUB).
    let epub_hl = HighlightLocator::epub(
        Some(1),
        EpubResourcePath::parse("EPUB/ch1.xhtml").unwrap(),
        range,
    )
    .unwrap();
    assert_eq!(
        epub_hl.covered_section_keys(),
        vec![SectionKey::Epub(
            EpubResourcePath::parse("EPUB/ch1.xhtml").unwrap()
        )]
    );
    let epub_bm = epub_hl.to_bookmark_locator();
    assert_eq!(epub_bm.default_unit_offset(), ReadingUnitOffset::ZERO);
    assert_eq!(
        epub_bm.to_navigation_locator(),
        NavigationLocator::epub(
            Some(1),
            EpubResourcePath::parse("EPUB/ch1.xhtml").unwrap(),
            EpubNavTarget::Cfi(EpubPointCfi::parse("epubcfi(/6/4[ch1]!/4/2/1:0)").unwrap()),
        )
        .unwrap()
    );

    let offset_bm = BookmarkLocator::epub(
        Some(0),
        EpubResourcePath::parse("EPUB/cover.xhtml").unwrap(),
        EpubPointTarget::UnitOffset(ReadingUnitOffset::new(0.4).unwrap()),
    )
    .unwrap();
    assert_eq!(
        offset_bm.default_unit_offset(),
        ReadingUnitOffset::new(0.4).unwrap()
    );
    assert_eq!(
        offset_bm.to_navigation_locator(),
        NavigationLocator::epub(
            Some(0),
            EpubResourcePath::parse("EPUB/cover.xhtml").unwrap(),
            EpubNavTarget::Start,
        )
        .unwrap()
    );

    // 4. NormalizedRect, PdfPageRects, PdfSelectionTarget & HighlightLocator (PDF).
    assert_eq!(
        NormalizedRect::new(-0.1, 0.1, 0.2, 0.2).unwrap_err(),
        BookDomainError::InvalidNormalizedRect
    );
    assert_eq!(
        NormalizedRect::new(0.1, 0.1, 0.0, 0.2).unwrap_err(),
        BookDomainError::InvalidNormalizedRect
    );
    assert_eq!(
        NormalizedRect::new(0.6, 0.2, 0.5, 0.2).unwrap_err(),
        BookDomainError::InvalidNormalizedRect
    );
    assert_eq!(
        NormalizedRect::new(0.1, 0.8, 0.2, f32::NAN).unwrap_err(),
        BookDomainError::InvalidNormalizedRect
    );
    assert_eq!(
        PdfPageRects::new(2, vec![]).unwrap_err(),
        BookDomainError::InvalidPdfSelection
    );
    assert_eq!(
        PdfSelectionTarget::new(vec![], vec![]).unwrap_err(),
        BookDomainError::InvalidPdfSelection
    );

    let r1 = NormalizedRect::new(0.1, 0.45, 0.7, 0.05).unwrap();
    let r2 = NormalizedRect::new(0.1, 0.25, 0.5, 0.05).unwrap();
    let r_next = NormalizedRect::new(0.1, 0.1, 0.6, 0.04).unwrap();
    let p4 = PdfPageRects::new(4, vec![r_next]).unwrap();
    let p3 = PdfPageRects::new(3, vec![r_next]).unwrap();

    // Extra pages must strictly increase within target and relative to anchor start page.
    assert_eq!(
        PdfSelectionTarget::new(vec![r1], vec![p4.clone(), p3.clone()]).unwrap_err(),
        BookDomainError::InvalidPdfSelection
    );
    let pdf_sel = PdfSelectionTarget::new(vec![r1, r2], vec![p3, p4]).unwrap();
    assert_eq!(
        HighlightLocator::pdf(3, pdf_sel.clone()).unwrap_err(),
        BookDomainError::InvalidPdfSelection
    );

    let pdf_hl = HighlightLocator::pdf(2, pdf_sel).unwrap();
    assert_eq!(
        pdf_hl.covered_section_keys(),
        vec![SectionKey::Pdf(2), SectionKey::Pdf(3), SectionKey::Pdf(4)]
    );
    assert_eq!(
        pdf_hl.to_bookmark_locator(),
        BookAnchor::Pdf(PdfAnchor {
            page_index: 2,
            target: PdfDestination::FitH {
                top: None,
                normalized_top: Some(ReadingUnitOffset::new(0.25).unwrap()),
            },
        })
    );
    assert_eq!(
        pdf_hl.to_navigation_locator().default_unit_offset(),
        ReadingUnitOffset::new(0.25).unwrap()
    );

    // map_targets preserves container fields cleanly.
    let mapped = BookAnchor::<u8, u8>::Epub(EpubAnchor {
        spine_index: Some(0),
        href: EpubResourcePath::parse("a.xhtml").unwrap(),
        target: 1u8,
    })
    .map_targets(|n| n + 1, |n| n);
    assert!(matches!(mapped, BookAnchor::Epub(EpubAnchor { target: 2, .. })));
}

#[test]
fn tag_definition_reconstruct_validates_self_parent_and_preserves_fields() {
    let tag_id = TagId::from_uuid(Uuid::now_v7());
    let parent_id = TagId::from_uuid(Uuid::now_v7());
    let name = TagName::parse("Fiction").unwrap();
    let color = TagColor::parse("#112233").unwrap();
    let rule = TagValueRule::new(true, Some("^[a-z]+$".to_owned())).unwrap();
    let created_at = jiff::Timestamp::from_second(1_700_000_000).unwrap();
    let updated_at = jiff::Timestamp::from_second(1_700_000_100).unwrap();

    assert_eq!(
        TagDefinition::new(
            tag_id.clone(),
            name.clone(),
            Some(tag_id.clone()),
            color.clone(),
            rule.clone(),
        )
        .unwrap_err(),
        TagDomainError::InvalidTree
    );

    assert_eq!(
        TagDefinition::reconstruct(
            tag_id.clone(),
            name.clone(),
            Some(tag_id.clone()),
            color.clone(),
            rule.clone(),
            created_at,
            updated_at,
        )
        .unwrap_err(),
        TagDomainError::InvalidTree
    );

    let reconstructed = TagDefinition::reconstruct(
        tag_id.clone(),
        name.clone(),
        Some(parent_id.clone()),
        color.clone(),
        rule.clone(),
        created_at,
        updated_at,
    )
    .unwrap();
    assert_eq!(reconstructed.id(), &tag_id);
    assert_eq!(reconstructed.name(), &name);
    assert_eq!(reconstructed.parent_id(), Some(&parent_id));
    assert_eq!(reconstructed.color(), &color);
    assert_eq!(reconstructed.value_rule(), &rule);
    assert_eq!(reconstructed.created_at(), created_at);
    assert_eq!(reconstructed.updated_at(), updated_at);
}

#[test]
fn value_objects_and_navigation_round_trip_string_values() {
    let title_out = BookTitle::parse(String::from("Zero Copy Title"))
        .unwrap()
        .into_inner();
    assert_eq!(title_out, "Zero Copy Title");

    let tag_name_out = TagName::parse(String::from("tag.zero.copy"))
        .unwrap()
        .into_inner();
    assert_eq!(tag_name_out, "tag.zero.copy");

    let tag_color_out = TagColor::parse(String::from("#AABBCC"))
        .unwrap()
        .into_inner();
    assert_eq!(tag_color_out, "#AABBCC");

    let (allows_value, regex_out) =
        TagValueRule::new(true, Some(String::from("^[0-9]+$")))
            .unwrap()
            .into_inner();
    assert!(allows_value);
    assert_eq!(regex_out.as_deref(), Some("^[0-9]+$"));

    let path_vo = EpubResourcePath::parse(String::from("OEBPS/ch1.xhtml")).unwrap();
    let fragment_vo = EpubFragment::parse(String::from("sec-1")).unwrap();

    let point_cfi_out = EpubPointCfi::parse(String::from("epubcfi(/6/4!/4/2/1:0)"))
        .unwrap()
        .into_inner();
    assert_eq!(point_cfi_out, "epubcfi(/6/4!/4/2/1:0)");

    let range_cfi_out = EpubRangeCfi::parse(String::from("epubcfi(/6/4!/4/2,/1:0,/1:5)"))
        .unwrap()
        .into_inner();
    assert_eq!(range_cfi_out, "epubcfi(/6/4!/4/2,/1:0,/1:5)");

    let cfi_out = EpubCfi::parse(String::from("epubcfi(/6/4!/4/2)"))
        .unwrap()
        .into_inner();
    assert_eq!(cfi_out, "epubcfi(/6/4!/4/2)");

    let nav = BookNavigation::build(
        vec![TocEntryDraft {
            title: "Chapter 1".to_owned(),
            locator: Some(
                NavigationLocator::epub(Some(0), path_vo, EpubNavTarget::Fragment(fragment_vo))
                    .unwrap(),
            ),
            unit_offset: ReadingUnitOffset::ZERO,
            flags: TocEntryFlags::empty(),
            children: vec![],
        }],
        vec![ReadingUnitDraft {
            is_linear: true,
            weight: 10,
            display_label: Some("OEBPS/ch1.xhtml".to_owned()),
        }],
    )
    .unwrap();
    let mut nav_inner = nav.into_inner();
    let toc_inner = nav_inner.toc.remove(0).into_inner();
    let unit_inner = nav_inner.reading_units.remove(0).into_inner();
    assert_eq!(toc_inner.title, "Chapter 1");
    assert_eq!(unit_inner.display_label.as_deref(), Some("OEBPS/ch1.xhtml"));
    match toc_inner.locator.unwrap() {
        BookAnchor::Epub(epub) => {
            assert_eq!(epub.href.into_inner(), "OEBPS/ch1.xhtml");
            match epub.target {
                EpubNavTarget::Fragment(fragment) => {
                    assert_eq!(fragment.into_inner(), "sec-1");
                }
                other => panic!("unexpected target: {other:?}"),
            }
        }
        other => panic!("unexpected locator: {other:?}"),
    }
}

#[cfg(feature = "identity")]
#[test]
fn identity_token_hash_and_password_hash_validate_and_round_trip() {
    use shiro_core::domain::identity::{
        session::{SessionDomainError, TokenHash},
        user::{
            entity::User,
            value_objects::{UserId, UserName, UserPasswordHash},
        },
    };

    assert_eq!(
        TokenHash::parse("").unwrap_err(),
        SessionDomainError::MissingTokenHash
    );
    assert_eq!(
        TokenHash::parse("abc").unwrap_err(),
        SessionDomainError::InvalidTokenHash
    );
    assert_eq!(
        TokenHash::parse("g".repeat(64)).unwrap_err(),
        SessionDomainError::InvalidTokenHash
    );

    let expected_token_hash = "0123456789abcdef".repeat(4);
    let token_hash_out = TokenHash::parse(expected_token_hash.clone())
        .unwrap()
        .into_inner();
    assert_eq!(token_hash_out, expected_token_hash);

    let expected_phc =
        "$argon2id$v=19$m=1024,t=1,p=1$c2FsdHNhbHRzYWx0$YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE";
    let password_hash = UserPasswordHash::parse(String::from(expected_phc)).unwrap();

    let user_id = UserId::from_uuid(Uuid::now_v7());
    let user_name = UserName::parse("Alice").unwrap();
    let created_at = jiff::Timestamp::from_second(1_700_000_000).unwrap();
    let updated_at = jiff::Timestamp::from_second(1_700_000_100).unwrap();
    let user = User::reconstruct(
        user_id.clone(),
        user_name.clone(),
        password_hash,
        created_at,
        updated_at,
    );
    assert_eq!(user.id(), &user_id);
    assert_eq!(user.name(), &user_name);
    assert_eq!(user.created_at(), created_at);
    assert_eq!(user.updated_at(), updated_at);
    let password_hash_out = user.into_inner().password_hash.into_inner();
    assert_eq!(password_hash_out, expected_phc);
}

#[test]
fn book_metadata_value_objects_validate_and_canonicalize_correctly() {
    // Publisher
    assert_eq!(
        BookPublisher::parse("Shiro Press").unwrap().as_str(),
        "Shiro Press"
    );
    assert_eq!(
        BookPublisher::parse("").unwrap_err(),
        BookMetadataDomainError::InvalidPublisher
    );
    assert_eq!(
        BookPublisher::parse(" Shiro ").unwrap_err(),
        BookMetadataDomainError::InvalidPublisher
    );
    assert_eq!(
        BookPublisher::parse("Shiro\nPress").unwrap_err(),
        BookMetadataDomainError::InvalidPublisher
    );
    assert_eq!(
        BookPublisher::parse("x".repeat(257)).unwrap_err(),
        BookMetadataDomainError::InvalidPublisher
    );

    // Description (allows newlines & tabs, rejects other control chars)
    assert_eq!(
        BookDescription::parse("Line 1\n\tLine 2").unwrap().as_str(),
        "Line 1\n\tLine 2"
    );
    assert_eq!(
        BookDescription::parse("").unwrap_err(),
        BookMetadataDomainError::InvalidDescription
    );
    assert_eq!(
        BookDescription::parse("  padded  ").unwrap_err(),
        BookMetadataDomainError::InvalidDescription
    );
    assert_eq!(
        BookDescription::parse("bad\x00char").unwrap_err(),
        BookMetadataDomainError::InvalidDescription
    );
    assert_eq!(
        BookDescription::parse("a".repeat(16_385)).unwrap_err(),
        BookMetadataDomainError::InvalidDescription
    );

    // Published date (YYYY / YYYY-MM / YYYY-MM-DD)
    let y = BookPublishedDate::parse("2024").unwrap();
    assert_eq!(y.year(), 2024);
    assert_eq!(y.month(), None);
    assert_eq!(y.day(), None);
    assert_eq!(y.to_string(), "2024");

    let ym = BookPublishedDate::parse("2024-05").unwrap();
    assert_eq!(ym.year(), 2024);
    assert_eq!(ym.month(), Some(5));
    assert_eq!(ym.day(), None);
    assert_eq!(ym.to_string(), "2024-05");

    let ymd = BookPublishedDate::parse("2024-02-29").unwrap();
    assert_eq!(ymd.year(), 2024);
    assert_eq!(ymd.month(), Some(2));
    assert_eq!(ymd.day(), Some(29));
    assert_eq!(ymd.to_string(), "2024-02-29");

    for bad_date in [
        "",
        "202",
        "2024-5",
        "2024-13",
        "2023-02-29",
        "2024/05/01",
        "2024-05-01T00:00:00Z",
        "0000",
    ] {
        assert_eq!(
            BookPublishedDate::parse(bad_date).unwrap_err(),
            BookMetadataDomainError::InvalidPublishedDate,
            "date {bad_date:?} should fail"
        );
    }

    // Language (BCP 47 + RFC 5646 Section 2.1.1 canonical casing)
    for (raw, expected) in [
        ("EN", "en"),
        ("zh-cn", "zh-CN"),
        ("zh-hans-cn", "zh-Hans-CN"),
        ("zh-cmn-hans-cn", "zh-cmn-Hans-CN"),
        ("es-419", "es-419"),
        ("de-CH-1996", "de-CH-1996"),
        ("en-u-CA-gregory-x-Local", "en-u-ca-gregory-x-local"),
    ] {
        let parsed = BookLanguage::parse(raw).unwrap();
        assert_eq!(parsed.as_str(), expected);
        assert_eq!(BookLanguage::parse(parsed.as_str()).unwrap(), parsed);
    }
    for bad_lang in [
        "",
        "e",
        "english",
        "en_US",
        "en--US",
        "en-",
        "-en",
        "123",
        "en-u",
        "en-1996-1996",
        "en-u-a-u-b",
        "en-x",
    ] {
        assert_eq!(
            BookLanguage::parse(bad_lang).unwrap_err(),
            BookMetadataDomainError::InvalidLanguage,
            "language {bad_lang:?} should fail"
        );
    }
}

#[test]
fn book_identifier_validates_all_international_and_national_schemes_with_round_trip() {
    use BookIdentifierScheme::*;

    let valid_cases = [
        ("978-0-306-40615-7", Isbn13, "9780306406157"),
        ("ISBN: 978 0 306 40615 7", Isbn13, "9780306406157"),
        ("0-306-40615-2", Isbn10, "0306406152"),
        ("ISBN-10:0-8044-2957-x", Isbn10, "080442957X"),
        ("0378-5955", Issn, "0378-5955"),
        ("ISSN:20493630", Issn, "2049-3630"),
        ("2434-561x", Issn, "2434-561X"),
        ("977-0378595-00-2", Issn13, "9770378595002"),
        ("979-0-060-11561-5", Ismn13, "9790060115615"),
        ("M-060-11561-5", Ismn10, "M060115615"),
        ("10.1000/182", Doi, "DOI:10.1000/182"),
        ("https://doi.org/10.1007/978-3-030-12345-6", Doi, "DOI:10.1007/978-3-030-12345-6"),
        ("0A9-2002-12B4A105-7", Istc, "ISTC:0A9-2002-12B4A105-7"),
        ("ISTC: a022009000004bea", Istc, "ISTC:A02-2009-000004BE-A"),
        ("B159-D8FA-0124-0000-K", Isan, "ISAN:B159-D8FA-0124-0000-K"),
        (
            "0000-0001-8947-0000-8-0000-0000-D",
            Isan,
            "ISAN:0000-0001-8947-0000-8-0000-0000-D",
        ),
        ("urn:nbn:DE:bvb:19-146642", UrnNbn, "urn:nbn:de:bvb:19-146642"),
        ("CN 11-0106", Cn, "CN:11-0106"),
        ("CN44-1661/x", Cn, "CN:44-1661/X"),
        ("CN: 81-0001/（j）", Cn, "CN:81-0001/(J)"),
        ("10018·123", Csbn, "CSBN:10018\u{00B7}123"),
        ("统一书号: T15031·12", Csbn, "CSBN:T15031\u{00B7}12"),
        ("CIP: 2023123456", Cip, "CIP:2023123456"),
        ("CIP:(2024)第012345号", Cip, "CIP:2024012345"),
        ("LCCN:n78-890351", Lccn, "LCCN:n78890351"),
        ("LCCN:2001-2", Lccn, "LCCN:2001000002"),
        ("JP20230001", Jpnb, "JP:20230001"),
        ("JPNB: 2023000123", Jpnb, "JP:2023000123"),
        ("4910-01511-054-9", JpMagazine, "JPMAG:4910015110549"),
        ("JPMAG:01511-05", JpMagazine, "JPMAG:01511-05"),
        ("GPN:1011200123", Gpn, "GPN:1011200123"),
        ("ECN-1234-2023-001-000000001", Ecn, "ECN:1234-2023-001-000000001"),
        ("ECN: 12342023001000000002", Ecn, "ECN:1234-2023-001-000000002"),
        ("SBN:306-40615-2", Sbn, "SBN:306406152"),
        ("GB9912345", Bnb, "BNB:GB9912345"),
        ("BNB:gba123456", Bnb, "BNB:GBA123456"),
        ("DNB:123456789X", Dnb, "DNB:123456789X"),
        ("ark:/12148/cb30000001z", Bnf, "BNF:cb30000001z"),
        ("BNF:FRBNF30000001", Bnf, "BNF:FRBNF30000001"),
    ];

    for (raw, expected_scheme, expected_canonical) in valid_cases {
        let parsed = BookIdentifier::parse(raw)
            .unwrap_or_else(|e| panic!("expected {raw:?} to parse, got {e:?}"));
        assert_eq!(parsed.scheme(), expected_scheme, "raw={raw:?}");
        assert_eq!(parsed.as_str(), expected_canonical, "raw={raw:?}");
        // Canonical string must round-trip identically.
        assert_eq!(
            BookIdentifier::parse(parsed.as_str()).unwrap(),
            parsed,
            "round-trip failed for {expected_canonical:?}"
        );
    }

    let invalid_cases = [
        "",
        "978-0-306-40615-8",
        "ISBN:979-0-060-11561-5",
        "0-306-40615-3",
        "0378-5956",
        "03785955",
        "M-060-11561-6",
        "0A9-2002-12B4A105-8",
        "B159-D8FA-0124-0000-A",
        "0000-0001-8947-0000-8-0000-0000-A",
        "10.12/abc",
        "CN 99-0001",
        "CN 11-0000",
        "2023123456",
        "1011200123",
        "123456789",
        "LCCN:2001-0",
        "urn:nbn:d:123",
    ];

    for bad in invalid_cases {
        assert_eq!(
            BookIdentifier::parse(bad).unwrap_err(),
            BookMetadataDomainError::InvalidIdentifier,
            "expected {bad:?} to be rejected"
        );
    }
}

#[test]
fn book_metadata_entity_tracks_dirty_fields_and_round_trips() {
    use shiro_core::domain::library::book::entity::{BookMetadata, BookMetadataFields};

    let book_id = BookId::from_uuid(Uuid::now_v7());
    let mut meta = BookMetadata::empty(book_id.clone());
    assert_eq!(meta.book_id(), &book_id);
    assert_eq!(meta.status(), BookStatus::Active);
    assert_eq!(meta.subtitle(), None);
    assert!(meta.authors().is_empty());
    assert_eq!(meta.publisher(), None);
    assert_eq!(meta.published_date(), None);
    assert_eq!(meta.language(), None);
    assert_eq!(meta.description(), None);
    assert_eq!(meta.identifier(), None);
    assert_eq!(meta.archived_at(), None);

    // Editing with identical empty state returns Ok(None) without bumping updated_at.
    let initial_updated_at = meta.updated_at();
    assert!(
        meta.edit(None, vec![], None, None, None, None, None)
            .unwrap()
            .is_none()
    );
    assert_eq!(meta.updated_at(), initial_updated_at);

    // Restoring active metadata fails.
    assert_eq!(
        meta.restore().unwrap_err(),
        BookMetadataDomainError::NotArchived
    );

    // Duplicate authors are rejected by edit.
    assert_eq!(
        meta.edit(
            None,
            vec![
                BookAuthor::parse("Dup").unwrap(),
                BookAuthor::parse("Dup").unwrap(),
            ],
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap_err(),
        BookMetadataDomainError::InvalidAuthor
    );

    // Full edit populates all fields and sets every field bit + UPDATED_AT.
    let full_change = meta
        .edit(
            Some(BookSubtitle::parse("Shadow of the Moon").unwrap()),
            vec![
                BookAuthor::parse("Fuyumi Ono").unwrap(),
                BookAuthor::parse("Akihiro Yamada").unwrap(),
            ],
            Some(BookPublisher::parse("O'Reilly").unwrap()),
            Some(BookPublishedDate::parse("2025-01-15").unwrap()),
            Some(BookLanguage::parse("en-us").unwrap()),
            Some(BookDescription::parse("Systems handbook").unwrap()),
            Some(BookIdentifier::parse("978-0-306-40615-7").unwrap()),
        )
        .unwrap()
        .expect("all fields changed");
    assert_eq!(
        full_change.fields(),
        BookMetadataFields::SUBTITLE
            | BookMetadataFields::AUTHORS
            | BookMetadataFields::PUBLISHER
            | BookMetadataFields::PUBLISHED_DATE
            | BookMetadataFields::LANGUAGE
            | BookMetadataFields::DESCRIPTION
            | BookMetadataFields::IDENTIFIER
            | BookMetadataFields::UPDATED_AT
    );

    // Re-submitting identical populated values (including canonicalized BCP-47 language) returns Ok(None).
    assert!(
        meta.edit(
            Some(BookSubtitle::parse("Shadow of the Moon").unwrap()),
            vec![
                BookAuthor::parse("Fuyumi Ono").unwrap(),
                BookAuthor::parse("Akihiro Yamada").unwrap(),
            ],
            Some(BookPublisher::parse("O'Reilly").unwrap()),
            Some(BookPublishedDate::parse("2025-01-15").unwrap()),
            Some(BookLanguage::parse("en-US").unwrap()),
            Some(BookDescription::parse("Systems handbook").unwrap()),
            Some(BookIdentifier::parse("978-0-306-40615-7").unwrap()),
        )
        .unwrap()
        .is_none()
    );

    // Partial edit sets only the modified/cleared field bits plus UPDATED_AT.
    let partial_change = meta
        .edit(
            Some(BookSubtitle::parse("Part 1").unwrap()),
            vec![
                BookAuthor::parse("Fuyumi Ono").unwrap(),
                BookAuthor::parse("Akihiro Yamada").unwrap(),
            ],
            Some(BookPublisher::parse("Shiro Press").unwrap()),
            Some(BookPublishedDate::parse("2025-01-15").unwrap()),
            None,
            Some(BookDescription::parse("Systems handbook").unwrap()),
            None,
        )
        .unwrap()
        .expect("partial fields changed");
    assert_eq!(
        partial_change.fields(),
        BookMetadataFields::SUBTITLE
            | BookMetadataFields::PUBLISHER
            | BookMetadataFields::LANGUAGE
            | BookMetadataFields::IDENTIFIER
            | BookMetadataFields::UPDATED_AT
    );
    assert_eq!(meta.subtitle().map(BookSubtitle::as_str), Some("Part 1"));
    assert_eq!(
        meta.publisher().map(BookPublisher::as_str),
        Some("Shiro Press")
    );
    assert_eq!(meta.language(), None);
    assert_eq!(meta.identifier(), None);

    // Archiving tracks ARCHIVED_AT | UPDATED_AT and blocks edit + duplicate archive.
    let archive_change = meta.archive().unwrap();
    assert_eq!(
        archive_change.fields(),
        BookMetadataFields::ARCHIVED_AT | BookMetadataFields::UPDATED_AT
    );
    assert!(matches!(meta.status(), BookStatus::Archived { .. }));
    assert_eq!(
        meta.archive().unwrap_err(),
        BookMetadataDomainError::AlreadyArchived
    );
    assert_eq!(
        meta.edit(
            Some(BookSubtitle::parse("Blocked").unwrap()),
            vec![],
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap_err(),
        BookMetadataDomainError::AlreadyArchived
    );

    // Restore clears archived_at and tracks ARCHIVED_AT | UPDATED_AT.
    let restore_change = meta.restore().unwrap();
    assert_eq!(
        restore_change.fields(),
        BookMetadataFields::ARCHIVED_AT | BookMetadataFields::UPDATED_AT
    );
    assert_eq!(meta.status(), BookStatus::Active);
    assert_eq!(meta.archived_at(), None);

    // Reconstruct round-trip preserves all 11 fields.
    let expected = meta.clone();
    let inner = meta.into_inner();
    let reconstructed = BookMetadata::reconstruct(
        inner.book_id,
        inner.subtitle,
        inner.authors,
        inner.publisher,
        inner.published_date,
        inner.language,
        inner.description,
        inner.identifier,
        inner.page_count,
        inner.created_at,
        inner.updated_at,
        inner.archived_at,
    );
    assert_eq!(reconstructed, expected);
}

#[test]
fn book_subtitle_and_author_value_objects_enforce_validation_and_uniqueness() {
    assert_eq!(
        BookSubtitle::parse("A Concise Guide").unwrap().as_str(),
        "A Concise Guide"
    );
    let max_256 = "a".repeat(256);
    assert_eq!(BookSubtitle::parse(max_256.clone()).unwrap().as_str(), max_256);
    assert_eq!(BookAuthor::parse(max_256.clone()).unwrap().as_str(), max_256);

    let too_long = "a".repeat(257);
    for bad in ["", " Leading", "Trailing ", "Line\nBreak", "Null\0Char", &too_long] {
        assert_eq!(
            BookSubtitle::parse(bad).unwrap_err(),
            BookMetadataDomainError::InvalidSubtitle
        );
        assert_eq!(
            BookAuthor::parse(bad).unwrap_err(),
            BookMetadataDomainError::InvalidAuthor
        );
    }

    let ordered = BookAuthor::parse_list(vec!["Alice".into(), "Bob".into()]).unwrap();
    assert_eq!(
        ordered.iter().map(BookAuthor::as_str).collect::<Vec<_>>(),
        ["Alice", "Bob"]
    );

    assert_eq!(
        BookAuthor::parse_list(vec![]).unwrap_err(),
        BookMetadataDomainError::InvalidAuthor
    );
    assert_eq!(
        BookAuthor::parse_list(vec!["Alice".into(), "Alice".into()]).unwrap_err(),
        BookMetadataDomainError::InvalidAuthor
    );
    assert_eq!(
        BookAuthor::parse_list(vec!["Alice".into(), " ".into()]).unwrap_err(),
        BookMetadataDomainError::InvalidAuthor
    );
    let too_many: Vec<String> = (0..=MAX_BOOK_AUTHORS)
        .map(|index| format!("Author {index}"))
        .collect();
    assert_eq!(
        BookAuthor::parse_list(too_many).unwrap_err(),
        BookMetadataDomainError::InvalidAuthor
    );
}

#[test]
fn pdf_destination_canonicalizes_negative_zero_coordinates() {
    let xyz = PdfDestination::xyz(Some(-0.0), Some(-0.0), Some(1.0), None).unwrap();
    let PdfDestination::Xyz {
        left,
        top,
        zoom,
        normalized_top,
    } = xyz
    else {
        panic!("expected xyz");
    };
    assert!(left.unwrap().is_sign_positive());
    assert!(top.unwrap().is_sign_positive());
    assert_eq!(zoom, Some(1.0));
    assert_eq!(normalized_top, None);

    let fit_h = PdfDestination::fit_h(Some(-0.0), None).unwrap();
    let PdfDestination::FitH { top, .. } = fit_h else {
        panic!("expected fit_h");
    };
    assert!(top.unwrap().is_sign_positive());
}

#[test]
fn bookmark_value_objects_and_lifecycle_enforce_invariants() {
    let parsed_id = BookmarkId::parse(BookmarkId::from_uuid(Uuid::now_v7()).to_string()).unwrap();
    assert_eq!(BookmarkId::from_uuid(parsed_id.as_uuid()), parsed_id);
    assert_eq!(BookmarkId::parse("").unwrap_err(), BookmarkDomainError::InvalidId);
    assert_eq!(
        BookmarkId::parse("not-a-uuid").unwrap_err(),
        BookmarkDomainError::InvalidId
    );

    let max_label = "b".repeat(MAX_BOOKMARK_LABEL_CHARS);
    assert_eq!(BookmarkLabel::parse(max_label.clone()).unwrap().as_str(), max_label);
    let too_long = "b".repeat(MAX_BOOKMARK_LABEL_CHARS + 1);
    for bad in ["", " Leading", "Trailing ", "Line\nBreak", &too_long] {
        assert_eq!(
            BookmarkLabel::parse(bad).unwrap_err(),
            BookmarkDomainError::InvalidLabel
        );
    }

    let locator = BookmarkLocator::epub(
        Some(1),
        EpubResourcePath::normalize("/OEBPS/ch1.xhtml").unwrap(),
        EpubPointTarget::Cfi(EpubPointCfi::parse("epubcfi(/6/4[ch1]!/4/2/1:4)").unwrap()),
    )
    .unwrap();
    let mut bookmark = Bookmark::new(
        BookmarkId::from_uuid(Uuid::now_v7()),
        BookId::from_uuid(Uuid::now_v7()),
        locator,
        Some(BookProgression::new(0.25).unwrap()),
        None,
    )
    .unwrap();

    assert_eq!(
        bookmark.clear_label().unwrap_err(),
        BookmarkDomainError::LabelUnchanged
    );

    let first_label = BookmarkLabel::parse("Important passage").unwrap();
    let change = bookmark.change_label(first_label.clone()).unwrap();
    assert_eq!(
        change.fields(),
        BookmarkFields::LABEL | BookmarkFields::UPDATED_AT
    );
    assert_eq!(bookmark.label(), Some(&first_label));
    assert_eq!(
        bookmark.change_label(first_label).unwrap_err(),
        BookmarkDomainError::LabelUnchanged
    );

    let clear_change = bookmark.clear_label().unwrap();
    assert_eq!(
        clear_change.fields(),
        BookmarkFields::LABEL | BookmarkFields::UPDATED_AT
    );
    assert_eq!(bookmark.label(), None);

    let expected = bookmark.clone();
    let inner = bookmark.into_inner();
    let reconstructed = Bookmark::reconstruct(
        inner.id,
        inner.book_id,
        inner.locator,
        inner.progression,
        inner.label,
        inner.created_at,
        inner.updated_at,
    )
    .unwrap();
    assert_eq!(reconstructed, expected);
}

#[test]
fn book_span_colors_styles_appearances_and_lifecycle_enforce_invariants() {
    assert_eq!(
        BookSpanId::parse("").unwrap_err(),
        BookSpanDomainError::InvalidId
    );
    assert_eq!(
        BookSpanId::parse("invalid").unwrap_err(),
        BookSpanDomainError::InvalidId
    );

    // HighlightColor normalizes #RRGGBB -> #RRGGBBFF and uppercase, and enforces >= 10% opacity.
    let solid = HighlightColor::parse("#1a2b3c").unwrap();
    assert_eq!(solid.as_str(), "#1A2B3CFF");
    assert_eq!(solid.rgba(), (0x1A, 0x2B, 0x3C, 0xFF));

    let min_alpha = HighlightColor::parse("#abcdef1a").unwrap();
    assert_eq!(min_alpha.as_str(), "#ABCDEF1A");
    assert_eq!(min_alpha.rgba(), (0xAB, 0xCD, 0xEF, 0x1A));

    for too_transparent in ["#11223300", "#11223319", "#00000001"] {
        assert_eq!(
            HighlightColor::parse(too_transparent).unwrap_err(),
            BookSpanDomainError::ColorTooTransparent
        );
    }
    for malformed in ["", "112233", "#12345", "#1234567", "#123456789", "#GGGGGG", "#112233ZZ"] {
        assert_eq!(
            HighlightColor::parse(malformed).unwrap_err(),
            BookSpanDomainError::InvalidColorFormat
        );
    }

    assert_eq!(
        HighlightStyle::parse("highlight").unwrap(),
        HighlightStyle::Highlight
    );
    assert_eq!(
        HighlightStyle::parse("underline").unwrap(),
        HighlightStyle::Underline
    );
    assert_eq!(
        HighlightStyle::parse("wavy_underline").unwrap(),
        HighlightStyle::WavyUnderline
    );
    assert_eq!(
        HighlightStyle::parse("strikethrough").unwrap(),
        HighlightStyle::Strikethrough
    );
    assert_eq!(
        HighlightStyle::parse("unknown").unwrap_err(),
        BookSpanDomainError::InvalidStyle
    );

    for required_style in [
        HighlightStyle::Highlight,
        HighlightStyle::Underline,
        HighlightStyle::WavyUnderline,
    ] {
        assert_eq!(
            HighlightAppearance::from_parts(required_style, None).unwrap_err(),
            BookSpanDomainError::MissingColorForStyle
        );
        let appearance = HighlightAppearance::from_parts(required_style, Some(solid.clone())).unwrap();
        assert_eq!(appearance.style(), required_style);
        assert_eq!(appearance.color(), Some(&solid));
    }

    let strike_no_color =
        HighlightAppearance::from_parts(HighlightStyle::Strikethrough, None).unwrap();
    assert_eq!(strike_no_color.style(), HighlightStyle::Strikethrough);
    assert_eq!(strike_no_color.color(), None);
    let strike_colored =
        HighlightAppearance::from_parts(HighlightStyle::Strikethrough, Some(min_alpha.clone()))
            .unwrap();
    assert_eq!(strike_colored.color(), Some(&min_alpha));

    // SpanQuote allows leading/trailing spaces if non-whitespace content exists, rejects blank & control chars.
    assert_eq!(SpanQuote::parse(" quoted text ").unwrap().as_str(), " quoted text ");
    assert_eq!(
        SpanQuote::parse(" \n\t ").unwrap_err(),
        BookSpanDomainError::InvalidQuote
    );
    assert_eq!(
        SpanQuote::parse("bad\0quote").unwrap_err(),
        BookSpanDomainError::InvalidQuote
    );
    assert_eq!(
        SpanQuote::parse("q".repeat(MAX_SPAN_QUOTE_CHARS + 1)).unwrap_err(),
        BookSpanDomainError::InvalidQuote
    );

    let locator = HighlightLocator::epub(
        Some(0),
        EpubResourcePath::parse("OEBPS/ch1.xhtml").unwrap(),
        EpubRangeCfi::parse("epubcfi(/6/4[ch1]!/4/2,/1:0,/3:10)").unwrap(),
    )
    .unwrap();
    let quote = SpanQuote::parse("Some highlighted text").unwrap();

    let now = jiff::Timestamp::from_second(1_700_000_000).unwrap();
    let anchor = BookSpan::reconstruct(
        BookSpanId::from_uuid(Uuid::now_v7()),
        BookId::from_uuid(Uuid::now_v7()),
        locator.clone(),
        None,
        quote.clone(),
        None,
        now,
        now,
    )
    .unwrap();
    assert!(!anchor.is_highlight());
    assert_eq!(anchor.appearance(), None);

    let mut span = BookSpan::new_highlight(
        BookSpanId::from_uuid(Uuid::now_v7()),
        BookId::from_uuid(Uuid::now_v7()),
        locator,
        Some(BookProgression::new(0.4).unwrap()),
        quote,
        strike_no_color.clone(),
    )
    .unwrap();
    assert!(span.is_highlight());
    assert_eq!(
        span.restyle(strike_no_color).unwrap_err(),
        BookSpanDomainError::AppearanceUnchanged
    );

    let change = span.restyle(strike_colored.clone()).unwrap();
    assert_eq!(
        change.fields(),
        BookSpanFields::APPEARANCE | BookSpanFields::UPDATED_AT
    );
    assert_eq!(span.appearance(), Some(&strike_colored));
}

#[test]
fn book_title_parse_enforces_whitespace_boundaries_and_restore_preserves_clean_title_bit() {
    assert_eq!(
        BookTitle::parse("").unwrap_err(),
        BookDomainError::MissingTitle
    );
    for invalid in [
        " ",
        "   ",
        "\t",
        "\n",
        "\u{3000}",
        " Leading",
        "Trailing ",
        "\tTabbed",
        "Newline\n",
        "\u{00A0}Nbsp",
        "Ideographic\u{3000}",
    ] {
        assert_eq!(
            BookTitle::parse(invalid).unwrap_err(),
            BookDomainError::InvalidTitleFormat,
            "expected InvalidTitleFormat for {invalid:?}"
        );
    }

    assert_eq!(
        BookTitle::parse("Inner  Spaces\u{3000}Allowed")
            .unwrap()
            .as_str(),
        "Inner  Spaces\u{3000}Allowed"
    );

    let mut book = Book::new(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Stable Title").unwrap(),
        BookHash::new(blake3::hash(b"restore-unchanged-title")),
        BookType::PDF,
        8192,
        BookSyncState::LocalOnly,
        None,
    );
    let _ = book.archive().unwrap();
    let restore_same_title = book
        .restore(BookTitle::parse("Stable Title").unwrap(), None)
        .unwrap();
    assert_eq!(
        restore_same_title.fields(),
        BookFields::ARCHIVED_AT | BookFields::UPDATED_AT
    );
    assert!(!restore_same_title.fields().contains(BookFields::TITLE));
    assert_eq!(book.status(), BookStatus::Active);
}

#[test]
fn tag_tree_new_rejects_duplicate_ids_missing_parents_and_mutual_cycles() {
    let color = TagColor::parse("#336699").unwrap();
    let rule = TagValueRule::new(false, None).unwrap();

    // 1. Duplicate TagId
    let shared_id = TagId::from_uuid(Uuid::now_v7());
    let dup_a = TagDefinition::new(
        shared_id.clone(),
        TagName::parse("First").unwrap(),
        None,
        color.clone(),
        rule.clone(),
    )
    .unwrap();
    let dup_b = TagDefinition::new(
        shared_id,
        TagName::parse("Second").unwrap(),
        None,
        color.clone(),
        rule.clone(),
    )
    .unwrap();
    assert_eq!(
        TagTree::new(vec![dup_a, dup_b]).unwrap_err(),
        TagDomainError::InvalidTree
    );

    // 2. Missing parent TagId
    let orphan = TagDefinition::new(
        TagId::from_uuid(Uuid::now_v7()),
        TagName::parse("Orphan").unwrap(),
        Some(TagId::from_uuid(Uuid::now_v7())),
        color.clone(),
        rule.clone(),
    )
    .unwrap();
    assert_eq!(
        TagTree::new(vec![orphan]).unwrap_err(),
        TagDomainError::InvalidTree
    );

    // 3. Cycle A -> B -> A (alone and alongside a healthy root)
    let id_a = TagId::from_uuid(Uuid::now_v7());
    let id_b = TagId::from_uuid(Uuid::now_v7());
    let cycle_a = TagDefinition::new(
        id_a.clone(),
        TagName::parse("CycleA").unwrap(),
        Some(id_b.clone()),
        color.clone(),
        rule.clone(),
    )
    .unwrap();
    let cycle_b = TagDefinition::new(
        id_b,
        TagName::parse("CycleB").unwrap(),
        Some(id_a),
        color.clone(),
        rule.clone(),
    )
    .unwrap();
    assert_eq!(
        TagTree::new(vec![cycle_a.clone(), cycle_b.clone()]).unwrap_err(),
        TagDomainError::InvalidTree
    );

    let healthy_root = TagDefinition::new(
        TagId::from_uuid(Uuid::now_v7()),
        TagName::parse("Healthy").unwrap(),
        None,
        color,
        rule,
    )
    .unwrap();
    assert_eq!(
        TagTree::new(vec![healthy_root, cycle_a, cycle_b]).unwrap_err(),
        TagDomainError::InvalidTree
    );
}

#[test]
fn tag_definition_and_book_tag_mutations_track_dirty_fields_and_invariants() {
    use shiro_core::domain::library::tag::{
        entity::{BookTag, BookTagFields, TagDefinitionFields},
        value_objects::BookTagStatus,
    };

    let parent_a = TagId::from_uuid(Uuid::now_v7());
    let parent_b = TagId::from_uuid(Uuid::now_v7());
    let mut def = TagDefinition::new(
        TagId::from_uuid(Uuid::now_v7()),
        TagName::parse("Reading").unwrap(),
        Some(parent_a.clone()),
        TagColor::parse("#112233").unwrap(),
        TagValueRule::new(true, Some("^[0-9]+$".to_owned())).unwrap(),
    )
    .unwrap();

    // TagDefinition::rename
    assert_eq!(
        def.rename(TagName::parse("Reading").unwrap()).unwrap_err(),
        TagDomainError::NameUnchanged
    );
    let rename_change = def.rename(TagName::parse("Finished").unwrap()).unwrap();
    assert_eq!(
        rename_change.fields(),
        TagDefinitionFields::NAME | TagDefinitionFields::UPDATED_AT
    );
    assert_eq!(def.name().as_str(), "Finished");

    // TagDefinition::change_parent
    assert_eq!(
        def.change_parent(Some(parent_a)).unwrap_err(),
        TagDomainError::InvalidMove
    );
    let self_id = def.id().clone();
    assert_eq!(
        def.change_parent(Some(self_id)).unwrap_err(),
        TagDomainError::InvalidMove
    );
    let reparent_change = def.change_parent(Some(parent_b.clone())).unwrap();
    assert_eq!(
        reparent_change.fields(),
        TagDefinitionFields::PARENT_ID | TagDefinitionFields::UPDATED_AT
    );
    assert_eq!(def.parent_id(), Some(&parent_b));
    let promote_root = def.change_parent(None).unwrap();
    assert_eq!(
        promote_root.fields(),
        TagDefinitionFields::PARENT_ID | TagDefinitionFields::UPDATED_AT
    );
    assert_eq!(def.parent_id(), None);
    assert_eq!(
        def.change_parent(None).unwrap_err(),
        TagDomainError::InvalidMove
    );

    // TagDefinition::recolor
    assert_eq!(
        def.recolor(TagColor::parse("#112233").unwrap())
            .unwrap_err(),
        TagDomainError::ColorUnchanged
    );
    let recolor_change = def.recolor(TagColor::parse("#AABBCC").unwrap()).unwrap();
    assert_eq!(
        recolor_change.fields(),
        TagDefinitionFields::COLOR | TagDefinitionFields::UPDATED_AT
    );
    assert_eq!(def.color().as_str(), "#AABBCC");

    // BookTag::{new, archive, restore, rebind}
    let book_id = BookId::from_uuid(Uuid::now_v7());
    assert_eq!(
        BookTag::new(&def, book_id.clone(), None).unwrap_err(),
        TagDomainError::ValueRequired
    );
    assert_eq!(
        BookTag::new(&def, book_id.clone(), Some("abc".to_owned())).unwrap_err(),
        TagDomainError::ValueRegexMismatch
    );

    let mut binding = BookTag::new(&def, book_id.clone(), Some("10".to_owned())).unwrap();
    assert_eq!(binding.tag_id(), def.id());
    assert_eq!(binding.book_id(), &book_id);
    assert_eq!(binding.value(), Some("10"));
    assert_eq!(binding.status(), BookTagStatus::Active);
    assert_eq!(
        binding.restore().unwrap_err(),
        TagDomainError::NotArchived
    );

    // Rebinding active tag with identical value produces empty change without touching updated_at.
    let ts_before = binding.updated_at();
    let noop_rebind = binding.rebind(&def, Some("10".to_owned())).unwrap();
    assert!(noop_rebind.is_empty());
    assert_eq!(binding.updated_at(), ts_before);

    // Rebinding active tag with new valid value marks VALUE | UPDATED_AT.
    let value_rebind = binding.rebind(&def, Some("25".to_owned())).unwrap();
    assert_eq!(
        value_rebind.fields(),
        BookTagFields::VALUE | BookTagFields::UPDATED_AT
    );
    assert_eq!(binding.value(), Some("25"));

    // Archive & duplicate archive error.
    let archive_change = binding.archive().unwrap();
    assert_eq!(
        archive_change.fields(),
        BookTagFields::ARCHIVED_AT | BookTagFields::UPDATED_AT
    );
    assert!(matches!(binding.status(), BookTagStatus::Archived { .. }));
    assert_eq!(
        binding.archive().unwrap_err(),
        TagDomainError::AlreadyArchived
    );

    // Restore flips back to Active.
    let restore_change = binding.restore().unwrap();
    assert_eq!(
        restore_change.fields(),
        BookTagFields::ARCHIVED_AT | BookTagFields::UPDATED_AT
    );
    assert_eq!(binding.status(), BookTagStatus::Active);

    // Archive again, then rebind with same value -> unarchives with ARCHIVED_AT | UPDATED_AT only.
    let _ = binding.archive().unwrap();
    let unarchive_same_val = binding.rebind(&def, Some("25".to_owned())).unwrap();
    assert_eq!(
        unarchive_same_val.fields(),
        BookTagFields::ARCHIVED_AT | BookTagFields::UPDATED_AT
    );
    assert_eq!(binding.status(), BookTagStatus::Active);

    // Archive again, then rebind with new value -> VALUE | ARCHIVED_AT | UPDATED_AT.
    let _ = binding.archive().unwrap();
    assert_eq!(
        binding
            .rebind(&def, Some("not-digits".to_owned()))
            .unwrap_err(),
        TagDomainError::ValueRegexMismatch
    );
    let unarchive_new_val = binding.rebind(&def, Some("99".to_owned())).unwrap();
    assert_eq!(
        unarchive_new_val.fields(),
        BookTagFields::VALUE | BookTagFields::ARCHIVED_AT | BookTagFields::UPDATED_AT
    );
    assert_eq!(binding.value(), Some("99"));
    assert_eq!(binding.status(), BookTagStatus::Active);
}

#[test]
fn book_sync_state_transitions_and_serde_roundtrip() {
    assert_eq!(BookSyncState::LocalOnly.as_str(), "local_only");
    assert_eq!(BookSyncState::CloudSynced.as_str(), "cloud_synced");
    assert_eq!(BookSyncState::LocalOnly.to_string(), "local_only");
    assert_eq!(BookSyncState::CloudSynced.to_string(), "cloud_synced");
    assert_eq!(
        "local_only".parse::<BookSyncState>().unwrap(),
        BookSyncState::LocalOnly
    );
    assert_eq!(
        "cloud_synced".parse::<BookSyncState>().unwrap(),
        BookSyncState::CloudSynced
    );
    assert!("invalid".parse::<BookSyncState>().is_err());
    assert_eq!(
        serde_json::to_string(&BookSyncState::LocalOnly).unwrap(),
        "\"local_only\""
    );
    assert_eq!(
        serde_json::to_string(&BookSyncState::CloudSynced).unwrap(),
        "\"cloud_synced\""
    );

    let mut book = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Sync State Book").unwrap(),
        BookHash::new(blake3::hash(b"sync-state-bytes")),
        BookType::PDF,
        12_345,
    );
    assert_eq!(book.sync_state(), BookSyncState::LocalOnly);

    // Already LocalOnly -> idempotent empty change, updated_at untouched.
    let before_noop_local = book.updated_at();
    let noop_local = book.mark_local_only();
    assert!(noop_local.is_empty());
    assert_eq!(book.updated_at(), before_noop_local);

    // Active LocalOnly -> CloudSynced updates SYNC_STATE | UPDATED_AT.
    let to_cloud = book.mark_cloud_synced().unwrap();
    assert_eq!(
        to_cloud.fields(),
        BookFields::SYNC_STATE | BookFields::UPDATED_AT
    );
    assert_eq!(book.sync_state(), BookSyncState::CloudSynced);

    // Already CloudSynced -> idempotent empty change.
    let before_noop_cloud = book.updated_at();
    let noop_cloud = book.mark_cloud_synced().unwrap();
    assert!(noop_cloud.is_empty());
    assert_eq!(book.updated_at(), before_noop_cloud);

    // Archive preserves CloudSynced; mark_cloud_synced on archived book fails with AlreadyArchived.
    let _ = book.archive().unwrap();
    assert_eq!(book.sync_state(), BookSyncState::CloudSynced);
    assert_eq!(
        book.mark_cloud_synced().unwrap_err(),
        BookDomainError::AlreadyArchived
    );

    // Restore directly from archived CloudSynced keeps CloudSynced.
    let _ = book
        .restore(BookTitle::parse("Sync State Book").unwrap(), None)
        .unwrap();
    assert_eq!(book.sync_state(), BookSyncState::CloudSynced);

    // Archive again, then downgrade to LocalOnly while archived -> allowed!
    let _ = book.archive().unwrap();
    let downgrade_archived = book.mark_local_only();
    assert_eq!(
        downgrade_archived.fields(),
        BookFields::SYNC_STATE | BookFields::UPDATED_AT
    );
    assert_eq!(book.sync_state(), BookSyncState::LocalOnly);

    // Restore after downgrade keeps LocalOnly.
    let _ = book
        .restore(BookTitle::parse("Sync State Book").unwrap(), None)
        .unwrap();
    assert_eq!(book.sync_state(), BookSyncState::LocalOnly);
}

#[test]
fn group_name_validation_accepts_valid_and_rejects_empty_whitespace_control_and_slashes() {
    for valid in [
        "Fiction",
        "Sci-Fi & Fantasy",
        "2026 年收藏 (精选)",
        "C++ & Rust? Yes, C++ & Rust!",
        "My Group (1)",
        "a.b_c-d!@#",
        "A  B",
    ] {
        let parsed = GroupName::parse(valid).unwrap_or_else(|err| {
            panic!("expected `{valid}` to be valid, got {err:?}");
        });
        assert_eq!(parsed.as_str(), valid);
    }

    assert_eq!(GroupName::parse("").unwrap_err(), GroupDomainError::MissingName);

    for invalid in [
        " ",
        "  leading",
        "trailing ",
        "\tleading",
        "trailing\n",
        "mid\nline",
        "mid\tline",
        "mid\0null",
        "mid\u{007f}del",
        "a/b",
        "a\\b",
        "/",
        "\\",
    ] {
        assert_eq!(
            GroupName::parse(invalid).unwrap_err(),
            GroupDomainError::InvalidNameFormat,
            "expected InvalidNameFormat for `{invalid:?}`"
        );
    }
}

#[test]
fn book_group_entity_and_tree_enforce_invariants_moves_dissolve_and_subtrees() {
    let id_root = GroupId::from_uuid(Uuid::now_v7());
    let id_child = GroupId::from_uuid(Uuid::now_v7());
    let id_grandchild = GroupId::from_uuid(Uuid::now_v7());
    let id_other = GroupId::from_uuid(Uuid::now_v7());

    assert_eq!(
        BookGroup::new(
            id_root.clone(),
            GroupName::parse("Root").unwrap(),
            Some(id_root.clone()),
        )
        .unwrap_err(),
        GroupDomainError::InvalidMove
    );

    let mut root =
        BookGroup::new(id_root.clone(), GroupName::parse("Root").unwrap(), None).unwrap();
    let child = BookGroup::new(
        id_child.clone(),
        GroupName::parse("Child").unwrap(),
        Some(id_root.clone()),
    )
    .unwrap();
    let grandchild = BookGroup::new(
        id_grandchild.clone(),
        GroupName::parse("Grandchild").unwrap(),
        Some(id_child.clone()),
    )
    .unwrap();
    let other =
        BookGroup::new(id_other.clone(), GroupName::parse("Other").unwrap(), None).unwrap();

    // Rename invariants.
    assert_eq!(
        root.rename(GroupName::parse("Root").unwrap()).unwrap_err(),
        GroupDomainError::NameUnchanged
    );
    let rename_change = root.rename(GroupName::parse("Library").unwrap()).unwrap();
    assert_eq!(
        rename_change.fields(),
        BookGroupFields::NAME | BookGroupFields::UPDATED_AT
    );

    let tree = GroupTree::new(vec![
        root.clone(),
        child.clone(),
        grandchild.clone(),
        other.clone(),
    ])
    .unwrap();

    assert!(tree.has_sibling_name(None, &GroupName::parse("Other").unwrap(), None));
    assert!(!tree.has_sibling_name(
        None,
        &GroupName::parse("Other").unwrap(),
        Some(&id_other)
    ));

    // Move checks: moving under self or descendant fails; moving under another branch succeeds.
    assert_eq!(
        tree.plan_move(&id_root, Some(&id_root)).unwrap_err(),
        GroupDomainError::InvalidMove
    );
    assert_eq!(
        tree.plan_move(&id_root, Some(&id_grandchild)).unwrap_err(),
        GroupDomainError::InvalidMove
    );
    assert_eq!(
        tree.plan_move(&id_child, Some(&id_root)).unwrap_err(),
        GroupDomainError::InvalidMove
    );
    let missing_parent = GroupId::from_uuid(Uuid::now_v7());
    assert_eq!(
        tree.plan_move(&id_child, Some(&missing_parent)).unwrap_err(),
        GroupDomainError::ParentNotFound
    );
    let valid_move = tree.plan_move(&id_child, Some(&id_other)).unwrap();
    assert_eq!(valid_move.parent_id(), Some(&id_other));

    // Dissolve plan promotes direct active children to target's parent_id.
    let dissolve_plan = tree.plan_dissolve(&id_child).unwrap();
    assert_eq!(dissolve_plan.removed_id(), &id_child);
    assert_eq!(dissolve_plan.target_parent_id(), Some(&id_root));
    assert_eq!(dissolve_plan.promoted_children().len(), 1);
    assert_eq!(dissolve_plan.promoted_children()[0].id(), &id_grandchild);
    assert_eq!(
        dissolve_plan.promoted_children()[0].parent_id(),
        Some(&id_root)
    );

    // Subtree collection starts with root and includes all active descendants.
    let subtree = tree.collect_subtree_ids(&id_root).unwrap();
    assert_eq!(subtree.len(), 3);
    assert_eq!(subtree[0], id_root);
    assert!(subtree.contains(&id_child));
    assert!(subtree.contains(&id_grandchild));

    // Invalid trees: duplicate ID, missing parent, cycle, archived member.
    assert_eq!(
        GroupTree::new(vec![root.clone(), root.clone()]).unwrap_err(),
        GroupDomainError::InvalidTree
    );
    assert_eq!(
        GroupTree::new(vec![child.clone()]).unwrap_err(),
        GroupDomainError::InvalidTree
    );
    let cycle_a = GroupId::from_uuid(Uuid::now_v7());
    let cycle_b = GroupId::from_uuid(Uuid::now_v7());
    let node_a = BookGroup::new(
        cycle_a.clone(),
        GroupName::parse("A").unwrap(),
        Some(cycle_b.clone()),
    )
    .unwrap();
    let node_b = BookGroup::new(
        cycle_b.clone(),
        GroupName::parse("B").unwrap(),
        Some(cycle_a.clone()),
    )
    .unwrap();
    assert_eq!(
        GroupTree::new(vec![node_a, node_b]).unwrap_err(),
        GroupDomainError::InvalidTree
    );

    let now = jiff::Timestamp::now();
    let mut archived_root = root.clone();
    let _ = archived_root.archive(now, None).unwrap();
    assert_eq!(
        archived_root
            .rename(GroupName::parse("Nope").unwrap())
            .unwrap_err(),
        GroupDomainError::AlreadyArchived
    );
    assert_eq!(
        GroupTree::new(vec![archived_root.clone()]).unwrap_err(),
        GroupDomainError::InvalidTree
    );

    let mut archived_child = child;
    let _ = archived_child.archive(now, Some(id_root.clone())).unwrap();
    assert!(matches!(
        archived_child.status(),
        GroupStatus::Archived {
            archived_root_group_id: Some(ref rid),
            ..
        } if rid == &id_root
    ));
    assert_eq!(
        archived_child
            .restore(GroupName::parse("Child").unwrap(), None, now)
            .unwrap_err(),
        GroupDomainError::ArchivedWithParent
    );
    let _ = archived_child.restore_with_root(&id_root, now).unwrap();
    assert_eq!(archived_child.status(), GroupStatus::Active);
}

#[test]
fn book_group_transitions_enforce_archive_and_restore_rules() {
    let gid1 = GroupId::from_uuid(Uuid::now_v7());
    let gid2 = GroupId::from_uuid(Uuid::now_v7());
    let mut book = Book::new_local(
        BookId::from_uuid(Uuid::now_v7()),
        BookTitle::parse("Grouped Book").unwrap(),
        BookHash::new(blake3::hash(b"grouped-book")),
        BookType::EPUB,
        100,
    );

    // Idempotent move to None does nothing.
    assert!(book.move_to_group(None).unwrap().is_empty());

    // Move into gid1.
    let moved = book.move_to_group(Some(gid1.clone())).unwrap();
    assert_eq!(moved.fields(), BookFields::GROUP_ID | BookFields::UPDATED_AT);
    assert_eq!(book.group_id(), Some(&gid1));

    // Cascade archive sets archived_root_group_id and blocks standalone restore.
    let now = jiff::Timestamp::now();
    let _ = book.archive_with_group(gid1.clone(), now).unwrap();
    assert_eq!(book.archived_root_group_id(), Some(&gid1));
    assert_eq!(
        book.move_to_group(Some(gid2.clone())).unwrap_err(),
        BookDomainError::AlreadyArchived
    );
    assert_eq!(
        book.restore(BookTitle::parse("Grouped Book").unwrap(), Some(gid1.clone()))
            .unwrap_err(),
        BookDomainError::ArchivedWithGroup
    );
    assert_eq!(
        book.reparent_while_archived(Some(gid2)).unwrap_err(),
        BookDomainError::ArchivedWithGroup
    );

    // Group restore clears archived_at & archived_root_group_id while preserving group_id.
    let restored = book.restore_with_group(&gid1, now).unwrap();
    assert_eq!(
        restored.fields(),
        BookFields::ARCHIVED_AT | BookFields::ARCHIVED_ROOT_GROUP_ID | BookFields::UPDATED_AT
    );
    assert_eq!(book.status(), BookStatus::Active);
    assert_eq!(book.group_id(), Some(&gid1));
    assert_eq!(book.archived_root_group_id(), None);
}
