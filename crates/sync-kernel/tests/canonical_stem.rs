//! Rule G-7(2) contract & property tests for [`CanonicalStem`].

use std::num::NonZeroU64;

use proptest::prelude::*;
use sync_kernel::CanonicalStem;

#[test]
fn canonical_stem_edge_cases_including_zero_leading_zeros_nested_and_u64_max() {
    let s1 = CanonicalStem::parse_from_name("Name (1)");
    assert_eq!(s1.base(), "Name");
    assert_eq!(s1.suffix(), NonZeroU64::new(1));
    assert_eq!(s1.format_with_suffix(None), "Name");
    assert_eq!(s1.format_with_suffix(NonZeroU64::new(2)), "Name (2)");

    // Non-canonical inputs MUST be treated as literal (s, None) with zero truncation/panic.
    for literal in [
        "", "Name", " (1)", "(1)", "Name (0)", "Name (01)", "Name (007)", "Name (0009)",
        "Name (-1)", "Name (+1)", "Name ( 1)", "Name (1 )", "Name ( 1 )", "Name(1)",
        "Name ()", "Name (1) ", "Name (1a)", "Name (\u{0661})", "Name (\u{FF11})",
        "Name (18446744073709551616)",      // u64::MAX + 1
        "Name (9999999999999999999999999)", // far above u64::MAX
        "Name (1) (0)", "Name (1) (01)", "Name (1) (18446744073709551616)",
    ] {
        let parsed = CanonicalStem::parse_from_name(literal);
        assert_eq!(parsed.base(), literal, "expected literal base for {literal:?}");
        assert_eq!(parsed.suffix(), None, "expected None suffix for {literal:?}");
        assert_eq!(parsed.format_with_suffix(None), literal);
    }

    let huge_digits = format!("Name ({})", "9".repeat(128));
    let huge_parsed = CanonicalStem::parse_from_name(&huge_digits);
    assert_eq!(huge_parsed.base(), huge_digits);
    assert_eq!(huge_parsed.suffix(), None);

    // Nested parens parse ONLY the rightmost canonical suffix.
    for (input, expected_base, expected_suffix) in [
        ("Name (1) (2)", "Name (1)", 2_u64),
        ("Name (0) (1)", "Name (0)", 1_u64),
        ("Name (01) (3)", "Name (01)", 3_u64),
    ] {
        let nested = CanonicalStem::parse_from_name(input);
        assert_eq!(nested.base(), expected_base);
        assert_eq!(nested.suffix(), NonZeroU64::new(expected_suffix));
        assert_eq!(nested.format_with_suffix(nested.suffix()), input);
    }

    // Exact u64::MAX boundary.
    let max_str = format!("Name ({})", u64::MAX);
    let max_stem = CanonicalStem::parse_from_name(&max_str);
    assert_eq!(max_stem.base(), "Name");
    assert_eq!(max_stem.suffix(), NonZeroU64::new(u64::MAX));
    assert_eq!(max_stem.format_with_suffix(None), "Name");
    assert_eq!(max_stem.format_with_suffix(NonZeroU64::new(u64::MAX)), max_str);

    // Fallback literal base produced when colliding at u64::MAX.
    let overflow_fallback = format!("Name ({}) (1)", u64::MAX);
    let fb_stem = CanonicalStem::parse_from_name(&overflow_fallback);
    assert_eq!(fb_stem.base(), max_str);
    assert_eq!(fb_stem.suffix(), NonZeroU64::new(1));
    assert_eq!(fb_stem.format_with_suffix(NonZeroU64::new(1)), overflow_fallback);

    // Formatting a literal stem with a suffix yields a canonically re-parseable name.
    let appended = CanonicalStem::parse_from_name("Name (0)").format_with_suffix(NonZeroU64::new(1));
    assert_eq!(appended, "Name (0) (1)");
    let reparsed = CanonicalStem::parse_from_name(&appended);
    assert_eq!(reparsed.base(), "Name (0)");
    assert_eq!(reparsed.suffix(), NonZeroU64::new(1));
}

proptest! {
    #[test]
    fn prop_canonical_stem_roundtrips_all_non_zero_u64(
        base in "[A-Za-z0-9_\\-]{1,24}",
        suffix in 1_u64..=u64::MAX,
    ) {
        let rendered = format!("{base} ({suffix})");
        let parsed = CanonicalStem::parse_from_name(&rendered);
        prop_assert_eq!(parsed.base(), base.as_str());
        prop_assert_eq!(parsed.suffix(), NonZeroU64::new(suffix));
        prop_assert_eq!(parsed.format_with_suffix(None), base);
        prop_assert_eq!(parsed.format_with_suffix(NonZeroU64::new(suffix)), rendered);
    }

    #[test]
    fn prop_canonical_stem_leading_zeros_always_literal(
        base in "[A-Za-z0-9_\\-]{1,16}",
        zeros in "0{1,6}",
        tail in "[0-9]{0,18}",
    ) {
        let rendered = format!("{base} ({zeros}{tail})");
        let parsed = CanonicalStem::parse_from_name(&rendered);
        prop_assert_eq!(parsed.base(), rendered.as_str());
        prop_assert_eq!(parsed.suffix(), None);
    }

    #[test]
    fn prop_canonical_stem_above_u64_max_always_literal(
        base in "[A-Za-z0-9_\\-]{1,16}",
        overflow in (u128::from(u64::MAX) + 1)..=u128::MAX,
    ) {
        let rendered = format!("{base} ({overflow})");
        let parsed = CanonicalStem::parse_from_name(&rendered);
        prop_assert_eq!(parsed.base(), rendered.as_str());
        prop_assert_eq!(parsed.suffix(), None);
    }

    #[test]
    fn prop_canonical_stem_nested_parses_rightmost_only(
        base in "[A-Za-z0-9_\\-]{1,16}",
        inner in 1_u64..=u64::MAX,
        outer in 1_u64..=u64::MAX,
    ) {
        let inner_name = format!("{base} ({inner})");
        let rendered = format!("{inner_name} ({outer})");
        let parsed = CanonicalStem::parse_from_name(&rendered);
        prop_assert_eq!(parsed.base(), inner_name.as_str());
        prop_assert_eq!(parsed.suffix(), NonZeroU64::new(outer));
    }

    #[test]
    fn prop_canonical_stem_arbitrary_input_format_identity(raw in ".*") {
        let parsed = CanonicalStem::parse_from_name(&raw);
        if parsed.suffix().is_some() {
            prop_assert!(!parsed.base().is_empty());
        }
        prop_assert_eq!(parsed.format_with_suffix(parsed.suffix()), raw);
    }
}
