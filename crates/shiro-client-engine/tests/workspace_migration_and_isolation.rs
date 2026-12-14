#![cfg(test)]
mod common;

use std::num::NonZeroUsize;
use common::{
    book_id, clock_in, cmd_id, default_cfg, driver_cfg, hlc, server_id, tel_header, title, ts,
    user_id,
};
use shiro_client_engine::{
    LocalCasStore, WorkspaceHandle, WorkspaceState,
    dag::submit_local_command,
    db::query_bookshelf_cards,
    workspace::{open_book_instant_resume, record_local_telemetry_event},
};
use shiro_domain::{BookProgression, BookType, FileSize, NavigationLocator, PageCount, PdfDestination};
use shiro_protocol::{
    LibraryCommand, LocalSeq, ProtocolError, ReaderRenderMode, TelemetryPayload,
    TelemetryStreamKind,
};
use shiro_sync_kernel::{
    DomainSliceSnapshot, HlcDelta, StateTransitionEffect, Tombstone, TombstoneDelta,
};
use tempfile::tempdir;

fn progress_sample(page: u32, prog: f64) -> TelemetryPayload {
    TelemetryPayload::ProgressSample {
        locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } },
        chapter_index: Some(page),
        progression: BookProgression::try_new(prog).unwrap(),
        visible_start_offset: None,
        visible_end_offset: None,
        render_mode: ReaderRenderMode::FixedPage,
        is_closing_flush: false,
    }
}

#[tokio::test]
async fn local_workspace_upgrades_to_bound_preserving_library_and_unbound_offline_telemetry() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().join("workspaces");
    let cas_store = LocalCasStore::open_or_create(
        dir.path().join("cas"), dir.path().join("staging"), dir.path().join("covers"),
    ).unwrap();
    let mut raw: &[u8] = b"workspace-upgrade-book-payload";
    let token = cas_store
        .import_payload_fsync(BookType::Epub, FileSize::try_new(raw.len() as u64).unwrap(), &mut raw)
        .unwrap();

    let cfg = default_cfg();
    let dcfg = driver_cfg();
    let b1 = book_id(1);
    let srv_a = server_id(1);
    let user_1 = user_id(1);

    // 1) Start in UnboundLocal (`workspaces/local/`), verify exact physical paths on disk, add book & unbound telemetry.
    let mut local_ws = WorkspaceHandle::open_local(&ws_root, &dcfg).await.unwrap();
    assert!(matches!(local_ws.state(), WorkspaceState::UnboundLocal { .. }));
    assert_eq!(local_ws.state().bound_identity(), None);
    let expected_local_dir = ws_root.join("local");
    assert_eq!(local_ws.state().root_dir(), expected_local_dir.as_path());
    assert_eq!(local_ws.state().relational_db_path(), expected_local_dir.join("client.db"));
    assert_eq!(local_ws.state().telemetry_lsm_dir(), expected_local_dir.join("telemetry"));
    assert!(local_ws.state().relational_db_path().is_file(), "workspaces/local/client.db must exist on disk");
    assert!(local_ws.state().telemetry_lsm_dir().is_dir(), "workspaces/local/telemetry/ must exist on disk");
    {
        let (state, write_db, _read_pool, lsm) = local_ws.split_handles_mut();
        let mut tx = write_db.begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 1_000), cmd_id(1),
            LibraryCommand::AddBook {
                book_id: b1, file_hash: token.content_hash(), book_type: token.book_type(),
                file_size: token.payload_size(), page_count: PageCount::new(42),
                title: title("OfflineBook"), group_id: None,
            }).await.unwrap();
        tx.commit().await.unwrap();

        let rec = record_local_telemetry_event(lsm, state, tel_header(1, b1, 1_200, 100), progress_sample(4, 0.25)).unwrap();
        assert_eq!(rec.recorded_user_id, None, "Local Workspace must NEVER fabricate nil UserId");
        let resume = open_book_instant_resume(lsm, b1).unwrap().unwrap();
        assert_eq!(resume.updated_at, ts(1_200));
    }

    // 2) Upgrade Local -> BoundRemote(srv_a, user_1): drains barrier, WAL checkpoints (busy==0), migrates dir in place.
    let mut bound_ws = local_ws
        .upgrade_local_to_bound(&ws_root, srv_a, user_1, &dcfg)
        .await
        .unwrap();
    let expected_bound_dir = ws_root.join(format!("{}_{}", srv_a.as_uuid(), user_1.as_uuid()));
    assert_eq!(bound_ws.state().bound_identity(), Some((srv_a, user_1)));
    assert_eq!(bound_ws.state().root_dir(), expected_bound_dir.as_path());
    assert_eq!(bound_ws.state().relational_db_path(), expected_bound_dir.join("client.db"));
    assert_eq!(bound_ws.state().telemetry_lsm_dir(), expected_bound_dir.join("telemetry"));
    assert!(bound_ws.state().relational_db_path().is_file(), "bound client.db must exist on disk");
    assert!(bound_ws.state().telemetry_lsm_dir().is_dir(), "bound telemetry/ must exist on disk");
    assert!(
        !expected_local_dir.join("client.db").exists(),
        "in-place migration MUST move workspaces/local/client.db with no stale copy left behind"
    );

    // Preserved books & unbound historical telemetry now bind cleanly to user_1.
    let cards = query_bookshelf_cards(bound_ws.read_pool()).await.unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].title, "OfflineBook");

    let pending = bound_ws
        .lsm_store()
        .read_pending_upload_batch(NonZeroUsize::new(16).unwrap())
        .unwrap();
    assert_eq!(pending.len(), 1);
    let wire = pending[0].clone().into_wire_record(user_1).unwrap();
    assert_eq!(wire.header.user_id, user_1);

    // 3) Insert a second book then DeleteBook + persist a book tombstone: plan_full_library_clone_repush
    //    must count ONLY live work_* books (book_count == 1) and fill every WorkspaceClonePlan field!
    {
        let mut tx = bound_ws.write_db_mut().begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 1_500), cmd_id(2),
            LibraryCommand::AddBook {
                book_id: book_id(2), file_hash: token.content_hash(), book_type: token.book_type(),
                file_size: token.payload_size(), page_count: PageCount::new(10),
                title: title("DeletedBook"), group_id: None,
            }).await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 1_600), cmd_id(3),
            LibraryCommand::DeleteBook { book_id: book_id(2) }).await.unwrap();
        let tomb_eff = StateTransitionEffect {
            slice_delta: None,
            hlc_delta: HlcDelta::default(),
            tombstone_delta: TombstoneDelta {
                upserted: vec![Tombstone::Book { book_id: book_id(3), deleted_hlc: hlc(1_700, 0, 1) }],
                removed_rich_groups: vec![],
            },
        };
        tx.work_write().apply_work_slice_mutation_four_phase(&DomainSliceSnapshot::default(), &tomb_eff, &cfg).await.unwrap();
        tx.commit().await.unwrap();
    }
    let clone_plan = bound_ws
        .plan_full_library_clone_repush(server_id(99), user_id(99))
        .await
        .unwrap();
    assert_eq!(clone_plan.book_count, 1, "clone plan must count ONLY live work_* books, excluding deleted/tombstoned rows");
    assert_eq!(clone_plan.source_root, bound_ws.state().root_dir());
    assert_eq!(clone_plan.target_server_id, server_id(99));
    assert_eq!(clone_plan.target_user_id, user_id(99));

    let report = bound_ws.close_and_checkpoint().await.unwrap();
    assert_eq!(report.busy, 0);

    // 4) Re-upgrading an already BoundRemote WorkspaceHandle MUST be hard-rejected with Err!
    let bound_again = WorkspaceHandle::open_bound(&ws_root, srv_a, user_1, &dcfg).await.unwrap();
    assert!(
        bound_again.upgrade_local_to_bound(&ws_root, server_id(2), user_id(2), &dcfg).await.is_err(),
        "already-bound workspace MUST reject duplicate upgrade_local_to_bound"
    );
}

#[tokio::test]
async fn switching_account_or_server_enforces_physical_isolation_drain_and_cross_tenant_rejection() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().join("workspaces");
    let cas_store = LocalCasStore::open_or_create(
        dir.path().join("cas"), dir.path().join("staging"), dir.path().join("covers"),
    ).unwrap();
    let mut raw: &[u8] = b"shared-immutable-cas-payload";
    let token = cas_store
        .import_payload_fsync(BookType::Epub, FileSize::try_new(raw.len() as u64).unwrap(), &mut raw)
        .unwrap();

    let cfg = default_cfg();
    let dcfg = driver_cfg();
    let (srv_a, srv_b) = (server_id(10), server_id(20));
    let (user_1, user_2) = (user_id(10), user_id(20));
    let b1 = book_id(10);

    // 1) Populate BoundRemote(srv_a, user_1), then drain + checkpoint (busy == 0).
    let mut ws_a1 = WorkspaceHandle::open_bound(&ws_root, srv_a, user_1, &dcfg).await.unwrap();
    let root_a1 = ws_a1.state().root_dir().to_path_buf();
    let bound_rec = {
        let (state, write_db, _read_pool, lsm) = ws_a1.split_handles_mut();
        let mut tx = write_db.begin_local_write_tx().await.unwrap();
        submit_local_command(&mut tx, cas_store.registry(), &cfg, clock_in(1, 5_000), cmd_id(10),
            LibraryCommand::AddBook {
                book_id: b1, file_hash: token.content_hash(), book_type: token.book_type(),
                file_size: token.payload_size(), page_count: PageCount::new(15),
                title: title("Tenant1Secret"), group_id: None,
            }).await.unwrap();
        tx.commit().await.unwrap();
        let rec = record_local_telemetry_event(
            lsm, state, tel_header(10, b1, 5_500, 500), progress_sample(7, 0.45),
        ).unwrap();
        lsm.advance_upload_cursors(&[(TelemetryStreamKind::Progress, rec.local_seq)]).unwrap();
        rec
    };
    let cursor_a1 = bound_rec.local_seq;
    assert_eq!(bound_rec.recorded_user_id, Some(user_1));
    assert!(matches!(
        bound_rec.into_wire_record(user_2),
        Err(ProtocolError::TelemetryUserMismatch { recorded, bound }) if recorded == user_1 && bound == user_2
    ));
    let ckpt = ws_a1.close_and_checkpoint().await.unwrap();
    assert_eq!(ckpt.busy, 0);

    // 2) Mount (srv_a, user_2) and (srv_b, user_1): physically distinct dirs, zero cross-tenant leakage, shared CAS intact.
    let ws_a2 = WorkspaceHandle::open_bound(&ws_root, srv_a, user_2, &dcfg).await.unwrap();
    assert_ne!(ws_a2.state().root_dir(), root_a1.as_path());
    assert!(query_bookshelf_cards(ws_a2.read_pool()).await.unwrap().is_empty());
    assert!(open_book_instant_resume(ws_a2.lsm_store(), b1).unwrap().is_none());
    assert_eq!(ws_a2.lsm_store().get_upload_cursor(TelemetryStreamKind::Progress).unwrap(), LocalSeq::ZERO);
    assert_eq!(ws_a2.close_and_checkpoint().await.unwrap().busy, 0);

    let ws_b1 = WorkspaceHandle::open_bound(&ws_root, srv_b, user_1, &dcfg).await.unwrap();
    assert_ne!(ws_b1.state().root_dir(), root_a1.as_path());
    assert!(query_bookshelf_cards(ws_b1.read_pool()).await.unwrap().is_empty());
    assert!(cas_store.container_path(token.content_hash()).exists(), "LocalCasStore shared across workspaces");
    assert_eq!(ws_b1.close_and_checkpoint().await.unwrap().busy, 0);

    // 3) Round-trip switch BACK to original (srv_a, user_1): persisted library, local resume & telemetry cursor MUST remain 100% intact!
    let ws_a1_back = WorkspaceHandle::open_bound(&ws_root, srv_a, user_1, &dcfg).await.unwrap();
    assert_eq!(ws_a1_back.state().root_dir(), root_a1.as_path());
    let cards_back = query_bookshelf_cards(ws_a1_back.read_pool()).await.unwrap();
    assert_eq!(cards_back.len(), 1);
    assert_eq!(cards_back[0].title, "Tenant1Secret");
    assert_eq!(open_book_instant_resume(ws_a1_back.lsm_store(), b1).unwrap().unwrap().updated_at, ts(5_500));
    assert_eq!(ws_a1_back.lsm_store().get_upload_cursor(TelemetryStreamKind::Progress).unwrap(), cursor_a1);
    assert_eq!(ws_a1_back.close_and_checkpoint().await.unwrap().busy, 0);
}
