use proptest::prelude::*;
use shiro_domain::{CommandId, DeviceId, ServerId, UserId};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    Hlc, NonZeroServerSeq, ProtocolError, ServerSeq, TimelineCursor, compute_genesis_chain_hash,
    compute_next_chain_hash,
    constants::{RESERVED_TEMP_NAME_PREFIX, TIMELINE_CHAIN_DOMAIN_TAG},
};
use uuid::Uuid;

const _: () = assert!(Hlc::LOGICAL_MAX == 65535);
const _: () = assert!(Hlc::LOGICAL_MAX == u16::MAX);

fn dev(n: u128) -> DeviceId {
    DeviceId::from_u128(n)
}

#[test]
fn tier_p2_reexports_and_tier_p3_hlc_constants_locked() {
    assert_eq!(RESERVED_TEMP_NAME_PREFIX, "__shiro_tmp_");
    assert_eq!(RESERVED_TEMP_NAME_PREFIX, shiro_domain::constants::RESERVED_TEMP_NAME_PREFIX);
    assert_eq!(RESERVED_TEMP_NAME_PREFIX, shiro_protocol::RESERVED_TEMP_NAME_PREFIX);

    assert_eq!(TIMELINE_CHAIN_DOMAIN_TAG, b"shiro-timeline-chain");
    assert_eq!(TIMELINE_CHAIN_DOMAIN_TAG, shiro_crypto::timeline::TIMELINE_CHAIN_DOMAIN_TAG);
    assert_eq!(TIMELINE_CHAIN_DOMAIN_TAG, shiro_protocol::TIMELINE_CHAIN_DOMAIN_TAG);

    assert_eq!(Hlc::LOGICAL_MAX, 65535);
    assert_eq!(Hlc::LOGICAL_MAX, u16::MAX);
    assert_eq!(Hlc::ZERO.wall_ms(), 0);
    assert_eq!(Hlc::ZERO.logical(), 0);
    assert_eq!(Hlc::ZERO.node_id(), dev(0));
    assert_eq!(Hlc::ZERO, Hlc::new(0, 0, dev(0)));
}

#[test]
fn hlc_tick_all_three_branches_carry_at_65535_remote_max_and_u64_max_overflow() {
    let n_a = dev(1);
    let n_b = dev(2);

    // Branch 1: None or strictly advancing local_wall_ms resets logical to 0
    assert_eq!(Hlc::tick(None, 0, n_a).unwrap(), Hlc::new(0, 0, n_a));
    assert_eq!(Hlc::tick(None, 1_000, n_a).unwrap(), Hlc::new(1_000, 0, n_a));
    assert_eq!(
        Hlc::tick(Some(Hlc::new(1_000, 42, n_b)), 1_005, n_a).unwrap(),
        Hlc::new(1_005, 0, n_a)
    );
    assert_eq!(
        Hlc::tick(Some(Hlc::new(1_000, Hlc::LOGICAL_MAX, n_b)), 1_001, n_a).unwrap(),
        Hlc::new(1_001, 0, n_a)
    );
    // Branch 1 strictly takes precedence over Branch 3 when local_now_ms >> wm.wall_ms + 1
    // even if wm.logical == Hlc::LOGICAL_MAX (Rule D-6(1), Rule G-5(3): occurred_at <= hlc.wall_ms).
    assert_eq!(
        Hlc::tick(Some(Hlc::new(1_000, Hlc::LOGICAL_MAX, n_b)), 5_000, n_a).unwrap(),
        Hlc::new(5_000, 0, n_a)
    );
    assert_eq!(
        Hlc::tick(Some(Hlc::new(1_000, Hlc::LOGICAL_MAX, n_b)), u64::MAX, n_a).unwrap(),
        Hlc::new(u64::MAX, 0, n_a)
    );
    assert_eq!(
        Hlc::tick(Some(Hlc::new(u64::MAX - 1, Hlc::LOGICAL_MAX, n_b)), u64::MAX, n_a).unwrap(),
        Hlc::new(u64::MAX, 0, n_a)
    );

    // Branch 2: equal or regressed local_wall_ms with logical < LOGICAL_MAX increments logical
    assert_eq!(
        Hlc::tick(Some(Hlc::new(1_005, 0, n_b)), 1_005, n_a).unwrap(),
        Hlc::new(1_005, 1, n_a)
    );
    assert_eq!(
        Hlc::tick(Some(Hlc::new(1_005, 1, n_b)), 900, n_a).unwrap(),
        Hlc::new(1_005, 2, n_a)
    );
    assert_eq!(
        Hlc::tick(Some(Hlc::new(5_000, Hlc::LOGICAL_MAX - 1, n_b)), 4_000, n_a).unwrap(),
        Hlc::new(5_000, Hlc::LOGICAL_MAX, n_a)
    );
    assert_eq!(
        Hlc::tick(Some(Hlc::new(u64::MAX, Hlc::LOGICAL_MAX - 1, n_b)), u64::MAX, n_a).unwrap(),
        Hlc::new(u64::MAX, Hlc::LOGICAL_MAX, n_a)
    );

    // Branch 3: logical == Hlc::LOGICAL_MAX (65535) carries into (wall_ms + 1, 0, local_node)
    let at_max = Hlc::new(5_000, Hlc::LOGICAL_MAX, n_b);
    let carried_regressed = Hlc::tick(Some(at_max), 4_000, n_a).unwrap();
    assert_eq!(carried_regressed, Hlc::new(5_001, 0, n_a));
    assert!(carried_regressed > at_max);
    let carried_equal = Hlc::tick(Some(at_max), 5_000, n_a).unwrap();
    assert_eq!(carried_equal, Hlc::new(5_001, 0, n_a));
    assert!(carried_equal > at_max);
    assert_eq!(
        Hlc::tick(Some(Hlc::new(u64::MAX - 1, Hlc::LOGICAL_MAX, n_b)), 0, n_a).unwrap(),
        Hlc::new(u64::MAX, 0, n_a)
    );

    // Rule D-6(2): remote watermark max advancement strictly exceeds both local and remote HLCs
    let local_wm = Hlc::new(1_000, 5, n_a);
    let remote_hlc = Hlc::new(9_000, Hlc::LOGICAL_MAX, n_b);
    let next = Hlc::tick(Some(local_wm.max(remote_hlc)), 1_001, n_a).unwrap();
    assert_eq!(next, Hlc::new(9_001, 0, n_a));
    assert!(next > local_wm && next > remote_hlc);

    let remote_same_wall = Hlc::new(1_000, 12, n_b);
    let next_same_wall = Hlc::tick(Some(local_wm.max(remote_same_wall)), 999, n_a).unwrap();
    assert_eq!(next_same_wall, Hlc::new(1_000, 13, n_a));
    assert!(next_same_wall > local_wm && next_same_wall > remote_same_wall);

    // Overflow at (u64::MAX, 65535) MUST return Err(ProtocolError::HlcOverflow) without panicking
    let limit = Hlc::new(u64::MAX, Hlc::LOGICAL_MAX, n_b);
    assert!(matches!(Hlc::tick(Some(limit), u64::MAX, n_a), Err(ProtocolError::HlcOverflow)));
    assert!(matches!(Hlc::tick(Some(limit), 0, n_a), Err(ProtocolError::HlcOverflow)));
}

#[test]
fn hlc_total_order_and_26b_be_encoding_boundaries() {
    // Rule G-5(2): strict lexicographical order (wall_ms, logical_u16, node_id)
    assert!(Hlc::new(100, 0, dev(1)) < Hlc::new(100, 0, dev(2)));
    assert!(Hlc::new(100, 0, dev(u128::MAX)) < Hlc::new(100, 1, dev(0)));
    assert!(Hlc::new(100, Hlc::LOGICAL_MAX, dev(u128::MAX)) < Hlc::new(101, 0, dev(0)));

    assert_eq!(Hlc::ZERO.to_be_bytes(), [0u8; 26]);
    assert_eq!(Hlc::try_from_be_bytes(&[0u8; 26]).unwrap(), Hlc::ZERO);

    let sample = Hlc::new(
        0x0102_0304_0506_0708,
        0x090a,
        dev(0x0b0c_0d0e_0f10_1112_1314_1516_1718_191a),
    );
    let expected_be: [u8; 26] = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a,
    ];
    assert_eq!(sample.to_be_bytes(), expected_be);
    assert_eq!(Hlc::try_from_be_bytes(&expected_be).unwrap(), sample);

    // Invalid BE byte slice lengths MUST be rejected with InvalidHlcBytes { actual }
    assert!(matches!(Hlc::try_from_be_bytes(&[]), Err(ProtocolError::InvalidHlcBytes { actual: 0 })));
    assert!(matches!(
        Hlc::try_from_be_bytes(&[0u8; 25]),
        Err(ProtocolError::InvalidHlcBytes { actual: 25 })
    ));
    assert!(matches!(
        Hlc::try_from_be_bytes(&[0u8; 27]),
        Err(ProtocolError::InvalidHlcBytes { actual: 27 })
    ));
    assert!(matches!(
        Hlc::try_from_be_bytes(&[0u8; 32]),
        Err(ProtocolError::InvalidHlcBytes { actual: 32 })
    ));
}

proptest! {
    #[test]
    fn prop_hlc_tick_strictly_monotonic_and_26b_be_order_isomorphic(
        w1 in 0u64..u64::MAX,
        l1 in prop_oneof![3 => any::<u16>(), 1 => Just(Hlc::LOGICAL_MAX)],
        d1 in any::<u128>(),
        w2 in any::<u64>(),
        l2 in prop_oneof![3 => any::<u16>(), 1 => Just(Hlc::LOGICAL_MAX)],
        d2 in any::<u128>(),
        local_now in any::<u64>(),
    ) {
        let a = Hlc::new(w1, l1, dev(d1));
        let b = Hlc::new(w2, l2, dev(d2));
        let a_be = a.to_be_bytes();
        let b_be = b.to_be_bytes();

        prop_assert_eq!(a.cmp(&b), a_be.cmp(&b_be));
        prop_assert_eq!(Hlc::try_from_be_bytes(&a_be).unwrap(), a);
        prop_assert_eq!(Hlc::try_from_be_bytes(&b_be).unwrap(), b);

        let ticked = Hlc::tick(Some(a), local_now, dev(d2)).unwrap();
        let expected_tick = if local_now > a.wall_ms() {
            Hlc::new(local_now, 0, dev(d2))
        } else if a.logical() < Hlc::LOGICAL_MAX {
            Hlc::new(a.wall_ms(), a.logical() + 1, dev(d2))
        } else {
            Hlc::new(a.wall_ms() + 1, 0, dev(d2))
        };
        prop_assert_eq!(ticked, expected_tick);
        prop_assert!(ticked > a);
        prop_assert!(ticked.wall_ms() >= local_now);
        prop_assert_eq!(ticked.node_id(), dev(d2));

        let merged = a.max(b);
        if merged.wall_ms() == u64::MAX && merged.logical() == Hlc::LOGICAL_MAX {
            prop_assert!(matches!(
                Hlc::tick(Some(merged), local_now, dev(d1)),
                Err(ProtocolError::HlcOverflow)
            ));
        } else {
            let advanced = Hlc::tick(Some(merged), local_now, dev(d1)).unwrap();
            let expected_adv = if local_now > merged.wall_ms() {
                Hlc::new(local_now, 0, dev(d1))
            } else if merged.logical() < Hlc::LOGICAL_MAX {
                Hlc::new(merged.wall_ms(), merged.logical() + 1, dev(d1))
            } else {
                Hlc::new(merged.wall_ms() + 1, 0, dev(d1))
            };
            prop_assert_eq!(advanced, expected_adv);
            prop_assert!(advanced > a && advanced > b);
            prop_assert!(advanced.wall_ms() >= local_now);
        }
    }

    #[test]
    fn prop_hlc_tick_u64_max_wall_overflows_only_at_logical_max(
        logical in any::<u16>(),
        d1 in any::<u128>(),
        d2 in any::<u128>(),
        local_now in any::<u64>(),
    ) {
        let wm = Hlc::new(u64::MAX, logical, dev(d1));
        if logical == Hlc::LOGICAL_MAX {
            prop_assert!(matches!(
                Hlc::tick(Some(wm), local_now, dev(d2)),
                Err(ProtocolError::HlcOverflow)
            ));
        } else {
            let next = Hlc::tick(Some(wm), local_now, dev(d2)).unwrap();
            prop_assert_eq!(next, Hlc::new(u64::MAX, logical + 1, dev(d2)));
            prop_assert!(next > wm);
        }
    }
}

#[test]
fn timeline_cursor_adt_rejects_all_malformed_wire_combinations() {
    let sid = ServerId::from_uuid(Uuid::from_u128(10));
    let uid = UserId::from_uuid(Uuid::from_u128(20));
    let ev1 = CommandId::from_uuid(Uuid::from_u128(30));
    let ev2 = CommandId::from_uuid(Uuid::from_u128(31));
    let g0 = compute_genesis_chain_hash(sid, uid);
    let s1 = NonZeroServerSeq::try_new(1).unwrap();
    let s2 = NonZeroServerSeq::try_new(2).unwrap();
    let h1 = compute_next_chain_hash(g0, s1, ev1, b"canonical-bytes");
    let h2 = compute_next_chain_hash(h1, s2, ev2, b"canonical-bytes-2");

    assert_eq!(
        h1,
        shiro_crypto::timeline::compute_chain_step_bytes(g0, 1u64.to_be_bytes(), ev1, b"canonical-bytes")
    );
    assert_eq!(
        h2,
        shiro_crypto::timeline::compute_chain_step_bytes(h1, 2u64.to_be_bytes(), ev2, b"canonical-bytes-2")
    );
    assert_ne!(h1, g0);
    assert_ne!(h2, h1);

    // Valid Genesis state and lossless projection
    let genesis = TimelineCursor::try_from_wire(ServerSeq::ZERO, None, None).unwrap();
    assert_eq!(genesis, TimelineCursor::Genesis);
    assert_eq!(genesis.server_seq(), ServerSeq::ZERO);
    assert_eq!(genesis.to_subscribe_fields(), (ServerSeq::ZERO, None, None));

    // All 3 malformed genesis wire combinations (after_seq == 0 with stray anchor) -> TimelineDiverged
    assert_eq!(TimelineCursor::try_from_wire(ServerSeq::ZERO, Some(ev1), None), Err(ErrorCode::TimelineDiverged));
    assert_eq!(TimelineCursor::try_from_wire(ServerSeq::ZERO, None, Some(g0)), Err(ErrorCode::TimelineDiverged));
    assert_eq!(TimelineCursor::try_from_wire(ServerSeq::ZERO, Some(ev1), Some(g0)), Err(ErrorCode::TimelineDiverged));

    // All 3 malformed non-zero seq wire combinations (after_seq > 0 missing anchor) -> TimelineDiverged
    assert_eq!(TimelineCursor::try_from_wire(ServerSeq::new(1), None, None), Err(ErrorCode::TimelineDiverged));
    assert_eq!(TimelineCursor::try_from_wire(ServerSeq::new(1), None, Some(h1)), Err(ErrorCode::TimelineDiverged));
    assert_eq!(TimelineCursor::try_from_wire(ServerSeq::new(1), Some(ev1), None), Err(ErrorCode::TimelineDiverged));

    // Valid At cursor: projection and wire round-trip (including u64::MAX boundary)
    let cursor = TimelineCursor::try_from_wire(ServerSeq::new(1), Some(ev1), Some(h1)).unwrap();
    assert_eq!(cursor, TimelineCursor::At { server_seq: s1, event_id: ev1, chain_hash: h1 });
    assert_eq!(cursor.server_seq(), ServerSeq::new(1));
    let (seq, ev, hash) = cursor.to_subscribe_fields();
    assert_eq!((seq, ev, hash), (ServerSeq::new(1), Some(ev1), Some(h1)));
    assert_eq!(TimelineCursor::try_from_wire(seq, ev, hash), Ok(cursor));

    let s_max = NonZeroServerSeq::try_new(u64::MAX).unwrap();
    let h_max = compute_next_chain_hash(h2, s_max, ev2, b"canonical-max");
    let max_cursor = TimelineCursor::try_from_wire(ServerSeq::new(u64::MAX), Some(ev2), Some(h_max)).unwrap();
    assert_eq!(max_cursor.server_seq(), ServerSeq::new(u64::MAX));
    assert_eq!(max_cursor.to_subscribe_fields(), (ServerSeq::new(u64::MAX), Some(ev2), Some(h_max)));
}
