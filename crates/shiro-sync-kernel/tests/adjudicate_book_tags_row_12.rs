mod common;

use common::{
    InMemoryCas, KernelWorld, book_id, env, fsize, hash, hlc, tag_id, tcolor, title, tname, ts,
    tval,
};
use shiro_domain::{BookType, CompiledTagRegex, EntityRef, PageCount, TagValueRule};
use shiro_protocol::{AttrKey, LibraryCommand};
use shiro_sync_kernel::{
    AdjudicationOutcome, ReconciliationKind, RejectionReason, TombstoneDelta, TombstoneSet,
};

#[test]
fn row12_attach_and_detach_book_tag_tri_state_full_cells() {
    let b1 = book_id(1);
    let b2 = book_id(2);
    let b_missing = book_id(99);
    let t_regex = tag_id(10);
    let t_live = tag_id(11);
    let t_free = tag_id(12);
    let t_missing = tag_id(99);
    let h1 = hash(3);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Pdf, fsize(128));
    let mut w = KernelWorld::default();

    let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
        book_id: b1, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(128),
        page_count: PageCount::new(1), title: title("Rust"), group_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
        book_id: b2, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(128),
        page_count: PageCount::new(1), title: title("Systems"), group_id: None,
    }));
    let rule = TagValueRule::RegexConstrained(CompiledTagRegex::compile(r"^\d{4}$".into()).unwrap());
    let _ = w.apply_and_fold(&cas, &env(3, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_regex, name: tname("Year"), parent_id: None, color: tcolor("#123456"), value_rule: rule,
    }));
    let _ = w.apply_and_fold(&cas, &env(4, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_live, name: tname("Pinned"), parent_id: None, color: tcolor("#654321"), value_rule: TagValueRule::FlagOnly,
    }));
    let _ = w.apply_and_fold(&cas, &env(41, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_free, name: tname("NoteTag"), parent_id: None, color: tcolor("#224466"), value_rule: TagValueRule::FreeText,
    }));

    // State ③ unknown B & unknown T on BOTH AttachBookTag and DetachBookTag
    let before_unknown = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(5, 15, hlc(15, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b_missing, tag_id: t_regex, value: Some(tval("2024")),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(6, 15, hlc(15, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_missing, value: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(7, 15, hlc(15, 0, 1), LibraryCommand::DetachBookTag {
            book_id: b_missing, tag_id: t_regex,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Book(b_missing) })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(8, 15, hlc(15, 0, 1), LibraryCommand::DetachBookTag {
            book_id: b1, tag_id: t_missing,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::EntityNotFound { entity: EntityRef::Tag(t_missing) })
    );
    assert_eq!(w, before_unknown);

    // State ③ TagRuleViolation for RegexConstrained & FreeText passing value: None (empty watermark)
    let before_none_empty = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(81, 16, hlc(16, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t_regex })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(82, 16, hlc(16, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_free, value: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t_free })
    );
    assert_eq!(w, before_none_empty);

    // State ① Attach (init created_at == updated_at) -> higher-HLC overwrite (advance & non-regressing updated_at)
    // -> State ① Detach (preserves BookTagVal HLC, zero tombstone)
    assert!(matches!(
        w.apply_and_fold(&cas, &env(9, 20, hlc(20, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("2024")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    let bt_init = &w.snapshot.book_tags[&(b1, t_regex)];
    assert_eq!(bt_init.value, Some(tval("2024")));
    assert_eq!(bt_init.created_at, ts(20));
    assert_eq!(bt_init.updated_at, ts(20));
    // Overwrite live binding with newer occurred_at -> created_at preserved, updated_at advances
    assert!(matches!(
        w.apply_and_fold(&cas, &env(91, 25, hlc(22, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("2025")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t_regex)].created_at, ts(20));
    assert_eq!(w.snapshot.book_tags[&(b1, t_regex)].updated_at, ts(25));
    // Overwrite live binding with older occurred_at (12 < 25) -> updated_at stays monotonic at 25
    assert!(matches!(
        w.apply_and_fold(&cas, &env(92, 12, hlc(24, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("2023")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t_regex)].created_at, ts(20));
    assert_eq!(w.snapshot.book_tags[&(b1, t_regex)].updated_at, ts(25));
    // Seed FreeText binding at hlc(24) so we can verify value: None rejects even under stale HLC
    assert!(matches!(
        w.apply_and_fold(&cas, &env(93, 24, hlc(24, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_free, value: Some(tval("ok")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t_free)].created_at, ts(24));
    assert_eq!(w.snapshot.book_tags[&(b1, t_free)].updated_at, ts(24));

    let detach_outcome = w.apply_and_fold(&cas, &env(10, 30, hlc(30, 0, 1), LibraryCommand::DetachBookTag {
        book_id: b1, tag_id: t_regex,
    }));
    match detach_outcome {
        AdjudicationOutcome::OrthogonalMerge(eff) => {
            assert_eq!(eff.tombstone_delta, TombstoneDelta::default());
        }
        other => panic!("expected OrthogonalMerge on high-HLC DetachBookTag, got {other:?}"),
    }
    assert!(!w.snapshot.book_tags.contains_key(&(b1, t_regex)));
    assert_eq!(w.tombstones, TombstoneSet::default());
    assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b1, tag_id: t_regex }), Some(hlc(30, 0, 1)));

    // State ③ TagRuleViolation MUST fire BEFORE Stale-HLC absorption (hlc 25 < 30), including value: None!
    let before_stale = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(11, 25, hlc(25, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("bad")),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t_regex })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(111, 25, hlc(25, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t_regex })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(112, 20, hlc(15, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_free, value: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t_free })
    );
    // Stale (<) AND equal (==) HLC absorption for both AttachBookTag and DetachBookTag
    assert_eq!(
        w.apply_and_fold(&cas, &env(12, 25, hlc(25, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("2025")),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(121, 99, hlc(30, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("2025")),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(13, 25, hlc(25, 0, 1), LibraryCommand::DetachBookTag {
            book_id: b1, tag_id: t_regex,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(131, 99, hlc(30, 0, 1), LibraryCommand::DetachBookTag {
            book_id: b1, tag_id: t_regex,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_stale);

    // Higher HLC re-attach after Detach creates a fresh row with created_at == updated_at == env.occurred_at
    assert!(matches!(
        w.apply_and_fold(&cas, &env(14, 40, hlc(40, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("2026")),
        })),
        AdjudicationOutcome::OrthogonalMerge(_)
    ));
    assert_eq!(w.snapshot.book_tags[&(b1, t_regex)].value, Some(tval("2026")));
    assert_eq!(w.snapshot.book_tags[&(b1, t_regex)].created_at, ts(40));
    assert_eq!(w.snapshot.book_tags[&(b1, t_regex)].updated_at, ts(40));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b1, tag_id: t_regex }), Some(hlc(40, 0, 1)));
    // Equal HLC on live binding (both Attach with different value and Detach with larger occurred_at) MUST absorb
    let before_eq_live = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(141, 99, hlc(40, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("2027")),
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(142, 99, hlc(40, 0, 1), LibraryCommand::DetachBookTag {
            book_id: b1, tag_id: t_regex,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::StaleHlcAbsorbed, effect: None }
    );
    assert_eq!(w, before_eq_live);

    // DeleteTag -> Attach returns State ③ TagDeleted (even with stale HLC); Detach returns State ② DeleteWinsAbsorbed
    let _ = w.apply_and_fold(&cas, &env(15, 50, hlc(50, 0, 1), LibraryCommand::DeleteTag { tag_id: t_regex }));
    assert!(!w.snapshot.book_tags.contains_key(&(b1, t_regex)));
    assert_eq!(w.attr_hlc.get(AttrKey::BookTagVal { book_id: b1, tag_id: t_regex }), Some(hlc(40, 0, 1)));
    let before_deleted_tag_ops = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(16, 15, hlc(15, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_regex, value: Some(tval("2025")),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::TagDeleted { tag_id: t_regex })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(17, 60, hlc(60, 0, 1), LibraryCommand::DetachBookTag {
            book_id: b1, tag_id: t_regex,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(w, before_deleted_tag_ops);

    // DeleteBook(b2) -> AttachBookTag returns State ③ BookPurged (even stale); DetachBookTag returns State ② DeleteWinsAbsorbed
    let _ = w.apply_and_fold(&cas, &env(18, 55, hlc(55, 0, 1), LibraryCommand::DeleteBook { book_id: b2 }));
    let before_purged_book_ops = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(19, 10, hlc(10, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b2, tag_id: t_live, value: None,
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::BookPurged { book_id: b2 })
    );
    assert_eq!(
        w.apply_and_fold(&cas, &env(20, 70, hlc(70, 0, 1), LibraryCommand::DetachBookTag {
            book_id: b2, tag_id: t_live,
        })),
        AdjudicationOutcome::SemanticReconciliation { kind: ReconciliationKind::DeleteWinsAbsorbed, effect: None }
    );
    assert_eq!(w, before_purged_book_ops);
}

#[test]
fn row12_flag_only_rule_before_stale_hlc_and_repeated_reattach() {
    let b1 = book_id(3);
    let t_flag = tag_id(12);
    let h1 = hash(4);
    let cas = InMemoryCas::default().with_entry(h1, BookType::Pdf, fsize(256));
    let mut w = KernelWorld::default();

    let _ = w.apply_and_fold(&cas, &env(1, 10, hlc(10, 0, 1), LibraryCommand::AddBook {
        book_id: b1, file_hash: h1, book_type: BookType::Pdf, file_size: fsize(256),
        page_count: PageCount::new(1), title: title("Kernel"), group_id: None,
    }));
    let _ = w.apply_and_fold(&cas, &env(2, 10, hlc(10, 0, 1), LibraryCommand::CreateTag {
        tag_id: t_flag, name: tname("Favorite"), parent_id: None, color: tcolor("#ABCDEF"),
        value_rule: TagValueRule::FlagOnly,
    }));

    for cycle in 0_u32..3 {
        let attach_wall = 20 + cycle * 20;
        let detach_wall = attach_wall + 10;
        assert!(matches!(
            w.apply_and_fold(&cas, &env(
                u128::from(attach_wall), i64::from(attach_wall), hlc(u64::from(attach_wall), 0, 1),
                LibraryCommand::AttachBookTag { book_id: b1, tag_id: t_flag, value: None },
            )),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        assert!(w.snapshot.book_tags.contains_key(&(b1, t_flag)));
        assert!(matches!(
            w.apply_and_fold(&cas, &env(
                u128::from(detach_wall), i64::from(detach_wall), hlc(u64::from(detach_wall), 0, 1),
                LibraryCommand::DetachBookTag { book_id: b1, tag_id: t_flag },
            )),
            AdjudicationOutcome::OrthogonalMerge(_)
        ));
        assert!(!w.snapshot.book_tags.contains_key(&(b1, t_flag)));
        assert_eq!(
            w.attr_hlc.get(AttrKey::BookTagVal { book_id: b1, tag_id: t_flag }),
            Some(hlc(u64::from(detach_wall), 0, 1))
        );
    }
    assert_eq!(w.tombstones, TombstoneSet::default());

    // FlagOnly TagRuleViolation MUST fire BEFORE Stale-HLC (hlc 15 < 70)
    let before_violation = w.clone();
    assert_eq!(
        w.apply_and_fold(&cas, &env(99, 15, hlc(15, 0, 1), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t_flag, value: Some(tval("extra")),
        })),
        AdjudicationOutcome::HardRejection(RejectionReason::TagRuleViolation { tag_id: t_flag })
    );
    assert_eq!(w, before_violation);
}
