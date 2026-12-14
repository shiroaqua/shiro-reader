#![cfg(test)]
mod common;

use std::time::Duration;
use common::{add_book_cmd, batch_id, book_id, cmd_id, custom_cfg, hash_b, hlc, make_outbox_meta, title, ts};
use shiro_client_engine::{
    FlatCausalDag, MonotonicServerClockAnchor, OutboxEdge, PreSendDriftDecision,
    SyncRuntimeMetaState, evaluate_pre_send_drift_gate,
};
use shiro_domain::NonEmptyVec;
use shiro_protocol::{DepKind, LibraryCommand, LocalSeq, OutboxStatus, PauseEpoch};
use tokio::time::Instant;

#[test]
fn monotonic_server_clock_anchor_extrapolates_refreshes_and_saturates_on_reversed_instant() {
    let t0 = Instant::now();
    let mut anchor = MonotonicServerClockAnchor::new(ts(100_000), t0);
    assert_eq!(anchor.estimated_server_now(t0), ts(100_000));
    assert_eq!(anchor.estimated_server_now(t0 + Duration::from_millis(2_500)), ts(102_500));

    // Refreshing from a newer Pong / CaughtUp / ClockDriftPaused / ReadingPulseAck re-anchors cleanly.
    let t1 = t0 + Duration::from_millis(3_000);
    anchor.refresh(ts(105_000), t1);
    assert_eq!(anchor.estimated_server_now(t1 + Duration::from_millis(400)), ts(105_400));
    // Reversed Instant (t0 < t1) MUST saturate without panicking and return anchor_server_now_ms (105_000).
    assert_eq!(anchor.estimated_server_now(t0), ts(105_000));
}

#[test]
fn presend_gate_self_clears_when_no_drift_and_probes_stranded_ever_sent_without_deadlock() {
    let cfg = custom_cfg(500, 15, 5_000, 512); // MAX_CLOCK_DRIFT = 5_000ms
    let est_server_now = ts(100_000);

    // 1) Defense ② No-drift self-clear: clock_drift_paused == true, pending_server_pause_epoch == None,
    //    watermark & all unsent entries within MAX_CLOCK_DRIFT -> SelfClearedDriftPause.
    let clean_meta = SyncRuntimeMetaState {
        hlc_watermark: hlc(101_000, 0, 1),
        clock_drift_paused: true,
        pending_server_pause_epoch: None,
        next_local_seq: LocalSeq::new(2),
    };
    let clean_dag = FlatCausalDag::from_persisted(
        [make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(101_000, 0, 1), 101_000, vec![],
            add_book_cmd(1, 1, "Clean", None))],
        [],
    );
    assert_eq!(
        evaluate_pre_send_drift_gate(&clean_dag, &clean_meta, est_server_now, &cfg, batch_id(1)),
        PreSendDriftDecision::SelfClearedDriftPause
    );

    // 1b) Self-clear negative #1: clean queue, BUT hlc_watermark.wall_ms == 105_001 (> 105_000) -> MUST NOT self-clear!
    let high_wm_meta = SyncRuntimeMetaState {
        hlc_watermark: hlc(105_001, 0, 1),
        ..clean_meta
    };
    let dec_high_wm = evaluate_pre_send_drift_gate(&clean_dag, &high_wm_meta, est_server_now, &cfg, batch_id(11));
    assert_ne!(dec_high_wm, PreSendDriftDecision::SelfClearedDriftPause);
    assert!(!matches!(dec_high_wm, PreSendDriftDecision::SendBatch { .. }));

    // 1c) Self-clear negative #2: Queued item clean, BUT BlockedOnAsset (ever_sent=false) item has wall_ms == 105_001 -> MUST NOT self-clear!
    let dag_with_drifted_asset = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(101_000, 0, 1), 101_000, vec![],
                add_book_cmd(1, 1, "Clean", None)),
            make_outbox_meta(2, 2, OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(2)) }, hlc(105_001, 0, 1), 105_001, vec![],
                add_book_cmd(2, 2, "DriftedAsset", None)),
        ],
        [],
    );
    let dec_asset = evaluate_pre_send_drift_gate(&dag_with_drifted_asset, &clean_meta, est_server_now, &cfg, batch_id(12));
    assert_ne!(dec_asset, PreSendDriftDecision::SelfClearedDriftPause);
    assert!(!matches!(dec_asset, PreSendDriftDecision::SendBatch { .. }));

    // 2) Anti-deadlock probe (Rule D-7(2) case ①):
    //    B_sent contains a stranded `ever_sent == true` drifted item (wall_ms = 200_000 > 105_000),
    //    while B_new contains an unsent item. Gate MUST push ONLY `B_sent` to trigger server ClockDriftPaused fence,
    //    with `newly_marked_ever_sent` STRICTLY EMPTY (never marks unsent items as ever_sent!).
    let unpaused_meta = SyncRuntimeMetaState {
        hlc_watermark: hlc(200_000, 0, 1),
        clock_drift_paused: false,
        pending_server_pause_epoch: None,
        next_local_seq: LocalSeq::new(3),
    };
    let probe_dag = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: true }, hlc(200_000, 0, 1), 200_000, vec![],
                add_book_cmd(1, 1, "StrandedSent", None)),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(100_500, 0, 1), 100_500, vec![],
                add_book_cmd(2, 2, "FreshUnsent", None)),
        ],
        [],
    );
    match evaluate_pre_send_drift_gate(&probe_dag, &unpaused_meta, est_server_now, &cfg, batch_id(2)) {
        PreSendDriftDecision::SendBatch { batch_id: bid, newly_marked_ever_sent, envelopes } => {
            assert_eq!(bid, batch_id(2));
            assert!(newly_marked_ever_sent.is_empty(), "stranded B_sent probe MUST NOT mark any B_new item ever_sent");
            assert_eq!(envelopes.iter().map(|e| e.command_id).collect::<Vec<_>>(), vec![cmd_id(1)]);
        }
        other => panic!("expected SendBatch probe for stranded ever_sent item, got {other:?}"),
    }
}

#[test]
fn presend_gate_filters_b_new_topologically_and_enters_local_drift_paused_when_all_drifted() {
    let cfg = custom_cfg(500, 15, 5_000, 512); // MAX_CLOCK_DRIFT = 5_000ms
    let est_server_now = ts(100_000);
    let meta = SyncRuntimeMetaState {
        hlc_watermark: hlc(150_000, 0, 1),
        clock_drift_paused: false,
        pending_server_pause_epoch: None,
        next_local_seq: LocalSeq::new(5),
    };

    // 1) Topological B_new_valid filter (Rule D-7(2) case ②):
    //    C1: valid (101_000); C2: drifted (150_000);
    //    C3: valid wall_ms (102_000) BUT depends on drifted C2 via OrderingBarrier -> MUST be excluded!
    //    C4: valid (103_000) & independent -> MUST be included!
    let mixed_dag = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(101_000, 0, 1), 101_000, vec![],
                add_book_cmd(1, 1, "Ok1", None)),
            make_outbox_meta(2, 2, OutboxStatus::Queued { ever_sent: false }, hlc(150_000, 0, 1), 150_000, vec![],
                add_book_cmd(2, 2, "Drifted", None)),
            make_outbox_meta(3, 3, OutboxStatus::Queued { ever_sent: false }, hlc(102_000, 0, 1), 102_000, vec![],
                LibraryCommand::SetBookTitle { book_id: book_id(2), title: title("AfterDrifted") }),
            make_outbox_meta(4, 4, OutboxStatus::Queued { ever_sent: false }, hlc(103_000, 0, 1), 103_000, vec![],
                add_book_cmd(4, 4, "OkIndependent", None)),
        ],
        [OutboxEdge { parent_cmd_id: cmd_id(2), child_cmd_id: cmd_id(3), dep_kind: DepKind::OrderingBarrier }],
    );
    match evaluate_pre_send_drift_gate(&mixed_dag, &meta, est_server_now, &cfg, batch_id(3)) {
        PreSendDriftDecision::SendBatch { newly_marked_ever_sent, envelopes, .. } => {
            let ids: Vec<_> = envelopes.iter().map(|e| e.command_id).collect();
            assert_eq!(ids, vec![cmd_id(1), cmd_id(4)]);
            assert_eq!(newly_marked_ever_sent, vec![cmd_id(1), cmd_id(4)]);
        }
        other => panic!("expected filtered SendBatch([C1, C4]), got {other:?}"),
    }

    // 2) Local circuit-breaker: B_push empty & B_new non-empty -> EnterLocalDriftPaused (zero ever_sent!).
    let all_drifted_dag = FlatCausalDag::from_persisted(
        [make_outbox_meta(10, 1, OutboxStatus::Queued { ever_sent: false }, hlc(190_000, 0, 1), 190_000, vec![],
            add_book_cmd(10, 10, "FutureOnly", None))],
        [],
    );
    assert_eq!(
        evaluate_pre_send_drift_gate(&all_drifted_dag, &meta, est_server_now, &cfg, batch_id(4)),
        PreSendDriftDecision::EnterLocalDriftPaused
    );

    // 3) Pending server pause epoch blocks push until ResumePush / Clock-Heal clears it.
    let latched_meta = SyncRuntimeMetaState {
        pending_server_pause_epoch: Some(PauseEpoch::new(1)),
        clock_drift_paused: true,
        ..meta
    };
    assert_eq!(
        evaluate_pre_send_drift_gate(&mixed_dag, &latched_meta, est_server_now, &cfg, batch_id(5)),
        PreSendDriftDecision::IdleNoCandidates
    );
}

#[test]
fn presend_gate_exact_equality_boundary_and_max_unacked_ever_sent_budget_truncation() {
    let est_server_now = ts(100_000);
    let cfg_wide = custom_cfg(500, 15, 5_000, 512); // threshold = 100_000 + 5_000 = 105_000
    let meta = SyncRuntimeMetaState {
        hlc_watermark: hlc(105_000, 0, 1),
        clock_drift_paused: false,
        pending_server_pause_epoch: None,
        next_local_seq: LocalSeq::new(10),
    };

    // 1) Exact equality hlc.wall_ms == 105_000 MUST be permitted (SendBatch).
    let dag_eq = FlatCausalDag::from_persisted(
        [make_outbox_meta(1, 1, OutboxStatus::Queued { ever_sent: false }, hlc(105_000, 0, 1), 105_000, vec![],
            add_book_cmd(1, 1, "ExactBoundary", None))],
        [],
    );
    match evaluate_pre_send_drift_gate(&dag_eq, &meta, est_server_now, &cfg_wide, batch_id(20)) {
        PreSendDriftDecision::SendBatch { envelopes, newly_marked_ever_sent, .. } => {
            assert_eq!(envelopes.len(), 1);
            assert_eq!(newly_marked_ever_sent, vec![cmd_id(1)]);
        }
        other => panic!("exact boundary 105_000 must pass gate, got {other:?}"),
    }

    // 2) +1ms over boundary (105_001) MUST trigger EnterLocalDriftPaused.
    let dag_over = FlatCausalDag::from_persisted(
        [make_outbox_meta(2, 1, OutboxStatus::Queued { ever_sent: false }, hlc(105_001, 0, 1), 105_001, vec![],
            add_book_cmd(2, 2, "OverByOneMs", None))],
        [],
    );
    assert_eq!(
        evaluate_pre_send_drift_gate(&dag_over, &meta, est_server_now, &cfg_wide, batch_id(21)),
        PreSendDriftDecision::EnterLocalDriftPaused
    );

    // 3) Budget truncation: max_unacked_ever_sent = 2 with 1 InFlight + 3 valid Queued(ever_sent=false)
    //    -> strictly selects ONLY the first 1 Queued item into SendBatch!
    let cfg_tight = custom_cfg(500, 15, 5_000, 2);
    let dag_budget = FlatCausalDag::from_persisted(
        [
            make_outbox_meta(10, 1, OutboxStatus::InFlight { push_batch_id: batch_id(1) }, hlc(100_100, 0, 1), 100_100, vec![],
                add_book_cmd(10, 10, "InFlightOne", None)),
            make_outbox_meta(11, 2, OutboxStatus::Queued { ever_sent: false }, hlc(100_200, 0, 1), 100_200, vec![],
                add_book_cmd(11, 11, "QueuedFirst", None)),
            make_outbox_meta(12, 3, OutboxStatus::Queued { ever_sent: false }, hlc(100_300, 0, 1), 100_300, vec![],
                add_book_cmd(12, 12, "QueuedSecond", None)),
            make_outbox_meta(13, 4, OutboxStatus::Queued { ever_sent: false }, hlc(100_400, 0, 1), 100_400, vec![],
                add_book_cmd(13, 13, "QueuedThird", None)),
        ],
        [],
    );
    match evaluate_pre_send_drift_gate(&dag_budget, &meta, est_server_now, &cfg_tight, batch_id(22)) {
        PreSendDriftDecision::SendBatch { envelopes, newly_marked_ever_sent, .. } => {
            assert_eq!(envelopes.iter().map(|e| e.command_id).collect::<Vec<_>>(), vec![cmd_id(11)]);
            assert_eq!(newly_marked_ever_sent, vec![cmd_id(11)]);
        }
        other => panic!("budget=2 with 1 InFlight must select exactly [cmd 11], got {other:?}"),
    }
}
