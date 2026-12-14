#[cfg(test)]
mod tests {
    use std::{collections::{BTreeMap, BTreeSet}, num::NonZeroUsize, sync::Arc, time::Duration};
    use proptest::prelude::*;
    use shiro_book_container::{BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, parse_container_header};
    use shiro_crypto::{compute_chain_step_bytes, compute_genesis_chain_hash};
    use shiro_domain::{
        BookAuthor, BookId, BookProgression, BookTitle, BookType, BookmarkId, BookmarkLabel,
        BookmarkLocator, CommandId, ContentHash, DeviceId, FileSize, GroupId, GroupName,
        HighlightAppearance, HighlightColor, HighlightLocator, NormalizedRect, PageCount,
        PdfDestination, PdfPageRects, PdfSelectionTarget, ServerId, SpanId, SpanQuote, TagColor,
        TagId, TagName, TagValueRule, Timestamp, UserId,
    };
    use shiro_error_catalog::ErrorCode;
    use shiro_protocol::{
        AppliedCommandReceipt, BookMetadataFieldPatch, CommandEnvelope, Hlc, LibraryCommand,
        NonZeroDuration, NonZeroServerSeq, RawRuntimeConfig, ServerSeq, ServerWsFrame,
        SnapshotChunkPayload, TimelineCursor, ValidatedRuntimeConfig,
    };
    use shiro_sqlite_models::{ConnectionDrainBarrier, SqliteDriverConfig};
    use shiro_sync_kernel::{AdjudicationOutcome, AttrHlcMap, DomainSliceSnapshot, StateTransitionEffect, TombstoneDelta, TombstoneSet, apply_command};
    use shiro_telemetry::{AuthoritativeEventBatch, BookCatalogSnapshotRecord, ProjectedWatermark, ServerEventRecord, ServerLsmStore};
    use tempfile::TempDir;
    use tokio::sync::mpsc;
    use uuid::Uuid;
    use crate::{
        CasRegistry, CatchUpPlan, ServerRuntimeConfig,
        actor::catchup::{plan_catchup_after_gate2, stream_catchup_frames},
        db::projection_db::{PinnedWatermarkAnchor, ProjectionReadPool, ProjectionWriteDb},
    };

    fn u(n: u128) -> Uuid { Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0000u128 | n) }
    fn bid(n: u8) -> BookId { BookId::from_uuid(u(0x100 + u128::from(n))) }
    fn gid(n: u8) -> GroupId { GroupId::from_uuid(u(0x200 + u128::from(n))) }
    fn tid(n: u8) -> TagId { TagId::from_uuid(u(0x300 + u128::from(n))) }
    fn bmid(n: u8) -> BookmarkId { BookmarkId::from_uuid(u(0x400 + u128::from(n))) }
    fn spid(n: u8) -> SpanId { SpanId::from_uuid(u(0x500 + u128::from(n))) }
    fn cid(n: u128) -> CommandId { CommandId::from_uuid(u(0x600 + n)) }

    #[derive(Debug, Clone)]
    enum SimOp {
        AddBook(u8, Option<u8>, u8),
        RenameBook(u8, u8),
        SetBookMeta(u8, u8),
        DeleteBook(u8),
        CreateGroup(u8, Option<u8>, u8),
        MoveGroup(u8, Option<u8>),
        DeleteGroup(u8),
        CreateTag(u8),
        AttachTag(u8, u8),
        AddBookmark(u8, u8, u32),
        AddBookSpan(u8, u8),
    }

    fn sim_op_strategy() -> impl Strategy<Value = SimOp> {
        prop_oneof![
            (1u8..=4, prop::option::of(0u8..=2), 0u8..=2).prop_map(|(s, g, t)| SimOp::AddBook(s, g, t)),
            (1u8..=4, 0u8..=3).prop_map(|(s, t)| SimOp::RenameBook(s, t)),
            (1u8..=4, 0u8..=2).prop_map(|(s, a)| SimOp::SetBookMeta(s, a)),
            (1u8..=4).prop_map(SimOp::DeleteBook),
            (1u8..=3, prop::option::of(0u8..=2), 0u8..=2).prop_map(|(s, p, n)| SimOp::CreateGroup(s, p, n)),
            (1u8..=3, prop::option::of(0u8..=2)).prop_map(|(s, p)| SimOp::MoveGroup(s, p)),
            (1u8..=3).prop_map(SimOp::DeleteGroup),
            (1u8..=2).prop_map(SimOp::CreateTag),
            (1u8..=4, 1u8..=2).prop_map(|(b, t)| SimOp::AttachTag(b, t)),
            (1u8..=3, 1u8..=3, 0u32..=5).prop_map(|(bm, b, p)| SimOp::AddBookmark(bm, b, p)),
            (1u8..=3, 1u8..=3).prop_map(|(sp, b)| SimOp::AddBookSpan(sp, b)),
        ]
    }

    fn runtime_with_threshold(checkpoint_lag_threshold: u64) -> ValidatedRuntimeConfig {
        ServerRuntimeConfig::validate_runtime_raw(RawRuntimeConfig {
            ui_diff_coalesce_window_ms: 80, idle_keepalive_min_ms: 25_000, idle_keepalive_max_ms: 30_000,
            active_reading_pulse_min_ms: 10_000, active_reading_pulse_max_ms: 15_000,
            ws_inbound_idle_timeout_ms: 60_000, cross_device_progress_query_timeout_ms: 1_500,
            progress_sample_debounce_min_ms: 1_500, progress_sample_debounce_max_ms: 2_000,
            sensor_aggregation_window_min_ms: 3_000, sensor_aggregation_window_max_ms: 5_000,
            relational_batch_chunk_size: 200, db_max_bind_params: 32_766, max_unacked_ever_sent: 500,
            checkpoint_lag_threshold, max_clock_drift_ms: 300_000, actor_idle_hibernation_timeout_ms: 60_000,
            sandbox_task_timeout_ms: 10_000, sandbox_rotation_quota: 50,
        }).unwrap()
    }

    fn apply_eff(s: &mut DomainSliceSnapshot, h: &mut AttrHlcMap, t: &mut TombstoneSet, e: &StateTransitionEffect) {
        if let Some(m) = &e.slice_delta { s.apply_mutation(m); }
        h.apply_delta(&e.hlc_delta);
        t.apply_delta(&e.tombstone_delta);
    }

    fn fold_chunk(
        s: &mut DomainSliceSnapshot,
        h: &mut AttrHlcMap,
        t: &mut TombstoneSet,
        seen: &mut BTreeSet<&'static str>,
        p: SnapshotChunkPayload,
    ) {
        match p {
            SnapshotChunkPayload::Groups(xs) => { if !xs.is_empty() { seen.insert("groups"); } for g in xs { s.groups.insert(g.id, g); } }
            SnapshotChunkPayload::Tags(xs) => { if !xs.is_empty() { seen.insert("tags"); } for tg in xs { s.tags.insert(tg.id, tg); } }
            SnapshotChunkPayload::Books(xs) => { if !xs.is_empty() { seen.insert("books"); } for b in xs { s.book_directory.insert(b.id, (b.group_id, b.title.clone())); s.books.insert(b.id, b); } }
            SnapshotChunkPayload::BookMetadata(xs) => { if !xs.is_empty() { seen.insert("book_metadata"); } for (k, v) in xs { s.book_metadata.insert(k, v); } }
            SnapshotChunkPayload::BookTags(xs) => { if !xs.is_empty() { seen.insert("book_tags"); } for bt in xs { s.book_tags.insert((bt.book_id, bt.tag_id), bt); } }
            SnapshotChunkPayload::Bookmarks(xs) => { if !xs.is_empty() { seen.insert("bookmarks"); } for bm in xs { s.bookmarks.insert(bm.id, bm); } }
            SnapshotChunkPayload::BookSpans(xs) => { if !xs.is_empty() { seen.insert("book_spans"); } for sp in xs { s.spans.insert(sp.id, sp); } }
            SnapshotChunkPayload::AttrHlcs(xs) => { if !xs.is_empty() { seen.insert("attr_hlcs"); } for (k, v) in xs { h.insert(k, v); } }
            SnapshotChunkPayload::Tombstones(xs) => { if !xs.is_empty() { seen.insert("tombstones"); } t.apply_delta(&TombstoneDelta { upserted: xs, removed_rich_groups: vec![] }); }
        }
    }

    fn register_cas(reg: &CasRegistry, slot: u8) -> (ContentHash, BookType, FileSize) {
        let bt = if slot == 4 { BookType::Epub } else { BookType::Pdf };
        let (h, sz) = (ContentHash::from_bytes([0x30 + slot; 32]), 1024 + u64::from(slot) * 64);
        let mut hdr = [0u8; BOOK_CONTAINER_HEADER_LEN];
        hdr[0] = BOOK_CONTAINER_VERSION_V1;
        hdr[1] = bt.to_container_byte();
        hdr[2..34].copy_from_slice(h.as_bytes());
        hdr[34..42].copy_from_slice(&sz.to_be_bytes());
        reg.register_scanned_formal_container(&parse_container_header(&hdr, sz + BOOK_CONTAINER_HEADER_LEN as u64).unwrap());
        (h, bt, FileSize::try_new(sz).unwrap())
    }

    fn op_to_cmd(op: SimOp, cas_map: &BTreeMap<u8, (ContentHash, BookType, FileSize)>) -> LibraryCommand {
        match op {
            SimOp::AddBook(s, g, ti) => {
                let (file_hash, book_type, file_size) = cas_map[&s];
                LibraryCommand::AddBook { book_id: bid(s), file_hash, book_type, file_size, page_count: PageCount::new(40), title: BookTitle::parse(format!("Book-{ti}")).unwrap(), group_id: g.map(gid) }
            }
            SimOp::RenameBook(s, ti) => LibraryCommand::SetBookTitle { book_id: bid(s), title: BookTitle::parse(format!("T-{ti}")).unwrap() },
            SimOp::SetBookMeta(s, a) => LibraryCommand::SetBookMetadata {
                book_id: bid(s),
                patch: BookMetadataFieldPatch::Authors(vec![BookAuthor::parse(format!("Author-{a}")).unwrap()]),
            },
            SimOp::DeleteBook(s) => LibraryCommand::DeleteBook { book_id: bid(s) },
            SimOp::CreateGroup(s, p, ni) => LibraryCommand::CreateGroup { group_id: gid(s), name: GroupName::parse(format!("G-{ni}")).unwrap(), parent_id: p.map(gid) },
            SimOp::MoveGroup(s, p) => LibraryCommand::MoveGroup { group_id: gid(s), parent_id: p.map(gid) },
            SimOp::DeleteGroup(s) => LibraryCommand::DeleteGroup { group_id: gid(s) },
            SimOp::CreateTag(s) => LibraryCommand::CreateTag { tag_id: tid(s), name: TagName::parse(format!("Tag-{s}")).unwrap(), parent_id: None, color: TagColor::parse("#224466".into()).unwrap(), value_rule: TagValueRule::FlagOnly },
            SimOp::AttachTag(b, t) => LibraryCommand::AttachBookTag { book_id: bid(b), tag_id: tid(t), value: None },
            SimOp::AddBookmark(bm, b, page_index) => LibraryCommand::AddBookmark {
                bookmark_id: bmid(bm), book_id: bid(b),
                locator: BookmarkLocator::Pdf { destination: PdfDestination::PageOnly { page_index } },
                progression: Some(BookProgression::try_new(0.25).unwrap()),
                label: Some(BookmarkLabel::parse(format!("BM-{bm}")).unwrap()),
            },
            SimOp::AddBookSpan(sp, b) => {
                let rect = NormalizedRect::try_new(0.1, 0.2, 0.4, 0.1).unwrap();
                LibraryCommand::AddBookSpan {
                    span_id: spid(sp), book_id: bid(b),
                    locator: HighlightLocator::Pdf {
                        selection: PdfSelectionTarget {
                            pages: vec![
                                PdfPageRects { page_index: 1, rects: vec![rect] },
                                PdfPageRects { page_index: 2, rects: vec![rect] },
                            ],
                        },
                    },
                    progression: Some(BookProgression::try_new(0.5).unwrap()),
                    quote: SpanQuote::parse(format!("Quote-{sp}")).unwrap(),
                    appearance: HighlightAppearance::Highlight { color: HighlightColor::parse("#FFEE0080".into()).unwrap() },
                }
            }
        }
    }

    struct EquivalenceSummary {
        hist_ids: BTreeSet<BookId>,
        state2_none_cnt: usize,
        rejected_cnt: usize,
        seen_chunk_kinds: BTreeSet<&'static str>,
    }

    async fn verify_path_a_equals_path_b(ops: Vec<SimOp>, from_genesis: bool) -> Option<EquivalenceSummary> {
        let tmp = TempDir::new().unwrap();
        let (sid, uid, dev) = (ServerId::from_uuid(u(1)), UserId::from_uuid(u(2)), DeviceId::from_uuid(u(3)));
        let cas = CasRegistry::new();
        let cas_map: BTreeMap<_, _> = (1..=4u8).map(|s| (s, register_cas(&cas, s))).collect();
        let driver_cfg = SqliteDriverConfig { busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000)).unwrap(), read_pool_max_connections: NonZeroUsize::new(2).unwrap() };
        let (cfg_a, cfg_b) = (runtime_with_threshold(10_000), runtime_with_threshold(1));
        let mut lsm = ServerLsmStore::open(&tmp.path().join("lsm"), uid).unwrap();
        let proj_path = tmp.path().join("library.db");
        let mut pw = ProjectionWriteDb::open(&proj_path, &driver_cfg).await.unwrap();

        let (mut state, mut hlc_map, mut tombs) = (DomainSliceSnapshot::default(), AttrHlcMap::default(), TombstoneSet::default());
        let mut prev_chain = compute_genesis_chain_hash(sid, uid);
        let (mut next_seq, mut ever_sent, mut accepted_seqs, mut catalog_meta) = (1u64, Vec::new(), BTreeMap::new(), BTreeMap::new());
        let (mut accepted, mut rejected, mut state2_none_cnt, mut seq1_anchor) = (Vec::new(), Vec::new(), 0usize, None);
        // Reserve cid(1) (accepted seq 1) and an explicit other-device rejected cmd OUT of ever_sent to verify strict filtering!
        let other_device_accepted_cid = cid(1);
        let other_device_rejected_cid = cid(9_999);

        let mut cmds = vec![(1u128, LibraryCommand::CreateGroup {
            group_id: gid(0), name: GroupName::parse("Root".into()).unwrap(), parent_id: None,
        })];
        cmds.extend(ops.into_iter().enumerate().map(|(i, op)| ((i as u128) + 2, op_to_cmd(op, &cas_map))));

        for (n, cmd) in cmds {
            let wall = 1_700_000_000_000u64 + (n as u64) * 1_000;
            let env = CommandEnvelope {
                command_id: cid(n), precondition_cmd_ids: vec![],
                occurred_at: Timestamp::from_millis(wall as i64), hlc: Hlc::new(wall, 0, dev), command: cmd,
            };
            if env.command_id != other_device_accepted_cid {
                ever_sent.push(env.command_id);
            }
            let eff_opt = match apply_command(&state, &hlc_map, &tombs, &cas, &env) {
                AdjudicationOutcome::OrthogonalMerge(eff) => Some(eff),
                AdjudicationOutcome::SemanticReconciliation { effect, .. } => {
                    if effect.is_none() { state2_none_cnt += 1; }
                    effect
                }
                AdjudicationOutcome::HardRejection(r) => {
                    rejected.push(AppliedCommandReceipt::Rejected { command_id: env.command_id, code: r.catalog_code() });
                    continue;
                }
            };
            let before = state.clone();
            if let Some(ref eff) = eff_opt { apply_eff(&mut state, &mut hlc_map, &mut tombs, eff); }
            let nz = NonZeroServerSeq::try_new(next_seq).unwrap();
            let ch = compute_chain_step_bytes(prev_chain, nz.to_be_bytes(), env.command_id, &env.canonical_bytes().unwrap());
            prev_chain = ch;
            let cats: Vec<_> = state.books.values().map(|b| {
                catalog_meta.insert(b.id, (b.file_hash, b.book_type, b.file_size));
                BookCatalogSnapshotRecord {
                    book_id: b.id, file_hash: b.file_hash, title_snapshot: b.title.clone(),
                    authors_snapshot: vec![], book_type: b.book_type, language: None,
                }
            }).collect();
            let hist_step: BTreeMap<BookId, (ContentHash, BookType, FileSize)> = tombs.books.keys().filter_map(|b| {
                catalog_meta.get(b).map(|&(fh, bt, sz)| (*b, (fh, bt, sz)))
            }).collect();
            let rec = ServerEventRecord { server_seq: nz, event_id: env.command_id, chain_hash: ch, envelope: env };
            accepted_seqs.insert(rec.event_id, next_seq);
            if next_seq == 1 {
                seq1_anchor = Some((state.clone(), hlc_map.clone(), tombs.clone(), TimelineCursor::At { server_seq: nz, event_id: rec.event_id, chain_hash: ch }));
            }
            accepted.push((rec, before, eff_opt, cats, hist_step));
            next_seq += 1;
        }
        let total = accepted.len() as u64;
        if total < 4 { return None; }
        let k_cutoff = total / 2;
        let expected_hist_entries = accepted[(k_cutoff - 1) as usize].4.clone();
        let expected_hist_ids: BTreeSet<BookId> = expected_hist_entries.keys().copied().collect();

        for (idx, (rec, before, eff_opt, cats, _)) in accepted.iter().enumerate() {
            let mut receipts = vec![AppliedCommandReceipt::Accepted { command_id: rec.event_id, server_seq: rec.server_seq }];
            if idx == 0 {
                receipts.extend(rejected.clone());
                receipts.push(AppliedCommandReceipt::Rejected {
                    command_id: other_device_rejected_cid,
                    code: ErrorCode::EntityNotFound,
                });
            }
            lsm.commit_authoritative_batch(&AuthoritativeEventBatch {
                appended_events: vec![rec.clone()], applied_receipts: receipts, catalog_snapshot_upserts: cats.clone(),
                server_clock_floor_ms: rec.envelope.occurred_at,
            }).unwrap();
            if rec.server_seq.get() <= k_cutoff {
                let mut tx = pw.begin_projection_tx().await.unwrap();
                if let Some(eff) = eff_opt { tx.apply_transition_four_phase(before, eff, &cfg_a).await.unwrap(); }
                tx.update_projection_meta(rec.server_seq, rec.chain_hash, rec.envelope.hlc).await.unwrap();
                tx.commit().await.unwrap();
            }
        }
        let (_, wb) = pw.into_drain_barrier();
        wb.wait_zero().await;

        let ro_barrier = ConnectionDrainBarrier::new();
        let rpool = ProjectionReadPool::open(&proj_path, &driver_cfg, Arc::clone(&ro_barrier)).await.unwrap();
        let now = Timestamp::from_millis(1_700_000_999_000);
        let (mut state_a, mut hlc_a, mut tombs_a, after_cursor, after_seq_wire) = if from_genesis {
            (DomainSliceSnapshot::default(), AttrHlcMap::default(), TombstoneSet::default(), TimelineCursor::Genesis, ServerSeq::ZERO)
        } else {
            let (s, h, t, c) = seq1_anchor.unwrap();
            (s, h, t, c, ServerSeq::new(1))
        };

        // Path A (incremental events only; from Genesis use K=0 anchor so Path A streams 1..=total)
        let k_rec = &accepted[(k_cutoff - 1) as usize].0;
        let last_rec = &accepted.last().unwrap().0;
        let expected_head_cursor = TimelineCursor::At {
            server_seq: last_rec.server_seq,
            event_id: last_rec.event_id,
            chain_hash: last_rec.chain_hash,
        };
        let mut rh_a = rpool.checkout();
        let (anc_a_real, ptx_a) = rh_a.begin_read_tx().await.unwrap().pin_watermark_first().await.unwrap();
        let anc_a = if from_genesis {
            PinnedWatermarkAnchor { watermark: ProjectedWatermark::Genesis, max_hlc: Hlc::ZERO }
        } else {
            anc_a_real
        };
        let snap_a = lsm.snapshot();
        let plan_a = plan_catchup_after_gate2(after_cursor, &ever_sent, anc_a, &snap_a, &cas, &cfg_a, now).unwrap();
        assert_eq!(
            plan_a,
            CatchUpPlan::PathAIncremental {
                after_cursor,
                head_cursor: expected_head_cursor,
                server_now_ms: now,
            },
        );
        let (tx_a, mut rx_a) = mpsc::channel(256);
        stream_catchup_frames(plan_a, ptx_a, snap_a, &cfg_a, &tx_a, after_seq_wire).await.unwrap();
        drop(tx_a);
        let mut head_a = None;
        let mut a_deltas = Vec::new();
        while let Some(f) = rx_a.recv().await {
            match f {
                ServerWsFrame::ServerDelta { server_seq, event_id, chain_hash, envelope, server_now_ms } => {
                    assert!(head_a.is_none(), "Path A ServerDelta must precede CaughtUp");
                    assert_eq!(server_now_ms, now, "Path A ServerDelta server_now_ms mismatch");
                    a_deltas.push((server_seq, event_id, chain_hash));
                    match apply_command(&state_a, &hlc_a, &tombs_a, &cas, &envelope) {
                        AdjudicationOutcome::OrthogonalMerge(e) | AdjudicationOutcome::SemanticReconciliation { effect: Some(e), .. } => apply_eff(&mut state_a, &mut hlc_a, &mut tombs_a, &e),
                        AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => {}
                        AdjudicationOutcome::HardRejection(r) => panic!("unexpected HardRejection in Path A delta: {r:?}"),
                    }
                }
                ServerWsFrame::CaughtUp { head_cursor, server_now_ms } => {
                    assert!(head_a.is_none(), "Path A must emit CaughtUp exactly once");
                    assert_eq!(server_now_ms, now, "Path A CaughtUp server_now_ms mismatch");
                    head_a = Some(head_cursor);
                }
                other => panic!("unexpected Path A frame: {other:?}"),
            }
        }
        let expected_a_deltas: Vec<_> = accepted[(after_seq_wire.as_u64() as usize)..]
            .iter()
            .map(|(r, ..)| (r.server_seq, r.event_id, r.chain_hash))
            .collect();
        assert!(!a_deltas.is_empty(), "Path A must emit non-empty (after_seq..=total] delta sequence");
        assert_eq!(
            a_deltas[0].0.get(),
            after_seq_wire.as_u64() + 1,
            "Path A first ServerDelta must strictly start at after_seq + 1 (left-open interval)",
        );
        assert_eq!(
            a_deltas, expected_a_deltas,
            "Path A ServerDelta (server_seq, event_id, chain_hash) sequence must exactly match (after_seq..=total]",
        );
        assert_eq!(head_a, Some(expected_head_cursor));

        // Path B (when from_genesis == true, even cfg_a with lag_threshold = 10_000 MUST select Path B!)
        let mut rh_b = rpool.checkout();
        let (anc_b, ptx_b) = rh_b.begin_read_tx().await.unwrap().pin_watermark_first().await.unwrap();
        let snap_b = lsm.snapshot();
        let cfg_for_b = if from_genesis { &cfg_a } else { &cfg_b };
        let plan_b = plan_catchup_after_gate2(after_cursor, &ever_sent, anc_b, &snap_b, &cas, cfg_for_b, now).unwrap();
        match &plan_b {
            CatchUpPlan::PathBPrefixCheckpoint {
                checkpoint_seq,
                event_id_k,
                chain_hash_k,
                max_hlc_k,
                head_cursor,
                reconciled_commands: _,
                historical_cas_manifests: _,
                server_now_ms,
            } => {
                assert_eq!(*checkpoint_seq, k_rec.server_seq);
                assert_eq!(*event_id_k, k_rec.event_id);
                assert_eq!(*chain_hash_k, k_rec.chain_hash);
                assert_eq!(*max_hlc_k, k_rec.envelope.hlc);
                assert_eq!(*head_cursor, expected_head_cursor);
                assert_eq!(*server_now_ms, now);
            }
            other => panic!("expected PathBPrefixCheckpoint(K={k_cutoff}), got {other:?}"),
        }
        let (tx_b, mut rx_b) = mpsc::channel(256);
        stream_catchup_frames(plan_b, ptx_b, snap_b, cfg_for_b, &tx_b, after_seq_wire).await.unwrap();
        drop(tx_b);

        let ever_sent_set: BTreeSet<CommandId> = ever_sent.iter().copied().collect();
        let (mut state_b, mut hlc_b, mut tombs_b) = (DomainSliceSnapshot::default(), AttrHlcMap::default(), TombstoneSet::default());
        let (mut head_b, mut saw_begin, mut saw_end, mut next_chunk_idx) = (None, false, false, 0u32);
        let (mut b_tail_deltas, mut b_tail_ids, mut b_rec, mut seen_chunk_kinds) = (Vec::new(), BTreeSet::new(), Vec::new(), BTreeSet::new());
        while let Some(f) = rx_b.recv().await {
            match f {
                ServerWsFrame::SnapshotBegin {
                    checkpoint_seq,
                    event_id_k,
                    chain_hash_k,
                    max_hlc_k,
                    reconciled_commands,
                    historical_cas_manifests,
                    server_now_ms,
                } => {
                    assert!(!saw_begin && !saw_end, "SnapshotBegin must arrive exactly once first");
                    saw_begin = true;
                    assert_eq!(checkpoint_seq, k_rec.server_seq);
                    assert_eq!(event_id_k, k_rec.event_id, "SnapshotBegin event_id_k must match seq=K");
                    assert_eq!(chain_hash_k, k_rec.chain_hash, "SnapshotBegin chain_hash_k must match seq=K");
                    assert_eq!(max_hlc_k, k_rec.envelope.hlc, "SnapshotBegin max_hlc_k must match seq=K HLC");
                    assert_eq!(server_now_ms, now, "SnapshotBegin server_now_ms mismatch");
                    assert!(reconciled_commands.iter().all(|r| !matches!(r, AppliedCommandReceipt::Accepted { server_seq, .. } if server_seq.get() > k_cutoff)));
                    // Verify strict ever_sent_cmd_ids filtering: NO unrequested / other-device receipts may leak in!
                    for r in &reconciled_commands {
                        let rcid = match r {
                            AppliedCommandReceipt::Accepted { command_id, .. }
                            | AppliedCommandReceipt::Rejected { command_id, .. } => *command_id,
                        };
                        assert!(ever_sent_set.contains(&rcid), "reconciled_commands leaked unrequested cmd {rcid:?}");
                        assert_ne!(rcid, other_device_accepted_cid);
                        assert_ne!(rcid, other_device_rejected_cid);
                    }
                    // Verify ALL 4 fields (book_id, file_hash, book_type, file_size) of historical_cas_manifests!
                    assert_eq!(historical_cas_manifests.len(), expected_hist_entries.len());
                    let actual_hist: BTreeMap<BookId, (ContentHash, BookType, FileSize)> = historical_cas_manifests
                        .iter()
                        .map(|e| (e.book_id, (e.file_hash, e.book_type, e.file_size)))
                        .collect();
                    assert_eq!(actual_hist, expected_hist_entries, "historical_cas_manifests must match T_K ∩ catalog with CasRegistry metadata");
                    b_rec = reconciled_commands;
                }
                ServerWsFrame::SnapshotChunk { chunk_index, payload } => {
                    assert!(saw_begin && !saw_end, "SnapshotChunk must arrive strictly between SnapshotBegin and SnapshotEnd");
                    assert_eq!(chunk_index.as_u32(), next_chunk_idx, "SnapshotChunk.chunk_index must increment strictly by +1 from 0");
                    next_chunk_idx += 1;
                    fold_chunk(&mut state_b, &mut hlc_b, &mut tombs_b, &mut seen_chunk_kinds, payload);
                }
                ServerWsFrame::SnapshotEnd { checkpoint_seq, event_id_k, chain_hash_k } => {
                    assert!(saw_begin && !saw_end, "SnapshotEnd must arrive once after SnapshotBegin");
                    assert_eq!(checkpoint_seq, k_rec.server_seq);
                    assert_eq!(event_id_k, k_rec.event_id, "SnapshotEnd event_id_k must match seq=K");
                    assert_eq!(chain_hash_k, k_rec.chain_hash, "SnapshotEnd chain_hash_k must match seq=K");
                    saw_end = true;
                }
                ServerWsFrame::ServerDelta { server_seq, event_id, chain_hash, envelope, server_now_ms } => {
                    assert!(saw_end && head_b.is_none(), "Path B tail ServerDelta must arrive after SnapshotEnd and before CaughtUp");
                    assert!(server_seq.get() > k_cutoff);
                    assert_eq!(server_now_ms, now, "Path B tail ServerDelta server_now_ms mismatch");
                    b_tail_deltas.push((server_seq, event_id, chain_hash));
                    b_tail_ids.insert(event_id);
                    match apply_command(&state_b, &hlc_b, &tombs_b, &cas, &envelope) {
                        AdjudicationOutcome::OrthogonalMerge(e) | AdjudicationOutcome::SemanticReconciliation { effect: Some(e), .. } => apply_eff(&mut state_b, &mut hlc_b, &mut tombs_b, &e),
                        AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => {}
                        AdjudicationOutcome::HardRejection(r) => panic!("unexpected HardRejection in Path B tail: {r:?}"),
                    }
                }
                ServerWsFrame::CaughtUp { head_cursor, server_now_ms } => {
                    assert!(saw_end && head_b.is_none(), "Path B CaughtUp must arrive once after SnapshotEnd");
                    assert_eq!(server_now_ms, now, "Path B CaughtUp server_now_ms mismatch");
                    head_b = Some(head_cursor);
                }
                other => panic!("unexpected Path B frame: {other:?}"),
            }
        }
        assert!(saw_begin && saw_end, "Path B must emit SnapshotBegin and SnapshotEnd");
        let expected_b_tail: Vec<_> = accepted[(k_cutoff as usize)..]
            .iter()
            .map(|(r, ..)| (r.server_seq, r.event_id, r.chain_hash))
            .collect();
        assert_eq!(
            b_tail_deltas, expected_b_tail,
            "Path B tail ServerDelta (server_seq, event_id, chain_hash) sequence must exactly match (K+1..=total]",
        );
        assert_eq!(head_b, Some(expected_head_cursor));

        assert_eq!((state_a, hlc_a, tombs_a, head_a), (state_b, hlc_b, tombs_b, head_b));
        for r in &rejected { assert!(b_rec.contains(r), "rejected receipt {r:?} missing from SnapshotBegin.reconciled_commands"); }
        for (&id, &seq) in &accepted_seqs {
            if !ever_sent_set.contains(&id) { continue; }
            if seq <= k_cutoff {
                assert!(b_rec.iter().any(|r| matches!(r, AppliedCommandReceipt::Accepted { command_id, .. } if *command_id == id)));
            } else { assert!(b_tail_ids.contains(&id)); }
        }
        lsm.close_and_drain().unwrap();
        drop((rh_a, rh_b, rpool));
        ro_barrier.wait_zero().await;
        Some(EquivalenceSummary { hist_ids: expected_hist_ids, state2_none_cnt, rejected_cnt: rejected.len(), seen_chunk_kinds })
    }

    fn all_nine_variant_ops() -> Vec<SimOp> {
        vec![
            SimOp::CreateTag(1),
            SimOp::AddBook(1, Some(0), 1),
            SimOp::SetBookMeta(1, 1),
            SimOp::AttachTag(1, 1),
            SimOp::AddBookmark(1, 1, 2),
            SimOp::AddBookSpan(1, 1),
            SimOp::AddBook(4, Some(0), 0),
            SimOp::AddBook(4, Some(0), 0), // State ② IdempotentNoop (effect: None <= K)
            SimOp::DeleteBook(4),          // <= K: populates tombstones & T_K ∩ catalog!
            SimOp::AddBook(4, Some(0), 1), // HardRejection(BookPurged)
            // Tail events (> K):
            SimOp::RenameBook(4, 1),       // State ② DeleteWinsAbsorbed (effect: None > K)
            SimOp::AddBook(2, Some(0), 2),
            SimOp::SetBookMeta(2, 2),
            SimOp::AddBookmark(2, 2, 3),
            SimOp::AddBookSpan(2, 2),
            SimOp::RenameBook(1, 3),
            SimOp::CreateGroup(2, Some(0), 2),
            SimOp::AddBook(3, Some(2), 3),
            SimOp::RenameBook(2, 4),
            SimOp::AttachTag(2, 1),
        ]
    }

    #[tokio::test]
    async fn deterministic_path_b_covers_all_9_snapshot_chunks_historical_cas_filtering_and_genesis() {
        let expected_all_9 = BTreeSet::from([
            "groups", "tags", "books", "book_metadata", "book_tags",
            "bookmarks", "book_spans", "attr_hlcs", "tombstones",
        ]);

        // 1) Non-zero cursor (after_seq = 1): all 9 SnapshotChunkPayload variants non-empty & Path A == Path B!
        let sum1 = verify_path_a_equals_path_b(all_nine_variant_ops(), false).await.unwrap();
        assert_eq!(sum1.hist_ids, BTreeSet::from([bid(4)]));
        assert_eq!((sum1.state2_none_cnt, sum1.rejected_cnt), (2, 1));
        assert_eq!(sum1.seen_chunk_kinds, expected_all_9, "all 9 SnapshotChunkPayload variants MUST be non-empty in Path B");

        // 2) Genesis cursor (after_seq == 0): new device takes Path B even under high lag_threshold, bit-for-bit == Path A!
        let sum0 = verify_path_a_equals_path_b(all_nine_variant_ops(), true).await.unwrap();
        assert_eq!(sum0.hist_ids, BTreeSet::from([bid(4)]));
        assert_eq!(sum0.seen_chunk_kinds, expected_all_9);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]
        #[test]
        fn proptest_catchup_path_a_equals_path_b_bit_for_bit(ops in prop::collection::vec(sim_op_strategy(), 4..12)) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let _ = rt.block_on(verify_path_a_equals_path_b(ops, false));
        }
    }
}
