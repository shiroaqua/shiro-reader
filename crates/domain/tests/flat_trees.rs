//! Rule G-9(2) contract & property tests for [`FlatGroupTree`] and [`FlatTagTree`].

use std::collections::HashSet;

use domain::{FlatGroupTree, FlatTagTree, GroupId, GroupTopoNode, TagId, TagTopoNode};
use proptest::prelude::*;
use uuid::Uuid;

fn gid(n: u128) -> GroupId { GroupId::from(Uuid::from_u128(n)) }
fn tid(n: u128) -> TagId { TagId::from(Uuid::from_u128(n)) }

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
