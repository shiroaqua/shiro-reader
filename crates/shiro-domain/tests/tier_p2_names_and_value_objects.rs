//! Phase 4 (`P4-004`): Tier P-2 reserved temporary prefix bypass attacks
//! (`Rule G-7(1)` / `附录 C.2`) and constrained `shiro-domain` value object
//! boundary rejection tests (`P2-006..P2-010`).

use shiro_domain::{
    ArchiveState, BookAuthor, BookDescription, BookId, BookIdentifier, BookLanguage,
    BookProgression, BookPublishedDate, BookPublisher, BookSubtitle, BookTitle, BookType,
    BookmarkId, BookmarkLabel, CompiledTagRegex, DomainError, EntityRef, FileSize, GroupId,
    GroupName, HighlightAppearance, HighlightColor, HighlightStyle, MAX_BOOK_AUTHORS,
    RESERVED_TEMP_NAME_PREFIX, ReadingUnitOffset, SpanId, SpanQuote, TagColor, TagId, TagName,
    TagValue, TagValueRule, Timestamp, temp_sentinel_name,
};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use uuid::Uuid;

const _: () = assert!(RESERVED_TEMP_NAME_PREFIX.len() == 12);
const _: () = assert!(MAX_BOOK_AUTHORS == 64);
const _: () = assert!(HighlightColor::MIN_ALPHA == 0x1A);

#[test]
fn tier_p2_reserved_prefix_and_whitespace_bypass_rejected_for_all_three_names() {
    assert_eq!(RESERVED_TEMP_NAME_PREFIX, "__shiro_tmp_");

    let bid = BookId::from_uuid(Uuid::from_u128(1));
    let bid_other = BookId::from_uuid(Uuid::from_u128(11));
    let gid = GroupId::from_uuid(Uuid::from_u128(2));
    let tid = TagId::from_uuid(Uuid::from_u128(3));
    let bmid = BookmarkId::from_uuid(Uuid::from_u128(4));
    let spid = SpanId::from_uuid(Uuid::from_u128(5));

    let book_sentinel = bid.temp_sentinel_name();
    let book_other_sentinel = bid_other.temp_sentinel_name();
    let group_sentinel = gid.temp_sentinel_name();
    let tag_sentinel = tid.temp_sentinel_name();
    let bookmark_sentinel = temp_sentinel_name(EntityRef::Bookmark(bmid));
    let span_sentinel = temp_sentinel_name(EntityRef::Span(spid));

    assert_eq!(book_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", bid.as_uuid()));
    assert_eq!(book_other_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", bid_other.as_uuid()));
    assert_eq!(group_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", gid.as_uuid()));
    assert_eq!(tag_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", tid.as_uuid()));
    assert_eq!(bookmark_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", bmid.as_uuid()));
    assert_eq!(span_sentinel, format!("{RESERVED_TEMP_NAME_PREFIX}{}", spid.as_uuid()));
    assert_ne!(book_sentinel, book_other_sentinel);
    assert_ne!(book_sentinel, group_sentinel);
    assert_ne!(group_sentinel, tag_sentinel);
    assert_ne!(bookmark_sentinel, span_sentinel);

    let attacks = [
        RESERVED_TEMP_NAME_PREFIX.to_owned(),
        format!("{RESERVED_TEMP_NAME_PREFIX}abc"),
        format!("  {RESERVED_TEMP_NAME_PREFIX}evil"),
        format!("\t{RESERVED_TEMP_NAME_PREFIX}evil\n"),
        format!("{RESERVED_TEMP_NAME_PREFIX}evil   "),
        format!("\t{RESERVED_TEMP_NAME_PREFIX}both  "),
        format!(" {RESERVED_TEMP_NAME_PREFIX}nl\n"),
        format!("\u{00A0}{RESERVED_TEMP_NAME_PREFIX}nbsp"),
        format!("\u{3000}{RESERVED_TEMP_NAME_PREFIX}ideo"),
        format!("\u{00A0}{RESERVED_TEMP_NAME_PREFIX}unicode_both\u{3000}"),
        book_sentinel,
        group_sentinel,
        tag_sentinel,
        bookmark_sentinel,
        span_sentinel,
    ];

    for raw in attacks {
        assert_eq!(BookTitle::parse(raw.clone()), Err(DomainError::ReservedNamePrefix));
        assert_eq!(GroupName::parse(raw.clone()), Err(DomainError::ReservedNamePrefix));
        assert_eq!(TagName::parse(raw.clone()), Err(DomainError::ReservedNamePrefix));

        let json = serde_json::to_string(&raw).expect("serialize attack string");
        assert!(serde_json::from_str::<BookTitle>(&json).is_err());
        assert!(serde_json::from_str::<GroupName>(&json).is_err());
        assert!(serde_json::from_str::<TagName>(&json).is_err());
    }

    assert_eq!(DomainError::ReservedNamePrefix.error_code(), ErrorCode::ReservedNamePrefix);
}

#[test]
fn split_suffix_allowed_and_path_separator_or_control_chars_rejected() {
    let title = BookTitle::parse("Dune (1)".to_owned()).expect("split suffix book title");
    assert_eq!(title.as_str(), "Dune (1)");
    let title_json = serde_json::to_string(&title).expect("serialize title");
    assert_eq!(serde_json::from_str::<BookTitle>(&title_json).expect("deserialize title"), title);

    let group = GroupName::parse("SciFi (2)".to_owned()).expect("split suffix group name");
    assert_eq!(group.as_str(), "SciFi (2)");
    let group_json = serde_json::to_string(&group).expect("serialize group");
    assert_eq!(serde_json::from_str::<GroupName>(&group_json).expect("deserialize group"), group);

    let tag = TagName::parse("Rust (3)".to_owned()).expect("split suffix tag name");
    assert_eq!(tag.as_str(), "Rust (3)");
    assert_eq!(TagName::parse("Reading List (1)".to_owned()).expect("spaced tag").as_str(), "Reading List (1)");
    let tag_json = serde_json::to_string(&tag).expect("serialize tag");
    assert_eq!(serde_json::from_str::<TagName>(&tag_json).expect("deserialize tag"), tag);

    for bad_group in ["a/b", "a\\b", "/leading", "trailing\\"] {
        assert_eq!(GroupName::parse(bad_group.to_owned()), Err(DomainError::InvalidGroupName));
        let json = serde_json::to_string(bad_group).expect("serialize bad group");
        assert!(serde_json::from_str::<GroupName>(&json).is_err());
    }

    for bad_common in ["", "   ", "\t\n", "  padded  ", " leading", "trailing ", "bad\x00name", "bad\x1fname", "a\nb"] {
        assert_eq!(BookTitle::parse(bad_common.to_owned()), Err(DomainError::InvalidBookTitle));
        assert_eq!(GroupName::parse(bad_common.to_owned()), Err(DomainError::InvalidGroupName));
        assert_eq!(TagName::parse(bad_common.to_owned()), Err(DomainError::InvalidTagName));

        let json = serde_json::to_string(bad_common).expect("serialize invalid name");
        assert!(serde_json::from_str::<BookTitle>(&json).is_err());
        assert!(serde_json::from_str::<GroupName>(&json).is_err());
        assert!(serde_json::from_str::<TagName>(&json).is_err());
    }
}

#[test]
fn tag_value_rules_compiled_regex_and_tag_color_boundaries() {
    let v_ok = TagValue::parse("2025".to_owned()).expect("valid tag value");
    let v_bad = TagValue::parse("abc".to_owned()).expect("valid tag value");
    assert_eq!(v_ok.as_str(), "2025");

    for bad_val in ["", "   ", " 2025", "2025 ", "bad\x00val"] {
        assert_eq!(TagValue::parse(bad_val.to_owned()), Err(DomainError::InvalidTagValue));
        let json = serde_json::to_string(bad_val).expect("serialize invalid tag value");
        assert!(serde_json::from_str::<TagValue>(&json).is_err());
    }

    assert_eq!(TagValueRule::FlagOnly.validate_value(None), Ok(()));
    assert_eq!(TagValueRule::FlagOnly.validate_value(Some(&v_ok)), Err(DomainError::TagRuleViolation));
    assert_eq!(TagValueRule::FreeText.validate_value(None), Err(DomainError::TagRuleViolation));
    assert_eq!(TagValueRule::FreeText.validate_value(Some(&v_ok)), Ok(()));

    assert!(matches!(CompiledTagRegex::compile(String::new()), Err(DomainError::InvalidTagRegex(_))));
    assert!(matches!(CompiledTagRegex::compile("[unclosed".to_owned()), Err(DomainError::InvalidTagRegex(_))));

    let regex = CompiledTagRegex::compile(r"^\d{4}$".to_owned()).expect("valid regex");
    let regex_dup = CompiledTagRegex::compile(r"^\d{4}$".to_owned()).expect("duplicate regex");
    assert_eq!(regex, regex_dup);
    assert_eq!(regex.pattern(), r"^\d{4}$");
    assert!(regex.is_match("2025"));
    assert!(!regex.is_match("abc"));

    let rule = TagValueRule::RegexConstrained(regex);
    assert_eq!(rule.validate_value(Some(&v_ok)), Ok(()));
    assert_eq!(rule.validate_value(Some(&v_bad)), Err(DomainError::TagRuleViolation));
    assert_eq!(rule.validate_value(None), Err(DomainError::TagRuleViolation));

    let tag_color = TagColor::parse("#1A2B3C".to_owned()).expect("hex color");
    assert_eq!(tag_color.as_str().len(), 7);
    assert!(tag_color.as_str().eq_ignore_ascii_case("#1A2B3C"));
    assert!(TagColor::parse("#00ff99".to_owned()).is_ok());
    for bad_color in ["1A2B3C", "#FFF", "#1A2B3CFF", "#1A2B3G", " #1A2B3C", ""] {
        assert_eq!(TagColor::parse(bad_color.to_owned()), Err(DomainError::InvalidTagColor));
        let json = serde_json::to_string(bad_color).expect("serialize invalid tag color");
        assert!(serde_json::from_str::<TagColor>(&json).is_err());
    }
}

#[test]
fn book_metadata_seven_value_objects_and_published_date_leap_year_boundaries() {
    assert_eq!(BookSubtitle::parse("A Novel".to_owned()).expect("subtitle").as_str(), "A Novel");
    assert_eq!(BookAuthor::parse("Frank Herbert".to_owned()).expect("author").as_str(), "Frank Herbert");
    assert_eq!(BookPublisher::parse("Chilton Books".to_owned()).expect("publisher").as_str(), "Chilton Books");
    assert!(BookLanguage::parse("en-US".to_owned()).is_ok());
    assert!(BookDescription::parse("Desert planet chronicle.".to_owned()).is_ok());
    assert_eq!(
        BookIdentifier::parse("978-0-441-17271-9".to_owned()).expect("identifier").as_str(),
        "978-0-441-17271-9"
    );

    let max_authors: Vec<BookAuthor> = (0..MAX_BOOK_AUTHORS)
        .map(|idx| BookAuthor::parse(format!("Author {idx}")).expect("author"))
        .collect();
    assert_eq!(max_authors.len(), MAX_BOOK_AUTHORS);

    for bad_text in ["", "   ", "bad\x00value"] {
        assert!(matches!(BookSubtitle::parse(bad_text.to_owned()), Err(DomainError::InvalidBookMetadata { .. })));
        assert!(matches!(BookAuthor::parse(bad_text.to_owned()), Err(DomainError::InvalidBookMetadata { .. })));
        assert!(matches!(BookPublisher::parse(bad_text.to_owned()), Err(DomainError::InvalidBookMetadata { .. })));
        assert!(matches!(BookLanguage::parse(bad_text.to_owned()), Err(DomainError::InvalidBookMetadata { .. })));
        assert!(matches!(BookDescription::parse(bad_text.to_owned()), Err(DomainError::InvalidBookMetadata { .. })));
        assert!(matches!(BookIdentifier::parse(bad_text.to_owned()), Err(DomainError::InvalidBookMetadata { .. })));
    }

    let year = BookPublishedDate::parse("2024").expect("year");
    assert_eq!(year, BookPublishedDate::Year(2024));
    assert_eq!(year.format_iso(), "2024");
    let year_month = BookPublishedDate::parse("2024-02").expect("year-month");
    assert_eq!(year_month, BookPublishedDate::YearMonth { year: 2024, month: 2 });
    assert_eq!(year_month.format_iso(), "2024-02");
    let leap = BookPublishedDate::parse("2024-02-29").expect("leap day");
    assert_eq!(leap, BookPublishedDate::Date { year: 2024, month: 2, day: 29 });
    assert_eq!(leap.format_iso(), "2024-02-29");
    assert!(BookPublishedDate::parse("2000-02-29").is_ok());

    for bad_date in ["2023-02-29", "1900-02-29", "2024-13", "2024-00", "2024-04-31", "", "invalid"] {
        assert!(matches!(
            BookPublishedDate::parse(bad_date),
            Err(DomainError::InvalidBookMetadata { .. })
        ));
    }
}

#[test]
fn primitives_locator_floats_and_annotation_appearance_boundaries() {
    let max_size = i64::MAX.cast_unsigned();
    let ok_size = FileSize::try_new(max_size).expect("i64::MAX file size");
    assert_eq!(ok_size.as_u64(), max_size);
    assert_eq!(ok_size.as_i64(), i64::MAX);
    assert_eq!(FileSize::try_new(0).expect("zero size").as_u64(), 0);
    assert_eq!(FileSize::try_new(max_size + 1), Err(DomainError::FileSizeOutOfRange(max_size + 1)));
    assert_eq!(FileSize::try_new(u64::MAX), Err(DomainError::FileSizeOutOfRange(u64::MAX)));

    assert_eq!(BookType::from_container_byte(0), Ok(BookType::Pdf));
    assert_eq!(BookType::from_container_byte(1), Ok(BookType::Epub));
    assert_eq!(BookType::from_container_byte(2), Err(DomainError::UnsupportedBookTypeByte(2)));
    assert_eq!(BookType::Pdf.to_container_byte(), 0);
    assert_eq!(BookType::Epub.to_container_byte(), 1);
    assert_eq!(BookType::Pdf.as_str(), "PDF");
    assert_eq!(BookType::Epub.as_str(), "EPUB");
    assert_eq!(BookType::parse_str("PDF"), Ok(BookType::Pdf));
    assert_eq!(BookType::parse_str("EPUB"), Ok(BookType::Epub));
    assert_eq!(
        BookType::parse_str("MOBI"),
        Err(DomainError::UnsupportedBookTypeLabel("MOBI".to_owned()))
    );

    let archived = ArchiveState::Archived { archived_at: Timestamp::from_millis(42) };
    assert!(archived.is_archived());
    assert_eq!(archived.archived_at(), Some(Timestamp::from_millis(42)));
    assert!(!ArchiveState::Active.is_archived());
    assert_eq!(ArchiveState::Active.archived_at(), None);

    assert!(ReadingUnitOffset::try_new(0.0).is_ok());
    assert!(ReadingUnitOffset::try_new(1.0).is_ok());
    for bad_offset in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.01, 1.01] {
        assert!(matches!(ReadingUnitOffset::try_new(bad_offset), Err(DomainError::InvalidLocator { .. })));
    }

    assert!(BookProgression::try_new(0.0).is_ok());
    assert!(BookProgression::try_new(1.0).is_ok());
    for bad_prog in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.01, 1.01] {
        assert!(matches!(BookProgression::try_new(bad_prog), Err(DomainError::InvalidLocator { .. })));
    }

    assert_eq!(BookmarkLabel::parse("Chapter 1".to_owned()).expect("label").as_str(), "Chapter 1");
    assert_eq!(SpanQuote::parse("Fear is the mind-killer.".to_owned()).expect("quote").as_str(), "Fear is the mind-killer.");
    for bad_ann in ["", "   ", "bad\x00ann"] {
        assert!(matches!(BookmarkLabel::parse(bad_ann.to_owned()), Err(DomainError::InvalidAnnotation { .. })));
        assert!(matches!(SpanQuote::parse(bad_ann.to_owned()), Err(DomainError::InvalidAnnotation { .. })));
    }

    let min_alpha = HighlightColor::parse("#FFCC001A".to_owned()).expect("min alpha highlight color");
    assert!(min_alpha.as_str().eq_ignore_ascii_case("#FFCC001A"));
    let color = HighlightColor::parse("#FFCC0080".to_owned()).expect("highlight color");
    assert!(HighlightColor::parse("#FFCC00FF".to_owned()).is_ok());
    for bad_hl_color in ["#FFCC0019", "#FFCC0000", "FFCC0080", "#GGGGGGFF", ""] {
        assert!(matches!(
            HighlightColor::parse(bad_hl_color.to_owned()),
            Err(DomainError::InvalidAnnotation { .. })
        ));
    }

    let hl = HighlightAppearance::Highlight { color: color.clone() };
    assert_eq!(hl.style(), HighlightStyle::Highlight);
    assert_eq!(hl.color(), Some(&color));

    let ul = HighlightAppearance::Underline { color: color.clone() };
    assert_eq!(ul.style(), HighlightStyle::Underline);
    assert_eq!(ul.color(), Some(&color));

    let wavy = HighlightAppearance::WavyUnderline { color: color.clone() };
    assert_eq!(wavy.style(), HighlightStyle::WavyUnderline);
    assert_eq!(wavy.color(), Some(&color));

    let strike_none = HighlightAppearance::Strikethrough { color: None };
    assert_eq!(strike_none.style(), HighlightStyle::Strikethrough);
    assert_eq!(strike_none.color(), None);

    let strike_some = HighlightAppearance::Strikethrough { color: Some(color.clone()) };
    assert_eq!(strike_some.style(), HighlightStyle::Strikethrough);
    assert_eq!(strike_some.color(), Some(&color));
}
