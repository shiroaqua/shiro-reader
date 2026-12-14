mod common;

use common::{
    InMemoryCas, KernelWorld, all_permutations, book_id, cmd_id, env, fsize, hash, hlc, tag_id,
    tcolor, title, tname, ts, tval,
};
use proptest::prelude::*;
use shiro_domain::{BookId, BookType, CompiledTagRegex, PageCount, TagId, TagValue, TagValueRule};
use shiro_protocol::{AttrKey, CommandEnvelope, LibraryCommand};
use shiro_sync_kernel::{AdjudicationOutcome, ReconciliationKind, RejectionReason, TombstoneSet};

fn seed_world(cas: &InMemoryCas, rule: TagValueRule) -> KernelWorld {
    let mut w = KernelWorld::default();
    let _ = w.apply_and_fold(cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
        book_id: book_id(1), file_hash: hash(1), book_type: BookType::Epub, file_size: fsize(256),
        page_count: PageCount::new(5), title: title("Book One"), group_id: None,
    }));
    let _ = w.apply_and_fold(cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: tag_id(1), name: tname("Rating"), parent_id: None,
        color: tcolor("#112233"), value_rule: rule,
    }));
    let _ = w.apply_and_fold(cas, &env(3, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: tag_id(2), name: tname("Category"), parent_id: None,
        color: tcolor("#223344"), value_rule: TagValueRule::FlagOnly,
    }));
    w
}

fn attach_env(seq: u128, ms: i64, wall: u64, node: u128, b: BookId, t: TagId, v: Option<TagValue>) -> CommandEnvelope {
    env(seq, ms, hlc(wall, 0, node), LibraryCommand::AttachBookTag { book_id: b, tag_id: t, value: v })
}

fn detach_env(seq: u128, ms: i64, wall: u64, node: u128, b: BookId, t: TagId) -> CommandEnvelope {
    env(seq, ms, hlc(wall, 0, node), LibraryCommand::DetachBookTag { book_id: b, tag_id: t })
}

#[cfg(test)]
fn rule_for_kind(kind: u8) -> (TagValueRule, [Option<TagValue>; 4], Vec<Option<TagValue>>) {
    match kind {
        0 => (TagValueRule::FlagOnly, [None, None, None, None], vec![Some(tval("disallowed"))]),
        1 => (
            TagValueRule::FreeText,
            [Some(tval("a")), Some(tval("b")), Some(tval("c")), Some(tval("d"))],
            vec![None],
        ),
        _ => (
            TagValueRule::RegexConstrained(CompiledTagRegex::compile(r"^[1-5]$".into()).unwrap()),
            [Some(tval("1")), Some(tval("2")), Some(tval("4")), Some(tval("5"))],
            vec![Some(tval("invalid")), None],
        ),
    }
}

#[test]
fn persistent_booktag_watermark_detach_reattach_and_delete_tag_preservation() {
    let cas = InMemoryCas::default()
        .with_entry(hash(1), BookType::Epub, fsize(256))
        .with_entry(hash(2), BookType::Epub, fsize(512));
    let mut w = seed_world(&cas, TagValueRule::FreeText);
    let (b1, b2, t) = (book_id(1), book_id(2), tag_id(1));

    let _ = w.apply_and_fold(&cas, &env(4, 15, hlc(15, 0, 1), LibraryCommand::AddBook {
        book_id: b2, file_hash: hash(2), book_type: BookType::Epub, file_size: fsize(512),
        page_count: PageCount::new(8), title: title("Book Two"), group_id: None,
    }));

    // Attach(20) -> live overwrite (advance & monotonic non-regressing updated_at) -> Detach(30) -> Stale Attach(25)
    assert!(matches!(
        w.apply_and_fold(&cas, &attach_env(5, 20, 20, 1, b1, t, Some(tval("v1")))),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].created_at, ts(20));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].updated_at, ts(20));
    assert!(matches!(
        w.apply_and_fold(&cas, &attach_env(51, 26, 22, 1, b1, t, Some(tval("v1b")))),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].created_at, ts(20));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].updated_at, ts(26));
    assert!(matches!(
        w.apply_and_fold(&cas, &attach_env(52, 15, 24, 1, b1, t, Some(tval("v1c")))),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].created_at, ts(20));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].updated_at, ts(26));
    assert!(matches!(
        w.apply_and_fold(&cas, &detach_env(6, 30, 30, 1, b1, t)),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert!(!w.snapshot.book_tags.contains_key(&(b1, t)));
    assert_eq!(w.tombstones, TombstoneSet::default());
    assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b1, tag_id: t }), Some(hlc(30, 0, 1)));

    assert_eq!(
        w.apply_and_fold(&cas, &attach_env(7, 25, 25, 2, b1, t, Some(tval("stale")))),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert!(!w.snapshot.book_tags.contains_key(&(b1, t)));

    // Higher HLC re-attaches (fresh row initializes created_at == updated_at == occurred_at); stale Detach(35) absorbed
    assert!(matches!(
        w.apply_and_fold(&cas, &attach_env(8, 40, 40, 2, b1, t, Some(tval("v2")))),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].value, Some(tval("v2")));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].created_at, ts(40));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].updated_at, ts(40));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b1, tag_id: t }), Some(hlc(40, 0, 2)));
    assert_eq!(
        w.apply_and_fold(&cas, &detach_env(9, 35, 35, 3, b1, t)),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w.snapshot.book_tags[&(b1, t)].value, Some(tval("v2")));

    assert!(matches!(
        w.apply_and_fold(&cas, &detach_env(10, 45, 45, 2, b1, t)),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.tombstones, TombstoneSet::default());
    assert!(matches!(
        w.apply_and_fold(&cas, &attach_env(11, 50, 50, 3, b1, t, Some(tval("v3")))),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].value, Some(tval("v3")));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].created_at, ts(50));
    assert_eq!(w.snapshot.book_tags[&(b1, t)].updated_at, ts(50));
    assert!(matches!(
        w.apply_and_fold(&cas, &attach_env(12, 42, 42, 1, b2, t, Some(tval("b2")))),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b2, t)].created_at, ts(42));
    assert_eq!(w.snapshot.book_tags[&(b2, t)].updated_at, ts(42));

    // DeleteTag(t) clears TagOwnAttrs(t) & book_tags, but strictly preserves each BookSlice's BookTagVal
    let _ = w.apply_and_fold(&cas, &env(13, 60, hlc(60, 0, 1), LibraryCommand::DeleteTag { tag_id: t }));
    assert!(!w.snapshot.tags.contains_key(&t));
    assert!(!w.snapshot.book_tags.contains_key(&(b1, t)));
    assert!(!w.snapshot.book_tags.contains_key(&(b2, t)));
    assert!(w.tombstones.tags.contains_key(&t));
    assert_eq!(w.attr_hlc.get(AttrKey::TagCreate(t)), None);
    assert_eq!(w.attr_hlc.get(AttrKey::TagName(t)), None);
    assert_eq!(w.attr_hlc.get(AttrKey::TagColor(t)), None);
    assert_eq!(w.attr_hlc.get(AttrKey::TagParent(t)), None);
    assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b1, tag_id: t }), Some(hlc(50, 0, 3)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b2, tag_id: t }), Some(hlc(42, 0, 1)));
}

#[test]
fn tag_value_rule_immutability_and_zero_watermark_pollution_on_violation() {
    let cas = InMemoryCas::default().with_entry(hash(1), BookType::Epub, fsize(256));
    let (b, t, parent) = (book_id(1), tag_id(1), tag_id(2));

    for kind in 0u8..3 {
        let (rule, valid_vals, invalid_vals) = rule_for_kind(kind);
        let mut w = seed_world(&cas, rule.clone());

        // 1) Empty watermark: every invalid value (including value: None for FreeText & RegexConstrained) rejects
        for (idx, invalid_val) in invalid_vals.iter().enumerate() {
            let before_empty = w.clone();
            assert_eq!(
                w.apply_and_fold(&cas, &attach_env(20 + idx as u128, 9_999, 99_999, 9, b, t, invalid_val.clone())),
                AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t })
            );
            assert_eq!(w, before_empty);
            assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b, tag_id: t }), None);
        }

        assert!(matches!(
            w.apply_and_fold(&cas, &attach_env(30, 100, 100, 1, b, t, valid_vals[0].clone())),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        assert_eq!(w.snapshot.book_tags[&(b, t)].created_at, ts(100));
        assert_eq!(w.snapshot.book_tags[&(b, t)].updated_at, ts(100));
        let _ = w.apply_and_fold(&cas, &env(31, 110, hlc(110, 0, 1), LibraryCommand::RenameTag {
            tag_id: t, name: tname("Score"),
        }));
        let _ = w.apply_and_fold(&cas, &env(32, 120, hlc(120, 0, 1), LibraryCommand::RecolorTag {
            tag_id: t, color: tcolor("#AABBCC"),
        }));
        let _ = w.apply_and_fold(&cas, &env(33, 130, hlc(130, 0, 1), LibraryCommand::MoveTag {
            tag_id: t, parent_id: Some(parent),
        }));
        assert_eq!(w.snapshot.tags[&t].value_rule, rule);

        // 2) Attached watermark: BOTH high-HLC (99_999 > 100) AND stale-HLC (50 < 100) MUST reject BEFORE Stale-HLC
        for (idx, invalid_val) in invalid_vals.into_iter().enumerate() {
            let before_attached = w.clone();
            assert_eq!(
                w.apply_and_fold(&cas, &attach_env(40 + idx as u128 * 2, 9_999, 99_999, 9, b, t, invalid_val.clone())),
                AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t })
            );
            assert_eq!(w, before_attached);
            assert_eq!(
                w.apply_and_fold(&cas, &attach_env(41 + idx as u128 * 2, 50, 50, 9, b, t, invalid_val)),
                AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t })
            );
            assert_eq!(w, before_attached);
            assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b, tag_id: t }), Some(hlc(100, 0, 1)));
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn prop_booktag_attach_detach_all_permutations_converge(
        rule_kind in 0u8..3,
        is_attach in prop::collection::vec(any::<bool>(), 2..=4),
        walls in prop::collection::vec(100u64..10_000, 4),
    ) {
        let cas = InMemoryCas::default().with_entry(hash(1), BookType::Epub, fsize(256));
        let (rule, valid_vals, _) = rule_for_kind(rule_kind);
        let base = seed_world(&cas, rule.clone());
        let (b, t, n) = (book_id(1), tag_id(1), is_attach.len());

        let ops: Vec<_> = (0..n)
            .map(|i| {
                let node = (i + 1) as u128;
                if is_attach[i] {
                    attach_env((10 + i) as u128, 1_000, walls[i], node, b, t, valid_vals[i].clone())
                } else {
                    detach_env((10 + i) as u128, 1_000, walls[i], node, b, t)
                }
            })
            .collect();

        let winner_idx = (0..n).max_by_key(|&i| hlc(walls[i], 0, (i + 1) as u128)).unwrap();
        let winner_hlc = hlc(walls[winner_idx], 0, (winner_idx + 1) as u128);

        for perm in all_permutations(&ops) {
            let actual = base.replay_sequence(&cas, &perm);
            prop_assert_eq!(&actual.tombstones, &TombstoneSet::default());
            prop_assert_eq!(&actual.snapshot.tags[&t].value_rule, &rule);
            prop_assert_eq!(
                actual.attr_hlc.get(AttrKey::BookTagVal { book_id: b, tag_id: t }),
                Some(winner_hlc)
            );
            if is_attach[winner_idx] {
                prop_assert_eq!(
                    actual.snapshot.book_tags.get(&(b, t)).map(|bt| bt.value.clone()),
                    Some(valid_vals[winner_idx].clone())
                );
            } else {
                prop_assert!(!actual.snapshot.book_tags.contains_key(&(b, t)));
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    #[test]
    fn prop_tag_rule_immutable_and_metadata_interleaving_converges(
        rule_kind in 0u8..3,
        regex_use_none in any::<bool>(),
        is_attach in prop::collection::vec(any::<bool>(), 2),
        walls in prop::collection::vec(100u64..10_000, 2),
        rename_wall in 100u64..10_000,
        recolor_wall in 100u64..10_000,
        move_wall in 100u64..10_000,
    ) {
        let cas = InMemoryCas::default().with_entry(hash(1), BookType::Epub, fsize(256));
        let (rule, valid_vals, invalid_vals) = rule_for_kind(rule_kind);
        let base = seed_world(&cas, rule.clone());
        let (b, t, parent) = (book_id(1), tag_id(1), tag_id(2));

        let mut ops = Vec::with_capacity(6);
        for i in 0..2 {
            let node = (i + 1) as u128;
            ops.push(if is_attach[i] {
                attach_env((10 + i) as u128, 1_000, walls[i], node, b, t, valid_vals[i].clone())
            } else {
                detach_env((10 + i) as u128, 1_000, walls[i], node, b, t)
            });
        }
        let invalid_id = cmd_id(50);
        let invalid_val = if regex_use_none && invalid_vals.len() > 1 {
            invalid_vals[1].clone()
        } else {
            invalid_vals[0].clone()
        };
        ops.push(attach_env(50, 9_999, 99_999, 9, b, t, invalid_val));
        ops.push(env(60, 1_000, hlc(rename_wall, 0, 5), LibraryCommand::RenameTag {
            tag_id: t, name: tname("Score"),
        }));
        ops.push(env(61, 1_000, hlc(recolor_wall, 0, 6), LibraryCommand::RecolorTag {
            tag_id: t, color: tcolor("#AABBCC"),
        }));
        ops.push(env(62, 1_000, hlc(move_wall, 0, 7), LibraryCommand::MoveTag {
            tag_id: t, parent_id: Some(parent),
        }));

        let perms = all_permutations(&ops);
        let expected = base.replay_sequence(&cas, &perms[0]);
        let winner_idx = (0..2).max_by_key(|&i| hlc(walls[i], 0, (i + 1) as u128)).unwrap();
        let winner_hlc = hlc(walls[winner_idx], 0, (winner_idx + 1) as u128);
        let expected_val = is_attach[winner_idx].then(|| valid_vals[winner_idx].clone());
        prop_assert_eq!(expected.snapshot.book_tags.get(&(b, t)).map(|bt| bt.value.clone()), expected_val);
        prop_assert_eq!(
            expected.attr_hlc.get(AttrKey::BookTagVal { book_id: b, tag_id: t }),
            Some(winner_hlc)
        );

        for perm in &perms {
            let mut actual = base.clone();
            for op in perm {
                if op.command_id == invalid_id {
                    let before = actual.clone();
                    prop_assert_eq!(
                        actual.apply_and_fold(&cas, op),
                        AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t })
                    );
                    prop_assert_eq!(&actual, &before);
                } else {
                    let _ = actual.apply_and_fold(&cas, op);
                }
            }
            let tag = &actual.snapshot.tags[&t];
            prop_assert_eq!(&tag.value_rule, &rule);
            prop_assert_eq!(&tag.name, &tname("Score"));
            prop_assert_eq!(&tag.color, &tcolor("#AABBCC"));
            prop_assert_eq!(tag.parent_id, Some(parent));
            prop_assert_eq!(actual.snapshot.book_tags.get(&(b, t)), expected.snapshot.book_tags.get(&(b, t)));
            prop_assert_eq!(&actual.attr_hlc, &expected.attr_hlc);
            prop_assert_eq!(&actual.tombstones, &TombstoneSet::default());
        }
    }
}
