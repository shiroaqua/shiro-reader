#![cfg(test)]

use std::num::NonZeroUsize;
use shiro_crypto::{compute_chain_step_bytes, compute_genesis_chain_hash};
use shiro_domain::{BookId, BookTitle, ChainHash, CommandId, DeviceId, ServerId, Timestamp, UserId};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    AppliedCommandReceipt, CommandEnvelope, Hlc, LibraryCommand, NonZeroServerSeq, ServerSeq,
    TimelineCursor,
};
use shiro_telemetry::{
    AuthoritativeEventBatch, KS_EVENT_LOG, ProjectedWatermark, ProjectionWakeReconcilePlan,
    ServerEventRecord, ServerLsmHeadState, ServerLsmStore, TelemetryStoreError,
};
use tempfile::TempDir;
use uuid::Uuid;

fn u(n: u128) -> Uuid { Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0000u128 | n) }

fn receipt_cmd_id(receipt: &AppliedCommandReceipt) -> CommandId {
    match receipt {
        AppliedCommandReceipt::Accepted { command_id, .. }
        | AppliedCommandReceipt::Rejected { command_id, .. } => *command_id,
    }
}

fn make_title_event(seq: u64, prev_hash: ChainHash, dev: DeviceId, book_id: BookId) -> ServerEventRecord {
    let cid = CommandId::from_uuid(u(0x10_000 + u128::from(seq)));
    let nz = NonZeroServerSeq::try_new(seq).unwrap();
    let occ_ms = 10_000 + (seq as i64) * 10;
    let env = CommandEnvelope {
        command_id: cid,
        precondition_cmd_ids: Vec::new(),
        occurred_at: Timestamp::from_millis(occ_ms),
        hlc: Hlc::new(occ_ms as u64, 0, dev),
        command: LibraryCommand::SetBookTitle {
            book_id,
            title: BookTitle::parse(format!("Title {seq}")).unwrap(),
        },
    };
    let chain_hash = compute_chain_step_bytes(prev_hash, nz.to_be_bytes(), cid, &env.canonical_bytes().unwrap());
    ServerEventRecord { server_seq: nz, event_id: cid, chain_hash, envelope: env }
}

#[test]
fn projected_watermark_try_from_meta_validates_all_four_combinations() {
    let hash = ChainHash::from_bytes([0xAB; 32]);
    assert_eq!(ProjectedWatermark::try_from_meta(ServerSeq::ZERO, None).unwrap(), ProjectedWatermark::Genesis);
    assert_eq!(
        ProjectedWatermark::try_from_meta(ServerSeq::new(7), Some(hash)).unwrap(),
        ProjectedWatermark::At { projected_seq: NonZeroServerSeq::try_new(7).unwrap(), projected_chain_hash: hash }
    );
    assert!(matches!(
        ProjectedWatermark::try_from_meta(ServerSeq::ZERO, Some(hash)),
        Err(TelemetryStoreError::InvalidProjectedWatermark)
    ));
    assert!(matches!(
        ProjectedWatermark::try_from_meta(ServerSeq::new(7), None),
        Err(TelemetryStoreError::InvalidProjectedWatermark)
    ));
}

#[test]
fn server_lsm_genesis_big_endian_260_seq_monotonic_clock_and_applied_command_scans() {
    let tmp = TempDir::new().unwrap();
    let sid = ServerId::from_uuid(u(1));
    let uid = UserId::from_uuid(u(2));
    let dev = DeviceId::from_uuid(u(3));
    let book = BookId::from_uuid(u(10));
    let g_hash = compute_genesis_chain_hash(sid, uid);

    let mut store = ServerLsmStore::open(tmp.path(), uid).unwrap();

    // 1) Empty genesis state & projected_seq > head_seq (0) -> FullRebuildRequired
    let empty_snap = store.snapshot();
    assert_eq!(empty_snap.head_seq().unwrap(), ServerSeq::ZERO);
    assert_eq!(
        empty_snap.read_head_state().unwrap(),
        ServerLsmHeadState { head_cursor: TimelineCursor::Genesis, server_clock_floor_ms: None }
    );
    assert_eq!(
        empty_snap.plan_projection_wake_reconcile(ProjectedWatermark::Genesis).unwrap(),
        ProjectionWakeReconcilePlan::UpToDate { head_cursor: TimelineCursor::Genesis }
    );
    assert_eq!(
        empty_snap.plan_projection_wake_reconcile(ProjectedWatermark::At {
            projected_seq: NonZeroServerSeq::try_new(1).unwrap(),
            projected_chain_hash: g_hash,
        }).unwrap(),
        ProjectionWakeReconcilePlan::FullRebuildRequired { target_head_seq: ServerSeq::ZERO }
    );
    drop(empty_snap);

    // 2) Commit 1..=255 with clock floor 500_000, then 256..=260 with smaller clock floor 400_000.
    let mut prev = g_hash;
    let mut events_all = Vec::with_capacity(260);
    for seq in 1u64..=260 {
        let ev = make_title_event(seq, prev, dev, book);
        prev = ev.chain_hash;
        events_all.push(ev);
    }
    let batch1_events = events_all[..255].to_vec();
    let batch1_receipts: Vec<AppliedCommandReceipt> = batch1_events
        .iter()
        .map(|ev| AppliedCommandReceipt::Accepted { command_id: ev.event_id, server_seq: ev.server_seq })
        .collect();
    store.commit_authoritative_batch(&AuthoritativeEventBatch {
        appended_events: batch1_events,
        applied_receipts: batch1_receipts,
        catalog_snapshot_upserts: Vec::new(),
        server_clock_floor_ms: Timestamp::from_millis(500_000),
    }).unwrap();

    let cmd_rej = CommandId::from_uuid(u(0x99_999));
    let batch2_events = events_all[255..].to_vec();
    let mut batch2_receipts: Vec<AppliedCommandReceipt> = batch2_events
        .iter()
        .map(|ev| AppliedCommandReceipt::Accepted { command_id: ev.event_id, server_seq: ev.server_seq })
        .collect();
    batch2_receipts.push(AppliedCommandReceipt::Rejected { command_id: cmd_rej, code: ErrorCode::EntityNotFound });
    store.commit_authoritative_batch(&AuthoritativeEventBatch {
        appended_events: batch2_events,
        applied_receipts: batch2_receipts,
        catalog_snapshot_upserts: Vec::new(),
        server_clock_floor_ms: Timestamp::from_millis(400_000),
    }).unwrap();

    let ev260 = &events_all[259];
    let snap = store.snapshot();
    assert_eq!(snap.head_seq().unwrap(), ServerSeq::new(260));
    assert_eq!(
        snap.read_head_state().unwrap(),
        ServerLsmHeadState {
            head_cursor: TimelineCursor::At {
                server_seq: ev260.server_seq, event_id: ev260.event_id, chain_hash: ev260.chain_hash,
            },
            server_clock_floor_ms: Some(Timestamp::from_millis(500_000)),
        },
        "server_clock_floor_ms MUST remain monotonic and never regress from 500_000 to 400_000"
    );

    // Big-endian range scans across 9->10 and 255->256 boundaries + limit truncation
    let r251_255 = snap.scan_events_range(ServerSeq::new(250), ServerSeq::new(260), NonZeroUsize::new(5).unwrap()).unwrap();
    let seqs_251_255: Vec<u64> = r251_255.iter().map(|e| e.server_seq.get()).collect();
    assert_eq!(seqs_251_255, vec![251, 252, 253, 254, 255]);
    let r255_260 = snap.scan_events_range(ServerSeq::new(254), ServerSeq::new(260), NonZeroUsize::new(10).unwrap()).unwrap();
    let seqs_255_260: Vec<u64> = r255_260.iter().map(|e| e.server_seq.get()).collect();
    assert_eq!(seqs_255_260, vec![255, 256, 257, 258, 259, 260]);

    // get_applied_command + paginated scan_applied_commands
    assert_eq!(
        snap.get_applied_command(events_all[0].event_id).unwrap(),
        Some(AppliedCommandReceipt::Accepted { command_id: events_all[0].event_id, server_seq: events_all[0].server_seq })
    );
    assert_eq!(
        snap.get_applied_command(cmd_rej).unwrap(),
        Some(AppliedCommandReceipt::Rejected { command_id: cmd_rej, code: ErrorCode::EntityNotFound })
    );
    assert_eq!(snap.get_applied_command(CommandId::from_uuid(u(0xEE_EEE))).unwrap(), None);
    let page1 = snap.scan_applied_commands(None, NonZeroUsize::new(10).unwrap()).unwrap();
    assert_eq!(page1.len(), 10);
    let last_p1 = receipt_cmd_id(page1.last().unwrap());
    let page2 = snap.scan_applied_commands(Some(last_p1), NonZeroUsize::new(10).unwrap()).unwrap();
    assert_eq!(page2.len(), 10);
    assert!(page2.iter().all(|r| receipt_cmd_id(r) > last_p1), "scan_applied_commands must resume strictly after cursor");

    // projected_seq > head_seq (261 > 260) -> FullRebuildRequired
    assert_eq!(
        snap.plan_projection_wake_reconcile(ProjectedWatermark::At {
            projected_seq: NonZeroServerSeq::try_new(261).unwrap(),
            projected_chain_hash: ev260.chain_hash,
        }).unwrap(),
        ProjectionWakeReconcilePlan::FullRebuildRequired { target_head_seq: ServerSeq::new(260) }
    );

    drop(snap);
    store.close_and_drain().unwrap();

    // Reopen and verify big-endian head_seq == 260 and monotonic clock floor persist.
    let reopened = ServerLsmStore::open(tmp.path(), uid).unwrap();
    let reopen_snap = reopened.snapshot();
    assert_eq!(reopen_snap.head_seq().unwrap(), ServerSeq::new(260));
    assert_eq!(reopen_snap.server_clock_floor().unwrap(), Some(Timestamp::from_millis(500_000)));
    drop(reopen_snap);
    reopened.close_and_drain().unwrap();

    // Verify physical ks_event_log stores 8B big-endian server_seq keys up to 260u64.to_be_bytes().
    let raw_db = fjall::Database::builder(tmp.path()).open().unwrap();
    assert!(raw_db.keyspace_exists(KS_EVENT_LOG));
    let ks_events = raw_db.keyspace(KS_EVENT_LOG, fjall::KeyspaceCreateOptions::default).unwrap();
    assert_eq!(ks_events.len().unwrap(), 260);
    assert!(ks_events.contains_key(1u64.to_be_bytes()).unwrap());
    assert!(ks_events.contains_key(260u64.to_be_bytes()).unwrap());
    let (last_k, _) = ks_events.iter().next_back().unwrap().into_inner().unwrap();
    assert_eq!(last_k.as_ref(), &260u64.to_be_bytes());
}
