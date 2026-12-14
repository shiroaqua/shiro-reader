mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{
    InMemoryCas, KernelWorld, all_permutations, book_id, env, fsize, gname, group_id, hash, hlc,
    title,
};
use proptest::prelude::*;
use shiro_domain::{BookId, BookTitle, BookType, GroupId, PageCount};
use shiro_protocol::{CommandEnvelope, Hlc, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, AttrKey, ReconciliationKind};

fn chain_name(choice: usize) -> &'static str {
    match choice {
        0 => "Alpha",
        1 => "Alpha (1)",
        _ => "Alpha (2)",
    }
}

fn slot_title(base: &str, k: u64) -> BookTitle {
    if k == 0 { title(base) } else { title(&format!("{base} ({k})")) }
}

fn build_book_cmds(
    group: Option<GroupId>,
    specs: &[(u128, u64, u128, &str)],
) -> (InMemoryCas, Vec<CommandEnvelope>) {
    let h = hash(1);
    let cas = InMemoryCas::default().with_entry(h, BookType::Epub, fsize(1024));
    let cmds = specs
        .iter()
        .enumerate()
        .map(|(idx, &(bid_n, wall, dev_n, name))| {
            env(
                (idx + 10) as u128,
                1_000 + idx as i64,
                hlc(wall, 0, dev_n),
                LibraryCommand::AddBook {
                    book_id: book_id(bid_n),
                    file_hash: h,
                    book_type: BookType::Epub,
                    file_size: fsize(1024),
                    page_count: PageCount::new(10),
                    title: title(name),
                    group_id: group,
                },
            )
        })
        .collect();
    (cas, cmds)
}

fn expected_chain_slots(specs: &[(u128, u64, u128, u64)]) -> BTreeMap<BookId, (Hlc, u64)> {
    let mut ranked: Vec<(Hlc, BookId, u64)> = specs
        .iter()
        .map(|&(bid_n, wall, dev_n, k0)| (hlc(wall, 0, dev_n), book_id(bid_n), k0))
        .collect();
    ranked.sort_by_key(|&(h, bid, _)| (h, bid));

    let mut occupied = BTreeSet::new();
    let mut assigned = BTreeMap::new();
    for (h, bid, k0) in ranked {
        let mut slot = k0;
        while !occupied.insert(slot) {
            slot += 1;
        }
        assigned.insert(bid, (h, slot));
    }
    assigned
}

fn assert_all_permutations_converge(
    base: &KernelWorld,
    cas: &InMemoryCas,
    cmds: &[CommandEnvelope],
) -> KernelWorld {
    let perms = all_permutations(cmds);
    let Some((first, rest)) = perms.split_first() else {
        return base.clone();
    };
    let expected = base.replay_sequence(cas, first);
    assert_eq!(expected.snapshot.books.len(), expected.snapshot.book_directory.len());
    let mut seen = BTreeSet::new();
    for (bid, book) in &expected.snapshot.books {
        assert_eq!(
            expected.snapshot.book_directory.get(bid),
            Some(&(book.group_id, book.title.clone())),
            "book_directory diverged from BookSnapshot"
        );
        assert!(seen.insert((book.group_id, book.title.clone())), "duplicate title in group!");
    }
    for perm in rest {
        let actual = base.replay_sequence(cas, perm);
        assert_eq!(actual, expected, "Rule G-7 n! permutation divergence detected");
    }
    expected
}

fn assert_chain_convergence(in_group: bool, raw_specs: &[(u128, u64, u128, usize)]) {
    let mut base = KernelWorld::default();
    let target_group = if in_group {
        let g = group_id(1);
        let _ = base.apply_and_fold(
            &InMemoryCas::default(),
            &env(1, 10, hlc(10, 0, 1), LibraryCommand::CreateGroup {
                group_id: g,
                name: gname("Shelf"),
                parent_id: None,
            }),
        );
        Some(g)
    } else {
        None
    };

    let cmd_specs: Vec<(u128, u64, u128, &str)> = raw_specs
        .iter()
        .map(|&(bid_n, wall, dev_n, choice)| (bid_n, wall, dev_n, chain_name(choice)))
        .collect();
    let slot_specs: Vec<(u128, u64, u128, u64)> = raw_specs
        .iter()
        .map(|&(bid_n, wall, dev_n, choice)| (bid_n, wall, dev_n, choice as u64))
        .collect();
    let (cas, cmds) = build_book_cmds(target_group, &cmd_specs);
    let settled = assert_all_permutations_converge(&base, &cas, &cmds);

    for (bid, (expected_h, expected_k)) in expected_chain_slots(&slot_specs) {
        assert_eq!(
            settled.snapshot.books.get(&bid).map(|b| (b.group_id, &b.title)),
            Some((target_group, &slot_title("Alpha", expected_k))),
            "smaller (BookTitle HLC, BookId) must win smaller slot k"
        );
        assert_eq!(settled.attr_hlc.get(AttrKey::BookTitle(bid)), Some(expected_h));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn prop_books_same_group_and_root_converge_across_all_n_factorial_permutations(
        n in 2usize..=5,
        in_group in any::<bool>(),
        walls in prop::collection::vec(100u64..10_000, 5),
        name_choices in prop::collection::vec(0usize..3, 5),
    ) {
        let specs: Vec<(u128, u64, u128, usize)> = (0..n)
            .map(|i| ((i + 1) as u128, walls[i], (i + 1) as u128, name_choices[i]))
            .collect();
        assert_chain_convergence(in_group, &specs);
    }

    #[test]
    fn prop_books_equal_hlc_tie_breaks_by_book_id_across_permutations(
        n in 2usize..=4,
        in_group in any::<bool>(),
        walls in prop::collection::vec(500u64..503, 4),
        name_choices in prop::collection::vec(0usize..3, 4),
    ) {
        let specs: Vec<(u128, u64, u128, usize)> = (0..n)
            .map(|i| ((i + 1) as u128, walls[i], 1, name_choices[i]))
            .collect();
        assert_chain_convergence(in_group, &specs);
    }
}

#[test]
fn books_tie_break_by_id_cross_group_isolation_archived_uniqueness_and_u64_max_overflow() {
    let h = hash(2);
    let cas = InMemoryCas::default().with_entry(h, BookType::Pdf, fsize(256));
    let (g1, g2) = (group_id(1), group_id(2));
    let mut base = KernelWorld::default();
    for (seq, g, name) in [(1, g1, "G1"), (2, g2, "G2")] {
        let _ = base.apply_and_fold(
            &cas,
            &env(seq, 10 + seq as i64, hlc(10 + seq as u64, 0, 1), LibraryCommand::CreateGroup {
                group_id: g,
                name: gname(name),
                parent_id: None,
            }),
        );
    }

    let add_pdf = |seq: u128, ms: i64, stamp: Hlc, bid: u128, name: &str, grp: Option<GroupId>| {
        env(seq, ms, stamp, LibraryCommand::AddBook {
            book_id: book_id(bid),
            file_hash: h,
            book_type: BookType::Pdf,
            file_size: fsize(256),
            page_count: PageCount::new(1),
            title: title(name),
            group_id: grp,
        })
    };

    // 1) Equal HLC tie-breaks deterministically by BookId ascending
    let tied = vec![
        add_pdf(10, 100, hlc(500, 0, 1), 1, "Tie", None),
        add_pdf(11, 100, hlc(500, 0, 1), 2, "Tie", None),
    ];
    let settled = assert_all_permutations_converge(&base, &cas, &tied);
    assert_eq!(settled.snapshot.books[&book_id(1)].title, title("Tie"));
    assert_eq!(settled.snapshot.books[&book_id(2)].title, title("Tie (1)"));

    // 2) Cross-group isolation: identical title in None, Some(g1), and Some(g2) MUST NOT collide
    let mut w_iso = base.clone();
    assert!(matches!(w_iso.apply_and_fold(&cas, &tied[0]), AdjudicationOutcome::OrthogonalMerge(_)));
    let out_g1 = w_iso.apply_and_fold(&cas, &add_pdf(12, 110, hlc(600, 0, 1), 3, "Tie", Some(g1)));
    let out_g2 = w_iso.apply_and_fold(&cas, &add_pdf(13, 115, hlc(610, 0, 1), 4, "Tie", Some(g2)));
    assert!(matches!(out_g1, AdjudicationOutcome::OrthogonalMerge(_)));
    assert!(matches!(out_g2, AdjudicationOutcome::OrthogonalMerge(_)));
    assert_eq!(w_iso.snapshot.books[&book_id(1)].title, title("Tie"));
    assert_eq!(w_iso.snapshot.books[&book_id(3)].title, title("Tie"));
    assert_eq!(w_iso.snapshot.books[&book_id(4)].title, title("Tie"));

    // 3) Archived book still occupies its title slot (Rule G-7(1)) and converges under preemption
    let archive_b1 = env(14, 120, hlc(700, 0, 1), LibraryCommand::ArchiveBook {
        book_id: book_id(1),
        archived: true,
    });
    assert!(matches!(w_iso.apply_and_fold(&cas, &archive_b1), AdjudicationOutcome::OrthogonalMerge(_)));
    let out_after_arch =
        w_iso.apply_and_fold(&cas, &add_pdf(15, 130, hlc(800, 0, 1), 5, "Tie", None));
    assert!(matches!(
        out_after_arch,
        AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::NameSplit,
            effect: Some(_),
        }
    ));
    assert_eq!(w_iso.snapshot.books[&book_id(1)].title, title("Tie"));
    assert_eq!(w_iso.snapshot.books[&book_id(5)].title, title("Tie (1)"));

    let add_earlier = add_pdf(16, 90, hlc(400, 0, 2), 6, "Tie", None);
    let w_a = base.replay_sequence(&cas, &[tied[0].clone(), archive_b1.clone(), add_earlier.clone()]);
    let w_b = base.replay_sequence(&cas, &[tied[0].clone(), add_earlier.clone(), archive_b1.clone()]);
    let w_c = base.replay_sequence(&cas, &[add_earlier, tied[0].clone(), archive_b1]);
    assert_eq!(w_a, w_b);
    assert_eq!(w_a, w_c);
    assert_eq!(w_a.snapshot.books[&book_id(6)].title, title("Tie"));
    assert_eq!(w_a.snapshot.books[&book_id(1)].title, title("Tie (1)"));
    assert_ne!(
        w_a.snapshot.books[&book_id(1)].archive_state,
        w_a.snapshot.books[&book_id(6)].archive_state
    );

    // 4) u64::MAX extreme suffix collision converges across all arrival orders without overflow panic
    let max_title = format!("Doc ({})", u64::MAX);
    let fallback_1 = format!("Doc ({}) (1)", u64::MAX);
    let fallback_2 = format!("Doc ({}) (2)", u64::MAX);
    let max_pair = vec![
        add_pdf(20, 100, hlc(100, 0, 1), 10, &max_title, None),
        add_pdf(21, 100, hlc(200, 0, 2), 11, &max_title, None),
    ];
    let after_pair = assert_all_permutations_converge(&base, &cas, &max_pair);
    assert_eq!(after_pair.snapshot.books[&book_id(10)].title, title(&max_title));
    assert_eq!(after_pair.snapshot.books[&book_id(11)].title, title(&fallback_1));

    let max_triple = vec![
        max_pair[0].clone(),
        max_pair[1].clone(),
        add_pdf(22, 100, hlc(300, 0, 3), 12, &max_title, None),
    ];
    let after_triple = assert_all_permutations_converge(&base, &cas, &max_triple);
    assert_eq!(after_triple.snapshot.books[&book_id(10)].title, title(&max_title));
    assert_eq!(after_triple.snapshot.books[&book_id(11)].title, title(&fallback_1));
    assert_eq!(after_triple.snapshot.books[&book_id(12)].title, title(&fallback_2));
}

#[test]
fn books_non_canonical_suffixes_coexist_with_stem_and_split_literally() {
    let h = hash(3);
    let cas = InMemoryCas::default().with_entry(h, BookType::Epub, fsize(256));
    let add_epub = |seq: u128, wall: u64, dev_n: u128, bid: u128, name: &str| {
        env(seq, 100 + seq as i64, hlc(wall, 0, dev_n), LibraryCommand::AddBook {
            book_id: book_id(bid),
            file_hash: h,
            book_type: BookType::Epub,
            file_size: fsize(256),
            page_count: PageCount::new(1),
            title: title(name),
            group_id: None,
        })
    };

    // "Stem", "Stem (0)", "Stem (01)", and "Stem (18446744073709551616)" (u64::MAX + 1)
    // share NO canonical chain: all 4 coexist under the same parent via State ① OrthogonalMerge.
    let non_canonical = ["Stem (0)", "Stem (01)", "Stem (18446744073709551616)"];
    let mut w = KernelWorld::default();
    assert!(matches!(
        w.apply_and_fold(&cas, &add_epub(1, 100, 1, 200, "Stem")),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    for (idx, literal) in non_canonical.iter().enumerate() {
        let bid = 201 + idx as u128;
        assert!(matches!(
            w.apply_and_fold(&cas, &add_epub(2 + idx as u128, 110 + idx as u64, 1, bid, literal)),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        assert_eq!(w.snapshot.books[&book_id(bid)].title, title(literal));
    }
    assert_eq!(w.snapshot.books[&book_id(200)].title, title("Stem"));

    // Two books colliding on the same non-canonical suffix split literally as (s, 0) -> "{s} (1)"
    for (idx, literal) in non_canonical.iter().enumerate() {
        let pair = [
            add_epub(10 + idx as u128 * 2, 100, 1, 300 + idx as u128 * 2, literal),
            add_epub(11 + idx as u128 * 2, 200, 2, 301 + idx as u128 * 2, literal),
        ];
        let settled = assert_all_permutations_converge(&KernelWorld::default(), &cas, &pair);
        assert_eq!(settled.snapshot.books[&book_id(300 + idx as u128 * 2)].title, title(literal));
        assert_eq!(
            settled.snapshot.books[&book_id(301 + idx as u128 * 2)].title,
            title(&format!("{literal} (1)"))
        );
    }
}
