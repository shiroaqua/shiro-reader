#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, num::NonZeroUsize};
    use proptest::prelude::*;
    use shiro_book_container::{
        BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, parse_container_header,
    };
    use shiro_domain::{
        BookId, BookSubtitle, BookTitle, BookType, BookmarkId, BookmarkLabel, BookmarkLocator,
        ChainHash, CommandId, ContentHash, DeviceId, EpubPointCfi, EpubPointTarget, EpubRangeCfi,
        EpubResourcePath, FileSize, GroupId, GroupName, HighlightAppearance, HighlightColor,
        HighlightLocator, PageCount, SpanId, SpanQuote, TagColor, TagId, TagName, TagValueRule,
        Timestamp,
    };
    use shiro_protocol::{
        BookMetadataFieldPatch, CommandEnvelope, DepKind, Hlc, LibraryCommand, NonZeroDuration,
        NonZeroServerSeq, SnapshotChunkPayload, TimelineCursor, Tombstone, ValidatedRuntimeConfig,
    };
    use shiro_sqlite_models::SqliteDriverConfig;
    use shiro_sync_kernel::{
        AdjudicationOutcome, AttrHlcMap, DomainSliceSnapshot, Footprint, StateSliceId,
        StateTransitionEffect, TombstoneSet, apply_command,
    };
    use tempfile::tempdir;
    use uuid::Uuid;

    use crate::{
        BaseSyncMetaState, FlatCausalDag, InboundServerDelta, LocalCasRegistry, OutboxEdge,
        OutboxEntryMeta, PersistedConflictInboxEntry, PersistedOutboxDep, WorkspaceHandle,
        default_client_runtime_config,
        dag::{LocalWriteClockInput, submit_local_command},
        db::{
            query_archived_books, query_book_bookmarks, query_book_detail, query_book_spans,
            query_book_tag_index, query_bookshelf_cards, query_conflict_inbox, query_group_tree,
            query_tag_tree,
        },
    };
    use crate::rebase::scoped_rebase::execute_remote_delta_rebase;

    type KernelState = (DomainSliceSnapshot, AttrHlcMap, TombstoneSet);

    fn uid(n: u128) -> Uuid { Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n) }
    fn book_id(n: u128) -> BookId { BookId::from_uuid(uid(0x100 + n)) }
    fn group_id(n: u128) -> GroupId { GroupId::from_uuid(uid(0x200 + n)) }
    fn tag_id(n: u128) -> TagId { TagId::from_uuid(uid(0x300 + n)) }
    fn bookmark_id(n: u128) -> BookmarkId { BookmarkId::from_uuid(uid(0x340 + n)) }
    fn span_id(n: u128) -> SpanId { SpanId::from_uuid(uid(0x380 + n)) }
    fn cmd_id(n: u128) -> CommandId { CommandId::from_uuid(uid(0x400 + n)) }
    fn dev_id(n: u128) -> DeviceId { DeviceId::from_uuid(uid(0x500 + n)) }
    fn hash_b(b: u8) -> ContentHash { ContentHash::from_bytes([b; 32]) }
    fn chain_b(b: u8) -> ChainHash { ChainHash::from_bytes([b; 32]) }
    fn hlc(w: u64, l: u16, n: u128) -> Hlc { Hlc::new(w, l, dev_id(n)) }
    fn ts(ms: i64) -> Timestamp { Timestamp::from_millis(ms) }
    fn title(s: &str) -> BookTitle { BookTitle::parse(s.to_owned()).unwrap() }
    fn driver_cfg() -> SqliteDriverConfig {
        SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(std::time::Duration::from_millis(2_000)).unwrap(),
            read_pool_max_connections: NonZeroUsize::new(4).unwrap(),
        }
    }
    fn register_mem_cas(cas: &LocalCasRegistry, b: u8) {
        let mut hdr = [0u8; BOOK_CONTAINER_HEADER_LEN];
        hdr[0] = BOOK_CONTAINER_VERSION_V1;
        hdr[1] = BookType::Epub.to_container_byte();
        hdr[2..34].copy_from_slice(hash_b(b).as_bytes());
        hdr[34..42].copy_from_slice(&1024u64.to_be_bytes());
        cas.register_verified_on_disk(&parse_container_header(&hdr, 1024 + BOOK_CONTAINER_HEADER_LEN as u64).unwrap());
    }
    fn apply_eff(st: &mut KernelState, eff: &StateTransitionEffect) {
        if let Some(m) = &eff.slice_delta { st.0.apply_mutation(m); }
        st.1.apply_delta(&eff.hlc_delta);
        st.2.apply_delta(&eff.tombstone_delta);
    }

    #[derive(Debug, Clone)]
    enum GenOp {
        AddBook(u8, u8, Option<u8>),
        SetTitle(u8, u8),
        SetSubtitle(u8, u8),
        MoveBook(u8, Option<u8>),
        ArchiveBook(u8, bool),
        DeleteBook(u8),
        CreateGroup(u8, u8, Option<u8>),
        RenameGroup(u8, u8),
        ArchiveGroup(u8, bool),
        MoveGroup(u8, Option<u8>),
        DeleteGroup(u8),
        CreateTag(u8, u8, Option<u8>),
        RenameTag(u8, u8),
        RecolorTag(u8, u8),
        MoveTag(u8, Option<u8>),
        DeleteTag(u8),
        AttachTag(u8, u8),
        DetachTag(u8, u8),
        AddBookmark(u8, u8, u8),
        UpdateBookmarkLabel(u8, u8, u8),
        DeleteBookmark(u8, u8),
        AddBookSpan(u8, u8, u8),
        RestyleBookSpan(u8, u8, u8),
        DeleteBookSpan(u8, u8),
    }

    impl GenOp {
        fn into_command(self) -> LibraryCommand {
            let color_hex = |c: u8| match c % 3 {
                0 => "#112233",
                1 => "#336699",
                _ => "#994422",
            };
            let hl_color = |c: u8| match c % 3 {
                0 => "#FFEE0080",
                1 => "#00EEFF80",
                _ => "#FF88CC80",
            };
            match self {
                Self::AddBook(b, t, g) => LibraryCommand::AddBook {
                    book_id: book_id(u128::from(b)), file_hash: hash_b(b), book_type: BookType::Epub,
                    file_size: FileSize::try_new(1024).unwrap(), page_count: PageCount::new(30),
                    title: title(&format!("Stem{}", t % 3)), group_id: g.map(|x| group_id(u128::from(x))),
                },
                Self::SetTitle(b, t) => LibraryCommand::SetBookTitle { book_id: book_id(u128::from(b)), title: title(&format!("Stem{}", t % 3)) },
                Self::SetSubtitle(b, s) => LibraryCommand::SetBookMetadata {
                    book_id: book_id(u128::from(b)),
                    patch: BookMetadataFieldPatch::Subtitle(Some(BookSubtitle::parse(format!("Sub{s}")).unwrap())),
                },
                Self::MoveBook(b, g) => LibraryCommand::MoveBook { book_id: book_id(u128::from(b)), group_id: g.map(|x| group_id(u128::from(x))) },
                Self::ArchiveBook(b, archived) => LibraryCommand::ArchiveBook { book_id: book_id(u128::from(b)), archived },
                Self::DeleteBook(b) => LibraryCommand::DeleteBook { book_id: book_id(u128::from(b)) },
                Self::CreateGroup(g, n, p) => LibraryCommand::CreateGroup {
                    group_id: group_id(u128::from(g)), name: GroupName::parse(format!("Grp{}", n % 3)).unwrap(),
                    parent_id: p.map(|x| group_id(u128::from(x))),
                },
                Self::RenameGroup(g, n) => LibraryCommand::RenameGroup {
                    group_id: group_id(u128::from(g)), name: GroupName::parse(format!("Grp{}", n % 3)).unwrap(),
                },
                Self::ArchiveGroup(g, archived) => LibraryCommand::ArchiveGroup { group_id: group_id(u128::from(g)), archived },
                Self::MoveGroup(g, p) => LibraryCommand::MoveGroup {
                    group_id: group_id(u128::from(g)), parent_id: p.map(|x| group_id(u128::from(x))),
                },
                Self::DeleteGroup(g) => LibraryCommand::DeleteGroup { group_id: group_id(u128::from(g)) },
                Self::CreateTag(t, n, p) => LibraryCommand::CreateTag {
                    tag_id: tag_id(u128::from(t)), name: TagName::parse(format!("Tag{}", n % 3)).unwrap(),
                    parent_id: p.map(|x| tag_id(u128::from(x))),
                    color: TagColor::parse(color_hex(n).into()).unwrap(), value_rule: TagValueRule::FlagOnly,
                },
                Self::RenameTag(t, n) => LibraryCommand::RenameTag {
                    tag_id: tag_id(u128::from(t)), name: TagName::parse(format!("Tag{}", n % 3)).unwrap(),
                },
                Self::RecolorTag(t, c) => LibraryCommand::RecolorTag {
                    tag_id: tag_id(u128::from(t)), color: TagColor::parse(color_hex(c).into()).unwrap(),
                },
                Self::MoveTag(t, p) => LibraryCommand::MoveTag {
                    tag_id: tag_id(u128::from(t)), parent_id: p.map(|x| tag_id(u128::from(x))),
                },
                Self::DeleteTag(t) => LibraryCommand::DeleteTag { tag_id: tag_id(u128::from(t)) },
                Self::AttachTag(b, t) => LibraryCommand::AttachBookTag { book_id: book_id(u128::from(b)), tag_id: tag_id(u128::from(t)), value: None },
                Self::DetachTag(b, t) => LibraryCommand::DetachBookTag { book_id: book_id(u128::from(b)), tag_id: tag_id(u128::from(t)) },
                Self::AddBookmark(b, bm, lbl) => LibraryCommand::AddBookmark {
                    bookmark_id: bookmark_id(u128::from(bm)), book_id: book_id(u128::from(b)),
                    locator: BookmarkLocator::Epub {
                        resource_path: EpubResourcePath::parse(format!("ch{}.xhtml", (bm % 2) + 1)).unwrap(),
                        fragment: None,
                        target: EpubPointTarget::Cfi(EpubPointCfi::parse(format!("/6/{}", (bm + 1) * 2)).unwrap()),
                    },
                    progression: None,
                    label: Some(BookmarkLabel::parse(format!("BM{lbl}")).unwrap()),
                },
                Self::UpdateBookmarkLabel(b, bm, lbl) => LibraryCommand::UpdateBookmarkLabel {
                    book_id: book_id(u128::from(b)), bookmark_id: bookmark_id(u128::from(bm)),
                    label: Some(BookmarkLabel::parse(format!("BML{lbl}")).unwrap()),
                },
                Self::DeleteBookmark(b, bm) => LibraryCommand::DeleteBookmark {
                    book_id: book_id(u128::from(b)), bookmark_id: bookmark_id(u128::from(bm)),
                },
                Self::AddBookSpan(b, sp, c) => LibraryCommand::AddBookSpan {
                    span_id: span_id(u128::from(sp)), book_id: book_id(u128::from(b)),
                    locator: HighlightLocator::Epub {
                        resource_path: EpubResourcePath::parse(format!("ch{}.xhtml", (sp % 2) + 1)).unwrap(),
                        range_cfi: EpubRangeCfi::parse(format!("/6/{},/1:0,/1:4", (sp + 1) * 2)).unwrap(),
                    },
                    progression: None,
                    quote: SpanQuote::parse(format!("Quote{sp}")).unwrap(),
                    appearance: HighlightAppearance::Highlight { color: HighlightColor::parse(hl_color(c).into()).unwrap() },
                },
                Self::RestyleBookSpan(b, sp, c) => LibraryCommand::RestyleBookSpan {
                    book_id: book_id(u128::from(b)), span_id: span_id(u128::from(sp)),
                    appearance: HighlightAppearance::Highlight { color: HighlightColor::parse(hl_color(c).into()).unwrap() },
                },
                Self::DeleteBookSpan(b, sp) => LibraryCommand::DeleteBookSpan {
                    book_id: book_id(u128::from(b)), span_id: span_id(u128::from(sp)),
                },
            }
        }
    }

    fn arb_op() -> impl Strategy<Value = GenOp> {
        prop_oneof![
            (1u8..=4, 0u8..=2, proptest::option::of(1u8..=3)).prop_map(|(b, t, g)| GenOp::AddBook(b, t, g)),
            (1u8..=4, 0u8..=2).prop_map(|(b, t)| GenOp::SetTitle(b, t)),
            (1u8..=4, 0u8..=3).prop_map(|(b, s)| GenOp::SetSubtitle(b, s)),
            (1u8..=4, proptest::option::of(1u8..=3)).prop_map(|(b, g)| GenOp::MoveBook(b, g)),
            (1u8..=4, any::<bool>()).prop_map(|(b, a)| GenOp::ArchiveBook(b, a)),
            (1u8..=4).prop_map(GenOp::DeleteBook),
            (1u8..=3, 0u8..=2, proptest::option::of(1u8..=3)).prop_map(|(g, n, p)| GenOp::CreateGroup(g, n, p)),
            (1u8..=3, 0u8..=2).prop_map(|(g, n)| GenOp::RenameGroup(g, n)),
            (1u8..=3, any::<bool>()).prop_map(|(g, a)| GenOp::ArchiveGroup(g, a)),
            (1u8..=3, proptest::option::of(1u8..=3)).prop_map(|(g, p)| GenOp::MoveGroup(g, p)),
            (1u8..=3).prop_map(GenOp::DeleteGroup),
            (1u8..=3, 0u8..=2, proptest::option::of(1u8..=3)).prop_map(|(t, n, p)| GenOp::CreateTag(t, n, p)),
            (1u8..=3, 0u8..=2).prop_map(|(t, n)| GenOp::RenameTag(t, n)),
            (1u8..=3, 0u8..=2).prop_map(|(t, c)| GenOp::RecolorTag(t, c)),
            (1u8..=3, proptest::option::of(1u8..=3)).prop_map(|(t, p)| GenOp::MoveTag(t, p)),
            (1u8..=3).prop_map(GenOp::DeleteTag),
            (1u8..=4, 1u8..=3).prop_map(|(b, t)| GenOp::AttachTag(b, t)),
            (1u8..=4, 1u8..=3).prop_map(|(b, t)| GenOp::DetachTag(b, t)),
            (1u8..=4, 1u8..=2, 0u8..=2).prop_map(|(b, bm, l)| GenOp::AddBookmark(b, bm, l)),
            (1u8..=4, 1u8..=2, 0u8..=2).prop_map(|(b, bm, l)| GenOp::UpdateBookmarkLabel(b, bm, l)),
            (1u8..=4, 1u8..=2).prop_map(|(b, bm)| GenOp::DeleteBookmark(b, bm)),
            (1u8..=4, 1u8..=2, 0u8..=2).prop_map(|(b, sp, c)| GenOp::AddBookSpan(b, sp, c)),
            (1u8..=4, 1u8..=2, 0u8..=2).prop_map(|(b, sp, c)| GenOp::RestyleBookSpan(b, sp, c)),
            (1u8..=4, 1u8..=2).prop_map(|(b, sp)| GenOp::DeleteBookSpan(b, sp)),
        ]
    }

    #[derive(Debug, Clone)]
    enum InboundStep {
        Remote(GenOp),
        AckLocalIndex(u8),
    }

    fn arb_inbound_step() -> impl Strategy<Value = InboundStep> {
        prop_oneof![
            3 => arb_op().prop_map(InboundStep::Remote),
            1 => (0u8..=5).prop_map(InboundStep::AckLocalIndex),
        ]
    }

    fn full_footprint() -> Footprint {
        let mut slices = BTreeSet::from([StateSliceId::GroupTree, StateSliceId::TagTree]);
        for b in 1u128..=4 { slices.insert(StateSliceId::BookSlice(book_id(b))); }
        Footprint { slices }
    }

    fn snapshot_to_chunks((snap, hlcs, tombs): &KernelState) -> Vec<SnapshotChunkPayload> {
        let mut ts_vec = Vec::new();
        ts_vec.extend(tombs.books.iter().map(|(&book_id, &deleted_hlc)| Tombstone::Book { book_id, deleted_hlc }));
        ts_vec.extend(tombs.rich_groups.values().cloned().map(Tombstone::RichGroup));
        ts_vec.extend(tombs.tags.values().copied().map(Tombstone::Tag));
        ts_vec.extend(tombs.annotations.iter().map(|(&(book_id, annotation_id), &deleted_hlc)| Tombstone::Annotation { book_id, annotation_id, deleted_hlc }));
        vec![
            SnapshotChunkPayload::Groups(snap.groups.values().cloned().collect()),
            SnapshotChunkPayload::Tags(snap.tags.values().cloned().collect()),
            SnapshotChunkPayload::Books(snap.books.values().cloned().collect()),
            SnapshotChunkPayload::BookMetadata(snap.book_metadata.iter().map(|(&k, v)| (k, v.clone())).collect()),
            SnapshotChunkPayload::BookTags(snap.book_tags.values().cloned().collect()),
            SnapshotChunkPayload::Bookmarks(snap.bookmarks.values().cloned().collect()),
            SnapshotChunkPayload::BookSpans(snap.spans.values().cloned().collect()),
            SnapshotChunkPayload::AttrHlcs(hlcs.iter().map(|(&k, &v)| (k, v)).collect()),
            SnapshotChunkPayload::Tombstones(ts_vec),
        ]
    }

    fn adjudicate_server_delta(srv: &mut KernelState, cas: &LocalCasRegistry, next_seq: &mut u64, env: CommandEnvelope) -> Option<InboundServerDelta> {
        match apply_command(&srv.0, &srv.1, &srv.2, cas, &env) {
            AdjudicationOutcome::OrthogonalMerge(eff) | AdjudicationOutcome::SemanticReconciliation { effect: Some(eff), .. } => apply_eff(srv, &eff),
            AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => {}
            AdjudicationOutcome::HardRejection(_) => return None,
        }
        let server_seq = NonZeroServerSeq::try_new(*next_seq).unwrap();
        *next_seq += 1;
        Some(InboundServerDelta { server_seq, event_id: env.command_id, chain_hash: chain_b(server_seq.get() as u8), envelope: env })
    }

    fn sort_deps(mut deps: Vec<PersistedOutboxDep>) -> Vec<(CommandId, CommandId, u8)> {
        let mut out: Vec<_> = deps
            .drain(..)
            .map(|d| (d.parent_cmd_id, d.child_cmd_id, if matches!(d.dep_kind, DepKind::HardPrecondition) { 0 } else { 1 }))
            .collect();
        out.sort();
        out
    }

    async fn apply_delta_both(
        ws_scoped: &mut WorkspaceHandle, ws_full: &mut WorkspaceHandle, all_fp: &Footprint,
        cas: &LocalCasRegistry, cfg: &ValidatedRuntimeConfig, delta: &InboundServerDelta,
    ) {
        {
            let mut stx = ws_scoped.write_db_mut().begin_sync_write_tx().await.unwrap();
            execute_remote_delta_rebase(&mut stx, cas, cfg, delta).await.unwrap();
            stx.commit().await.unwrap();
        }
        // DB-FullReplay oracle: apply valid State ①/② delta to base_*, dequeue any confirmed local outbox echo,
        // advance base_max_hlc & hlc_watermark (Rule D-6(2)), and replay remaining outbox in strict dag.iter_topo() order.
        let mut stx = ws_full.write_db_mut().begin_sync_write_tx().await.unwrap();
        let mut base = stx.base_read().load_base_slice(all_fp, cfg).await.unwrap();
        let base_before = base.0.clone();
        match apply_command(&base.0, &base.1, &base.2, cas, &delta.envelope) {
            AdjudicationOutcome::OrthogonalMerge(eff) | AdjudicationOutcome::SemanticReconciliation { effect: Some(eff), .. } => {
                stx.base_write().apply_base_slice_mutation_four_phase(&base_before, &eff, cfg).await.unwrap();
                apply_eff(&mut base, &eff);
            }
            AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => {}
            AdjudicationOutcome::HardRejection(r) => panic!("authoritative ServerDelta cannot hit State ③: {r:?}"),
        }
        let prev_meta = stx.base_read().load_sync_meta().await.unwrap();
        let new_base_max_hlc = prev_meta.base_max_hlc.max(delta.envelope.hlc);
        stx.base_write().update_sync_meta(&BaseSyncMetaState {
            server_id: prev_meta.server_id,
            cursor: TimelineCursor::At { server_seq: delta.server_seq, event_id: delta.event_id, chain_hash: delta.chain_hash },
            base_max_hlc: new_base_max_hlc,
        }).await.unwrap();
        let mut sync_st = stx.work_write().load_sync_state().await.unwrap();
        sync_st.hlc_watermark = sync_st.hlc_watermark.max(new_base_max_hlc);
        stx.work_write().save_sync_state(&sync_st).await.unwrap();

        let all_rows = stx.work_write().load_all_outbox_rows().await.unwrap();
        let all_deps = stx.work_write().load_all_outbox_deps().await.unwrap();
        let acked_id = delta.envelope.command_id;
        let mut removed_ids: BTreeSet<CommandId> = BTreeSet::new();
        if all_rows.iter().any(|r| r.command_id == acked_id) {
            removed_ids.insert(acked_id);
        }
        let rows: Vec<_> = all_rows.into_iter().filter(|r| !removed_ids.contains(&r.command_id)).collect();
        let deps: Vec<_> = all_deps.into_iter().filter(|d| !removed_ids.contains(&d.parent_cmd_id) && !removed_ids.contains(&d.child_cmd_id)).collect();
        let dag = FlatCausalDag::from_persisted(
            rows.iter().map(|r| OutboxEntryMeta {
                command_id: r.command_id, local_seq: r.local_seq, status: r.status.clone(),
                ever_sent: r.ever_sent, hlc: r.hlc, occurred_at: r.envelope.occurred_at, envelope: r.envelope.clone(),
            }),
            deps.iter().map(|d| OutboxEdge { parent_cmd_id: d.parent_cmd_id, child_cmd_id: d.child_cmd_id, dep_kind: d.dep_kind }),
        );
        let (mut replayed, mut evicted, mut inbox_new) = (base, BTreeSet::new(), Vec::new());
        for meta in dag.iter_topo() {
            if evicted.contains(&meta.command_id) { continue; }
            match apply_command(&replayed.0, &replayed.1, &replayed.2, cas, &meta.envelope) {
                AdjudicationOutcome::OrthogonalMerge(eff) | AdjudicationOutcome::SemanticReconciliation { effect: Some(eff), .. } => apply_eff(&mut replayed, &eff),
                AdjudicationOutcome::SemanticReconciliation { effect: None, .. } => {}
                AdjudicationOutcome::HardRejection(reason) => {
                    for eid in dag.plan_hard_precondition_eviction(&[meta.command_id]).evicted_cmd_ids {
                        if evicted.insert(eid) && let Some(meta_e) = dag.get_by_cmd(eid) {
                            inbox_new.push(PersistedConflictInboxEntry {
                                command_id: eid, error_code: reason.catalog_code(),
                                envelope: meta_e.envelope.clone(), detected_at: delta.envelope.occurred_at,
                            });
                        }
                    }
                }
            }
        }
        let mut all_dropped = removed_ids;
        all_dropped.extend(evicted.iter().copied());
        if !all_dropped.is_empty() {
            let dropped_vec: Vec<_> = all_dropped.iter().copied().collect();
            stx.work_write().delete_outbox_rows_chunked(&dropped_vec, cfg).await.unwrap();
            for row in &rows {
                if !all_dropped.contains(&row.command_id) {
                    let filtered: Vec<_> = deps
                        .iter()
                        .copied()
                        .filter(|d| d.child_cmd_id == row.command_id && !all_dropped.contains(&d.parent_cmd_id))
                        .collect();
                    stx.work_write().replace_outbox_deps(row.command_id, &filtered).await.unwrap();
                }
            }
        }
        if !inbox_new.is_empty() {
            stx.work_write().upsert_conflict_inbox_entries(&inbox_new).await.unwrap();
        }
        let chunks = snapshot_to_chunks(&replayed);
        stx.work_write().clear_and_reset_work_from_snapshot_chunked(&chunks, cfg).await.unwrap();
        stx.commit().await.unwrap();
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn prop_scoped_rebase_paths_1_2_3_match_full_base_replay_field_for_field(
            local_ops in proptest::collection::vec(arb_op(), 1..=6),
            inbound_steps in proptest::collection::vec(arb_inbound_step(), 1..=7),
        ) {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let (dir_scoped, dir_full) = (tempdir().unwrap(), tempdir().unwrap());
                let (dcfg, cfg, cas) = (driver_cfg(), default_client_runtime_config().unwrap(), LocalCasRegistry::new());
                for b in 1u8..=4 { register_mem_cas(&cas, b); }
                let mut ws_scoped = WorkspaceHandle::open_local(dir_scoped.path(), &dcfg).await.unwrap();
                let mut ws_full = WorkspaceHandle::open_local(dir_full.path(), &dcfg).await.unwrap();
                let (all_fp, mut srv, mut next_seq) = (full_footprint(), KernelState::default(), 1u64);

                // 1) Authoritative seed (base group/tag/book) boosts real State ①/② collision density.
                for (i, op) in [
                    GenOp::CreateGroup(1, 0, None),
                    GenOp::CreateTag(1, 0, None),
                    GenOp::AddBook(1, 0, Some(1)),
                ].into_iter().enumerate() {
                    let env = CommandEnvelope {
                        command_id: cmd_id(1 + i as u128), precondition_cmd_ids: vec![],
                        occurred_at: ts(500 + i as i64 * 10), hlc: hlc(500 + i as u64 * 10, 0, 2), command: op.into_command(),
                    };
                    let delta = adjudicate_server_delta(&mut srv, &cas, &mut next_seq, env).unwrap();
                    apply_delta_both(&mut ws_scoped, &mut ws_full, &all_fp, &cas, &cfg, &delta).await;
                }
                // 2) Enqueue identical valid local outbox commands on BOTH DBs via Write Path A.
                for (i, op) in local_ops.iter().enumerate() {
                    let (cid, cmd) = (cmd_id(100 + i as u128), op.clone().into_command());
                    let clk = LocalWriteClockInput { local_device_id: dev_id(1), local_now_ms: ts(1_000 + i as i64 * 10) };
                    let mut tx_s = ws_scoped.write_db_mut().begin_local_write_tx().await.unwrap();
                    let ok_s = submit_local_command(&mut tx_s, &cas, &cfg, clk, cid, cmd.clone()).await.is_ok();
                    if ok_s { tx_s.commit().await.unwrap(); } else { tx_s.rollback().await.unwrap(); }
                    let mut tx_f = ws_full.write_db_mut().begin_local_write_tx().await.unwrap();
                    let ok_f = submit_local_command(&mut tx_f, &cas, &cfg, clk, cid, cmd).await.is_ok();
                    assert_eq!(ok_s, ok_f);
                    if ok_f { tx_f.commit().await.unwrap(); } else { tx_f.rollback().await.unwrap(); }
                }
                // 3) Interleave remote ops AND live pending_outbox confirmation acks (head, non-head, and reconciled acks).
                for (i, step) in inbound_steps.iter().enumerate() {
                    let candidate = match step {
                        InboundStep::Remote(op) => Some(CommandEnvelope {
                            command_id: cmd_id(500 + i as u128), precondition_cmd_ids: vec![],
                            occurred_at: ts(2_000 + i as i64 * 10), hlc: hlc(2_000 + i as u64 * 10, 0, 2),
                            command: op.clone().into_command(),
                        }),
                        InboundStep::AckLocalIndex(idx) => {
                            let mut tx_peek = ws_scoped.write_db_mut().begin_local_write_tx().await.unwrap();
                            let live_rows = tx_peek.work_write().load_all_outbox_rows().await.unwrap();
                            tx_peek.rollback().await.unwrap();
                            if live_rows.is_empty() {
                                None
                            } else {
                                Some(live_rows[usize::from(*idx) % live_rows.len()].envelope.clone())
                            }
                        }
                    };
                    if let Some(env) = candidate && let Some(delta) = adjudicate_server_delta(&mut srv, &cas, &mut next_seq, env) {
                        apply_delta_both(&mut ws_scoped, &mut ws_full, &all_fp, &cas, &cfg, &delta).await;
                    }
                }

                // 4) CORE EQUIVALENCE ORACLE: all projections, base/work full slices (incl. attr_hlc & tombstones),
                //    base_sync_meta, outbox_rows, outbox_deps, conflict_inbox, and hlc_watermark MUST match identically!
                assert_eq!(query_bookshelf_cards(ws_scoped.read_pool()).await.unwrap(), query_bookshelf_cards(ws_full.read_pool()).await.unwrap());
                assert_eq!(query_archived_books(ws_scoped.read_pool()).await.unwrap(), query_archived_books(ws_full.read_pool()).await.unwrap());
                assert_eq!(query_group_tree(ws_scoped.read_pool()).await.unwrap(), query_group_tree(ws_full.read_pool()).await.unwrap());
                assert_eq!(query_tag_tree(ws_scoped.read_pool()).await.unwrap(), query_tag_tree(ws_full.read_pool()).await.unwrap());
                assert_eq!(query_book_tag_index(ws_scoped.read_pool()).await.unwrap(), query_book_tag_index(ws_full.read_pool()).await.unwrap());
                let mut inbox_s: Vec<_> = query_conflict_inbox(ws_scoped.read_pool()).await.unwrap().into_iter().map(|e| (e.command_id, e.error_code)).collect();
                let mut inbox_f: Vec<_> = query_conflict_inbox(ws_full.read_pool()).await.unwrap().into_iter().map(|e| (e.command_id, e.error_code)).collect();
                inbox_s.sort_by_key(|(id, _)| *id);
                inbox_f.sort_by_key(|(id, _)| *id);
                assert_eq!(inbox_s, inbox_f, "conflict_inbox (command_id, error_code) MUST match");
                for b in 1u128..=4 {
                    assert_eq!(query_book_detail(ws_scoped.read_pool(), book_id(b)).await.unwrap(), query_book_detail(ws_full.read_pool(), book_id(b)).await.unwrap());
                    assert_eq!(query_book_bookmarks(ws_scoped.read_pool(), book_id(b)).await.unwrap(), query_book_bookmarks(ws_full.read_pool(), book_id(b)).await.unwrap());
                    assert_eq!(query_book_spans(ws_scoped.read_pool(), book_id(b)).await.unwrap(), query_book_spans(ws_full.read_pool(), book_id(b)).await.unwrap());
                }

                let mut tx_s = ws_scoped.write_db_mut().begin_local_write_tx().await.unwrap();
                let mut tx_f = ws_full.write_db_mut().begin_local_write_tx().await.unwrap();
                assert_eq!(tx_s.base_read().load_sync_meta().await.unwrap(), tx_f.base_read().load_sync_meta().await.unwrap());
                assert_eq!(tx_s.base_read().load_base_slice(&all_fp, &cfg).await.unwrap(), tx_f.base_read().load_base_slice(&all_fp, &cfg).await.unwrap(), "base_* slice + attr_hlc + tombstones MUST match");
                assert_eq!(tx_s.work_write().load_work_slice(&all_fp, &cfg).await.unwrap(), tx_f.work_write().load_work_slice(&all_fp, &cfg).await.unwrap(), "work_* slice + attr_hlc + tombstones MUST match");
                let rem_s: Vec<_> = tx_s.work_write().load_all_outbox_rows().await.unwrap().into_iter().map(|r| r.command_id).collect();
                let rem_f: Vec<_> = tx_f.work_write().load_all_outbox_rows().await.unwrap().into_iter().map(|r| r.command_id).collect();
                assert_eq!(rem_s, rem_f, "remaining pending_outbox sequence MUST match full-replay oracle");
                assert_eq!(
                    sort_deps(tx_s.work_write().load_all_outbox_deps().await.unwrap()),
                    sort_deps(tx_f.work_write().load_all_outbox_deps().await.unwrap()),
                    "outbox_deps MUST match full-replay oracle"
                );
                assert_eq!(
                    tx_s.work_write().load_sync_state().await.unwrap().hlc_watermark,
                    tx_f.work_write().load_sync_state().await.unwrap().hlc_watermark,
                    "Rule D-6(2): hlc_watermark MUST match full-replay oracle"
                );
            });
        }
    }
}
