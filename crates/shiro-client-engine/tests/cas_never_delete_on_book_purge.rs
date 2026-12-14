#![cfg(test)]

mod common;

use std::io::{Cursor, Read};
use common::{book_id, clock_in, cmd_id, default_cfg, driver_cfg, title};
use shiro_client_engine::{
    BookEvictionReason, LocalCasStore, WorkspaceHandle, dag::submit_local_command,
    db::{query_archived_books, query_bookshelf_cards},
};
use shiro_domain::{BookType, FileSize, PageCount};
use shiro_protocol::{LibraryCommand, OutboxStatus};
use shiro_sync_kernel::CasLookup;
use tempfile::TempDir;

#[tokio::test]
async fn rule_g4_archive_then_delete_book_and_cold_reopen_never_physically_delete_cas_container() {
    let tmp = TempDir::new().unwrap();
    let (cas_root, staging, covers) = (tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers"));
    let cas = LocalCasStore::open_or_create(cas_root.clone(), staging.clone(), covers.clone()).unwrap();
    let mut ws = WorkspaceHandle::open_local(&tmp.path().join("workspaces"), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();

    // Step 1 (Rule G-4(1)): 4-step fsync promote + in-memory LocalCasRegistry witness BEFORE SQLite write.
    let raw_payload = b"PK\x03\x04shiro-client-immutable-book-payload-for-rule-g4";
    let payload_size = FileSize::try_new(raw_payload.len() as u64).unwrap();
    let token = cas.import_payload_fsync(BookType::Epub, payload_size, &mut Cursor::new(raw_payload)).unwrap();
    let formal_path = cas.container_path(token.content_hash());
    assert!(formal_path.exists());
    assert_eq!(cas.registry().lookup(token.content_hash()), Some((BookType::Epub, payload_size)));

    // Step 2: Commit AddBook referencing promoted CAS hash via official local write facade.
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let out = submit_local_command(
            &mut tx, cas.registry(), &cfg, clock_in(1, 10_000), cmd_id(1),
            LibraryCommand::AddBook {
                book_id: book_id(1), file_hash: token.content_hash(), book_type: BookType::Epub,
                file_size: payload_size, page_count: PageCount::new(12), title: title("Immutable CAS Book"), group_id: None,
            },
        ).await.unwrap();
        assert_eq!(out.committed_envelopes.len(), 1);
        for mut row in tx.work_write().load_all_outbox_rows().await.unwrap() {
            row.ever_sent = true;
            row.status = OutboxStatus::Queued { ever_sent: true };
            tx.work_write().upsert_outbox_row(&row).await.unwrap();
        }
        tx.commit().await.unwrap();
    }
    assert_eq!(query_bookshelf_cards(ws.read_pool()).await.unwrap().len(), 1);
    assert!(query_archived_books(ws.read_pool()).await.unwrap().is_empty());

    // Step 3a (Rule G-4(3) + Rule G-9): ArchiveBook hides from bookshelf, emits EffectivelyArchived,
    // and NEVER physically deletes the promoted .book container or evicts LocalCasRegistry!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let arch_out = submit_local_command(
            &mut tx, cas.registry(), &cfg, clock_in(1, 10_500), cmd_id(2),
            LibraryCommand::ArchiveBook { book_id: book_id(1), archived: true },
        ).await.unwrap();
        assert_eq!(arch_out.committed_envelopes.len(), 1);
        let arch_notice = arch_out.eviction_notice.expect("ArchiveBook must emit BookEvictionNotice");
        assert!(arch_notice.book_ids.iter().any(|&b| b == book_id(1)));
        assert_eq!(arch_notice.reason, BookEvictionReason::EffectivelyArchived);
        for mut row in tx.work_write().load_all_outbox_rows().await.unwrap() {
            row.ever_sent = true;
            row.status = OutboxStatus::Queued { ever_sent: true };
            tx.work_write().upsert_outbox_row(&row).await.unwrap();
        }
        tx.commit().await.unwrap();
    }
    assert!(query_bookshelf_cards(ws.read_pool()).await.unwrap().is_empty());
    let archived = query_archived_books(ws.read_pool()).await.unwrap();
    assert_eq!((archived.len(), archived[0].id, archived[0].effective_archived), (1, book_id(1), true));
    assert!(formal_path.exists());
    assert_eq!(cas.registry().lookup(token.content_hash()), Some((BookType::Epub, payload_size)));

    // Step 3b (Rule G-4(3)): DeleteBook emits Deleted and STILL never physically deletes .book!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let del_out = submit_local_command(
            &mut tx, cas.registry(), &cfg, clock_in(1, 11_000), cmd_id(3),
            LibraryCommand::DeleteBook { book_id: book_id(1) },
        ).await.unwrap();
        assert_eq!(del_out.committed_envelopes.len(), 1);
        let del_notice = del_out.eviction_notice.expect("DeleteBook must emit BookEvictionNotice");
        assert!(del_notice.book_ids.iter().any(|&b| b == book_id(1)));
        assert_eq!(del_notice.reason, BookEvictionReason::Deleted);
        tx.commit().await.unwrap();
    }
    assert!(query_bookshelf_cards(ws.read_pool()).await.unwrap().is_empty());
    assert!(query_archived_books(ws.read_pool()).await.unwrap().is_empty());

    // Physical .book file remains intact on disk, and cold LocalCasStore lazily verifies + reads it!
    assert!(formal_path.exists());
    assert_eq!(cas.registry().lookup(token.content_hash()), Some((BookType::Epub, payload_size)));
    let cold_cas = LocalCasStore::open_or_create(cas_root, staging, covers).unwrap();
    assert!(cold_cas.registry().is_empty());
    let (hdr, mut reader) = cold_cas.open_payload_reader_lazy(token.content_hash()).unwrap();
    assert_eq!(hdr.content_hash(), token.content_hash());
    assert_eq!(cold_cas.registry().lookup(token.content_hash()), Some((BookType::Epub, payload_size)));
    let mut roundtrip = Vec::new();
    reader.read_to_end(&mut roundtrip).unwrap();
    assert_eq!(roundtrip, raw_payload);

    assert_eq!(ws.close_and_checkpoint().await.unwrap().busy, 0);
}

#[tokio::test]
async fn rule_g4_unsent_add_book_then_delete_book_compaction_retains_cas_container() {
    let tmp = TempDir::new().unwrap();
    let (cas_root, staging, covers) = (tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers"));
    let cas = LocalCasStore::open_or_create(cas_root.clone(), staging.clone(), covers.clone()).unwrap();
    let mut ws = WorkspaceHandle::open_local(&tmp.path().join("workspaces"), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();

    let raw_pdf = b"%PDF-1.4\nunsent-add-then-delete-immutable-cas-payload\n%%EOF";
    let payload_size = FileSize::try_new(raw_pdf.len() as u64).unwrap();
    let token = cas.import_payload_fsync(BookType::Pdf, payload_size, &mut Cursor::new(raw_pdf)).unwrap();
    let formal_path = cas.container_path(token.content_hash());

    // Unsent AddBook (ever_sent = false) followed immediately by DeleteBook triggers Rule D-3(1)
    // zero-net-effect compaction, removing both DB row and outbox entry while keeping .book intact!
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let add_out = submit_local_command(
            &mut tx, cas.registry(), &cfg, clock_in(1, 20_000), cmd_id(10),
            LibraryCommand::AddBook {
                book_id: book_id(2), file_hash: token.content_hash(), book_type: BookType::Pdf,
                file_size: payload_size, page_count: PageCount::new(4), title: title("Ephemeral PDF"), group_id: None,
            },
        ).await.unwrap();
        assert_eq!(add_out.committed_envelopes.len(), 1);
        tx.commit().await.unwrap();
    }
    assert_eq!(query_bookshelf_cards(ws.read_pool()).await.unwrap().len(), 1);

    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let del_out = submit_local_command(
            &mut tx, cas.registry(), &cfg, clock_in(1, 20_500), cmd_id(11),
            LibraryCommand::DeleteBook { book_id: book_id(2) },
        ).await.unwrap();
        assert!(del_out.committed_envelopes.is_empty(), "Rule D-3(1): unsent AddBook + DeleteBook annihilates");
        assert!(del_out.compacted_cmd_ids.contains(&cmd_id(10)));
        let notice = del_out.eviction_notice.expect("compacted DeleteBook must emit UnsentCompacted eviction");
        assert!(notice.book_ids.iter().any(|&b| b == book_id(2)));
        assert_eq!(notice.reason, BookEvictionReason::UnsentCompacted);
        assert!(tx.work_write().load_all_outbox_rows().await.unwrap().is_empty());
        tx.commit().await.unwrap();
    }

    assert!(query_bookshelf_cards(ws.read_pool()).await.unwrap().is_empty());
    assert!(formal_path.exists(), "Rule G-4(3): compacted unsent DeleteBook must NEVER delete .book file");
    assert_eq!(cas.registry().lookup(token.content_hash()), Some((BookType::Pdf, payload_size)));
    let cold_cas = LocalCasStore::open_or_create(cas_root, staging, covers).unwrap();
    let (hdr, mut reader) = cold_cas.open_payload_reader_lazy(token.content_hash()).unwrap();
    assert_eq!(hdr.book_type(), BookType::Pdf);
    let mut read_back = Vec::new();
    reader.read_to_end(&mut read_back).unwrap();
    assert_eq!(read_back, raw_pdf);
    assert_eq!(ws.close_and_checkpoint().await.unwrap().busy, 0);
}
