//! Rule G-7(2), Rule G-9(2), and VETO-6.5 contract & property tests for
//! [`CanonicalStem`], [`FlatGroupTree`], and [`FlatTagTree`].

use std::collections::HashSet;
use std::num::NonZeroU64;

use proptest::prelude::*;
use shiro_domain::{
    CanonicalStem, FlatGroupTree, FlatTagTree, GroupId, GroupTopoNode, TagId, TagTopoNode,
};
use uuid::Uuid;

fn gid(n: u128) -> GroupId { GroupId::from_uuid(Uuid::from_u128(n)) }
fn tid(n: u128) -> TagId { TagId::from_uuid(Uuid::from_u128(n)) }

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

#[test]
fn flat_group_tree_effective_archive_and_cycle_checks_on_acyclic_hierarchy() {
    let (g1, g2, g3, g4) = (gid(1), gid(2), gid(3), gid(4));
    let root_archived = FlatGroupTree::from_nodes([
        GroupTopoNode { id: g1, parent_id: None, archived: true },
        GroupTopoNode { id: g2, parent_id: Some(g1), archived: false },
        GroupTopoNode { id: g3, parent_id: Some(g2), archived: false },
        GroupTopoNode { id: g4, parent_id: Some(g1), archived: false },
    ]);
    assert_eq!(root_archived.get(g2).map(|n| n.parent_id), Some(Some(g1)));
    assert_eq!(root_archived.children_of(None), &[g1]);
    let g1_children = root_archived.children_of(Some(g1));
    assert_eq!(g1_children.len(), 2);
    assert!(g1_children.contains(&g2) && g1_children.contains(&g4));
    assert!(root_archived.ancestors_with_guard(None).is_empty());
    assert_eq!(root_archived.ancestors_with_guard(Some(g3)), vec![g3, g2, g1]);

    assert!(root_archived.is_effective_archived(Some(g3), false));
    assert!(root_archived.is_effective_archived(Some(g4), false));
    assert!(root_archived.is_effective_archived(None, true));
    assert!(!root_archived.is_effective_archived(None, false));
    assert!(!root_archived.is_effective_archived(Some(gid(999)), false));
    assert!(root_archived.is_effective_archived(Some(gid(999)), true));

    assert!(root_archived.would_create_cycle(g1, Some(g3)));
    assert!(root_archived.would_create_cycle(g1, Some(g2)));
    assert!(root_archived.would_create_cycle(g1, Some(g1)));
    assert!(!root_archived.would_create_cycle(g3, None));
    assert!(!root_archived.would_create_cycle(g3, Some(g1)));
    assert!(!root_archived.would_create_cycle(g3, Some(g4)));

    // Archiving a middle node affects only its subtree, not its parent or sibling branch.
    let mid_archived = FlatGroupTree::from_nodes([
        GroupTopoNode { id: g1, parent_id: None, archived: false },
        GroupTopoNode { id: g2, parent_id: Some(g1), archived: true },
        GroupTopoNode { id: g3, parent_id: Some(g2), archived: false },
        GroupTopoNode { id: g4, parent_id: Some(g1), archived: false },
    ]);
    assert!(!mid_archived.is_effective_archived(Some(g1), false));
    assert!(!mid_archived.is_effective_archived(Some(g4), false));
    assert!(mid_archived.is_effective_archived(Some(g4), true));
    assert!(mid_archived.is_effective_archived(Some(g2), false));
    assert!(mid_archived.is_effective_archived(Some(g3), false));

    // Acyclic multi-level FlatTagTree MUST populate both nodes (`get`) and `children_of` adjacency.
    let (t1, t2, t3, t4) = (tid(1), tid(2), tid(3), tid(4));
    let tag_tree = FlatTagTree::from_nodes([
        TagTopoNode { id: t1, parent_id: None },
        TagTopoNode { id: t2, parent_id: Some(t1) },
        TagTopoNode { id: t3, parent_id: Some(t2) },
        TagTopoNode { id: t4, parent_id: Some(t1) },
    ]);
    assert_eq!(tag_tree.get(t1).map(|n| n.parent_id), Some(None));
    assert_eq!(tag_tree.get(t2).map(|n| n.parent_id), Some(Some(t1)));
    assert_eq!(tag_tree.get(t3).map(|n| n.parent_id), Some(Some(t2)));
    assert_eq!(tag_tree.get(t4).map(|n| n.parent_id), Some(Some(t1)));
    assert_eq!(tag_tree.get(tid(999)), None);
    assert_eq!(tag_tree.children_of(None), &[t1]);
    let t1_children = tag_tree.children_of(Some(t1));
    assert_eq!(t1_children.len(), 2);
    assert!(t1_children.contains(&t2) && t1_children.contains(&t4));
    assert_eq!(tag_tree.children_of(Some(t2)), &[t3]);
    assert!(tag_tree.children_of(Some(t3)).is_empty());
    assert!(tag_tree.children_of(Some(t4)).is_empty());
    assert!(tag_tree.children_of(Some(tid(999))).is_empty());
    assert_eq!(tag_tree.ancestors_with_guard(Some(t3)), vec![t3, t2, t1]);
    assert!(tag_tree.would_create_cycle(t1, Some(t3)));
    assert!(!tag_tree.would_create_cycle(t3, Some(t4)));
}

#[test]
fn flat_trees_synthetic_cycles_terminate_via_visited_guard() {
    let (g1, g2, g3, g4, g5) = (gid(1), gid(2), gid(3), gid(4), gid(5));

    // Self-loop group (A -> A)
    let self_loop = FlatGroupTree::from_nodes([
        GroupTopoNode { id: g1, parent_id: Some(g1), archived: false },
        GroupTopoNode { id: g2, parent_id: None, archived: false },
    ]);
    assert_eq!(self_loop.ancestors_with_guard(Some(g1)), vec![g1]);
    assert!(!self_loop.is_effective_archived(Some(g1), false));
    assert!(self_loop.is_effective_archived(Some(g1), true));
    assert!(self_loop.would_create_cycle(g1, Some(g1)));
    assert!(!self_loop.would_create_cycle(g2, Some(g1)));

    // Binary cycle group (A <-> B) with one archived node
    let two_cycle = FlatGroupTree::from_nodes([
        GroupTopoNode { id: g1, parent_id: Some(g2), archived: false },
        GroupTopoNode { id: g2, parent_id: Some(g1), archived: true },
    ]);
    assert_eq!(two_cycle.ancestors_with_guard(Some(g1)), vec![g1, g2]);
    assert!(two_cycle.is_effective_archived(Some(g1), false));
    assert!(two_cycle.would_create_cycle(g1, Some(g2)));

    // Ternary cycle (g1 -> g2 -> g3 -> g1) + lasso tail (g4 -> g1) + unrelated node g5
    let three_cycle = FlatGroupTree::from_nodes([
        GroupTopoNode { id: g1, parent_id: Some(g2), archived: false },
        GroupTopoNode { id: g2, parent_id: Some(g3), archived: false },
        GroupTopoNode { id: g3, parent_id: Some(g1), archived: false },
        GroupTopoNode { id: g4, parent_id: Some(g1), archived: false },
        GroupTopoNode { id: g5, parent_id: None, archived: false },
    ]);
    assert_eq!(three_cycle.ancestors_with_guard(Some(g1)), vec![g1, g2, g3]);
    assert_eq!(three_cycle.ancestors_with_guard(Some(g4)), vec![g4, g1, g2, g3]);
    assert!(!three_cycle.is_effective_archived(Some(g1), false));
    assert!(!three_cycle.is_effective_archived(Some(g4), false));
    assert!(three_cycle.would_create_cycle(g1, Some(g3)));
    assert!(!three_cycle.would_create_cycle(g5, Some(g1)));

    // FlatTagTree self-loop, binary cycle, and ternary cycle MUST terminate via visited guard
    let (t1, t2, t3, t4) = (tid(1), tid(2), tid(3), tid(4));
    let tag_self = FlatTagTree::from_nodes([TagTopoNode { id: t1, parent_id: Some(t1) }]);
    assert_eq!(tag_self.ancestors_with_guard(Some(t1)), vec![t1]);
    assert!(tag_self.would_create_cycle(t1, Some(t1)));

    let tag_two = FlatTagTree::from_nodes([
        TagTopoNode { id: t1, parent_id: Some(t2) },
        TagTopoNode { id: t2, parent_id: Some(t1) },
    ]);
    assert_eq!(tag_two.ancestors_with_guard(Some(t1)), vec![t1, t2]);
    assert!(tag_two.would_create_cycle(t1, Some(t2)));
    assert!(!tag_two.would_create_cycle(t1, None));

    let tag_three = FlatTagTree::from_nodes([
        TagTopoNode { id: t1, parent_id: Some(t2) },
        TagTopoNode { id: t2, parent_id: Some(t3) },
        TagTopoNode { id: t3, parent_id: Some(t1) },
        TagTopoNode { id: t4, parent_id: None },
    ]);
    assert!(tag_three.ancestors_with_guard(None).is_empty());
    assert_eq!(tag_three.ancestors_with_guard(Some(t1)), vec![t1, t2, t3]);
    assert!(tag_three.would_create_cycle(t1, Some(t3)));
    assert!(!tag_three.would_create_cycle(t4, Some(t1)));
}

proptest! {
    #[test]
    fn prop_flat_trees_arbitrary_graphs_terminate_with_unique_ancestors(
        specs in (1_u8..=12).prop_flat_map(|n| {
            prop::collection::vec((prop::option::of(0_u8..n), any::<bool>()), usize::from(n))
        }),
    ) {
        let gids: Vec<GroupId> = (1_u8..).zip(&specs).map(|(i, _)| gid(u128::from(i))).collect();
        let tids: Vec<TagId> = (1_u8..).zip(&specs).map(|(i, _)| tid(u128::from(i))).collect();
        let group_tree = FlatGroupTree::from_nodes((1_u8..).zip(&specs).map(|(i, &(p, archived))| {
            GroupTopoNode { id: gid(u128::from(i)), parent_id: p.map(|k| gid(u128::from(k) + 1)), archived }
        }));
        let tag_tree = FlatTagTree::from_nodes((1_u8..).zip(&specs).map(|(i, &(p, _))| {
            TagTopoNode { id: tid(u128::from(i)), parent_id: p.map(|k| tid(u128::from(k) + 1)) }
        }));

        for (&g, &t) in gids.iter().zip(tids.iter()) {
            let g_node = group_tree.get(g).expect("group node present");
            prop_assert!(group_tree.children_of(g_node.parent_id).contains(&g));

            let g_chain = group_tree.ancestors_with_guard(Some(g));
            let g_unique: HashSet<GroupId> = g_chain.iter().copied().collect();
            prop_assert_eq!(g_chain.first().copied(), Some(g));
            prop_assert_eq!(g_unique.len(), g_chain.len());
            prop_assert!(g_chain.len() <= specs.len());
            let expected = g_chain.iter().any(|id| group_tree.get(*id).is_some_and(|n| n.archived));
            prop_assert_eq!(group_tree.is_effective_archived(Some(g), false), expected);
            prop_assert!(group_tree.is_effective_archived(Some(g), true));
            prop_assert!(!group_tree.would_create_cycle(g, None));
            prop_assert!(group_tree.would_create_cycle(g, Some(g)));

            let t_node = tag_tree.get(t).expect("tag node present");
            prop_assert!(tag_tree.children_of(t_node.parent_id).contains(&t));

            let t_chain = tag_tree.ancestors_with_guard(Some(t));
            let t_unique: HashSet<TagId> = t_chain.iter().copied().collect();
            prop_assert_eq!(t_chain.first().copied(), Some(t));
            prop_assert_eq!(t_unique.len(), t_chain.len());
            prop_assert!(t_chain.len() <= specs.len());
            prop_assert!(!tag_tree.would_create_cycle(t, None));
            prop_assert!(tag_tree.would_create_cycle(t, Some(t)));
        }

        for (&g_src, &t_src) in gids.iter().zip(tids.iter()) {
            for (&g_dst, &t_dst) in gids.iter().zip(tids.iter()) {
                let g_hit = group_tree.ancestors_with_guard(Some(g_dst)).contains(&g_src);
                prop_assert_eq!(group_tree.would_create_cycle(g_src, Some(g_dst)), g_hit);
                let t_hit = tag_tree.ancestors_with_guard(Some(t_dst)).contains(&t_src);
                prop_assert_eq!(tag_tree.would_create_cycle(t_src, Some(t_dst)), t_hit);
            }
        }
    }
}
