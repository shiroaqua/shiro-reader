#![cfg(test)]
mod common;

use common::{
    add_book_cmd, author, bm_label, book_id, bookmark_id, clock_in, cmd_id, default_cfg,
    driver_cfg, epub_bm_loc, epub_hl_loc, fsize, gname, group_id, hash_b, pdf_bm_loc, quote,
    register_in_memory_cas, span_id, subtitle, tag_id, tcolor, title, tname, ts,
    yellow_appearance,
};
use shiro_client_engine::{
    LocalCasRegistry, WorkspaceHandle,
    dag::submit_local_command,
    db::{
        query_archived_books, query_book_bookmarks, query_book_detail, query_book_spans,
        query_book_tag_index, query_bookshelf_cards, query_group_tree, query_tag_tree,
    },
};
use shiro_domain::{
    ArchiveState, BookDescription, BookIdentifier, BookLanguage, BookProgression,
    BookPublishedDate, BookPublisher, BookType, EpubResourcePath, HighlightLocator, NormalizedRect,
    PageCount, PdfPageRects, PdfSelectionTarget, SectionKey, TagValueRule,
};
use shiro_protocol::{BookMetadataFieldPatch, LibraryCommand};
use tempfile::tempdir;

#[tokio::test]
async fn single_read_tx_prevents_snapshot_tearing_across_concurrent_multi_table_writes() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();
    let cas = LocalCasRegistry::new();
    register_in_memory_cas(&cas, BookType::Epub, hash_b(1), 1024);
    register_in_memory_cas(&cas, BookType::Epub, hash_b(2), 1024);
    register_in_memory_cas(&cas, BookType::Epub, hash_b(3), 1024);
    let (g1, g2, g_empty) = (group_id(1), group_id(2), group_id(3));
    let (b1, b2, b3) = (book_id(1), book_id(2), book_id(3));
    let (t1, t_empty) = (tag_id(1), tag_id(2));

    // 1) Seed T0: g1(1 direct book b1), g_empty(0 direct books), t1(bound to b1), t_empty(0 bindings).
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 1_000);
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(1), LibraryCommand::CreateGroup {
            group_id: g1, name: gname("ActiveShelf"), parent_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(2), LibraryCommand::CreateGroup {
            group_id: g_empty, name: gname("EmptyShelf"), parent_id: Some(g1),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(3), add_book_cmd(1, 1, "Dune", Some(g1))).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(4), LibraryCommand::SetBookMetadata {
            book_id: b1, patch: BookMetadataFieldPatch::Subtitle(Some(subtitle("Arrakis"))),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(5), LibraryCommand::SetBookMetadata {
            book_id: b1, patch: BookMetadataFieldPatch::Authors(vec![author("Frank Herbert")]),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(6), LibraryCommand::CreateTag {
            tag_id: t1, name: tname("SciFi"), parent_id: None, color: tcolor("#1188CC"), value_rule: TagValueRule::FlagOnly,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(7), LibraryCommand::CreateTag {
            tag_id: t_empty, name: tname("Unused"), parent_id: None, color: tcolor("#888888"), value_rule: TagValueRule::FlagOnly,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(8), LibraryCommand::AttachBookTag {
            book_id: b1, tag_id: t1, value: None,
        }).await.unwrap();
        tx.commit().await.unwrap();
    }

    // 2) Open first concurrent read_only(true) tx (`rtx1`) and anchor its WAL read-mark at T0.
    let (_state, write_db, read_pool, _lsm) = ws.split_handles_mut();
    let mut read_handle1 = read_pool.checkout();
    let mut rtx1 = read_handle1.begin_read_tx().await.unwrap();

    let cards_t0 = rtx1.select_bookshelf_cards(false).await.unwrap();
    let groups_t0 = rtx1.select_group_tree().await.unwrap();
    let tags_t0 = rtx1.select_tag_tree().await.unwrap();
    let bindings_t0 = rtx1.select_book_tag_index().await.unwrap();
    assert_eq!(cards_t0.len(), 1);
    assert_eq!(cards_t0[0].title, "Dune");
    assert!(!cards_t0[0].effective_archived);
    assert_eq!(groups_t0.iter().find(|g| g.id == g1).unwrap().direct_book_count, 1);
    assert_eq!(groups_t0.iter().find(|g| g.id == g_empty).unwrap().direct_book_count, 0);
    assert_eq!(tags_t0.iter().find(|t| t.id == t1).unwrap().bound_book_count, 1);
    assert_eq!(tags_t0.iter().find(|t| t.id == t_empty).unwrap().bound_book_count, 0);
    assert_eq!(bindings_t0.len(), 1);

    // 3) Commit T1 WHILE `rtx1` stays open: add g2, b2 in g2, rename b1, archive g1, bind t1 to b2.
    {
        let mut wtx = write_db.begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 2_000);
        submit_local_command(&mut wtx, &cas, &cfg, clk, cmd_id(9), LibraryCommand::CreateGroup {
            group_id: g2, name: gname("FreshShelf"), parent_id: None,
        }).await.unwrap();
        submit_local_command(&mut wtx, &cas, &cfg, clk, cmd_id(10), add_book_cmd(2, 2, "Foundation", Some(g2))).await.unwrap();
        submit_local_command(&mut wtx, &cas, &cfg, clk, cmd_id(11), LibraryCommand::SetBookTitle {
            book_id: b1, title: title("Dune Revised"),
        }).await.unwrap();
        submit_local_command(&mut wtx, &cas, &cfg, clk, cmd_id(12), LibraryCommand::ArchiveGroup {
            group_id: g1, archived: true,
        }).await.unwrap();
        submit_local_command(&mut wtx, &cas, &cfg, clk, cmd_id(13), LibraryCommand::AttachBookTag {
            book_id: b2, tag_id: t1, value: None,
        }).await.unwrap();
        wtx.commit().await.unwrap();
    }

    // 4) WHILE `rtx1` IS STILL OPEN, open second concurrent read tx `rtx2` from read_pool (anchors T1!).
    //    If `ClientReadPool` were misconfigured with max_pool_size == 1, this checkout/begin deadlocks.
    let mut read_handle2 = read_pool.checkout();
    let mut rtx2 = read_handle2.begin_read_tx().await.unwrap();
    let cards_t1 = rtx2.select_bookshelf_cards(false).await.unwrap();
    let tags_t1 = rtx2.select_tag_tree().await.unwrap();
    assert_eq!(cards_t1.len(), 1);
    assert_eq!(cards_t1[0].id, b2);
    assert_eq!(tags_t1.iter().find(|t| t.id == t1).unwrap().bound_book_count, 2);
    assert_eq!(tags_t1.iter().find(|t| t.id == t_empty).unwrap().bound_book_count, 0);

    // 5) Commit T2 WHILE BOTH `rtx1` AND `rtx2` STAY OPEN: add child book b3 directly in g_empty.
    {
        let mut wtx = write_db.begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 3_000);
        submit_local_command(&mut wtx, &cas, &cfg, clk, cmd_id(14), add_book_cmd(3, 3, "Hyperion", Some(g_empty))).await.unwrap();
        wtx.commit().await.unwrap();
    }

    // 6) Verify simultaneous multi-connection snapshot isolation: rtx1 -> T0, rtx2 -> T1, fresh -> T2.
    assert_eq!(rtx1.select_bookshelf_cards(false).await.unwrap(), cards_t0);
    assert_eq!(rtx1.select_group_tree().await.unwrap(), groups_t0);
    assert_eq!(rtx1.select_tag_tree().await.unwrap(), tags_t0);
    assert_eq!(rtx1.select_book_tag_index().await.unwrap(), bindings_t0);
    assert_eq!(rtx2.select_bookshelf_cards(false).await.unwrap(), cards_t1);
    assert_eq!(rtx2.select_tag_tree().await.unwrap(), tags_t1);
    rtx1.finish().await.unwrap();
    rtx2.finish().await.unwrap();

    // 7) Fresh queries observe T2 atomically: child book b3 counts ONLY in g_empty, NOT parent g1!
    let active_cards = query_bookshelf_cards(read_pool).await.unwrap();
    assert_eq!(active_cards.len(), 1);
    assert_eq!(active_cards[0].id, b2);
    assert_eq!(active_cards[0].title, "Foundation");

    let archived_cards = query_archived_books(read_pool).await.unwrap();
    assert_eq!(archived_cards.len(), 2);
    let b1_card = archived_cards.iter().find(|c| c.id == b1).unwrap();
    assert_eq!(b1_card.title, "Dune Revised");
    assert_eq!(b1_card.archive_state, ArchiveState::Active);
    assert!(b1_card.effective_archived, "inherited archive from g1 must be derived");
    assert!(archived_cards.iter().any(|c| c.id == b3 && c.effective_archived));

    let groups_t2 = query_group_tree(read_pool).await.unwrap();
    assert_eq!(groups_t2.iter().find(|g| g.id == g1).unwrap().direct_book_count, 1);
    assert_eq!(groups_t2.iter().find(|g| g.id == g_empty).unwrap().direct_book_count, 1);
    assert_eq!(groups_t2.iter().find(|g| g.id == g2).unwrap().direct_book_count, 1);

    let tags_t2 = query_tag_tree(read_pool).await.unwrap();
    assert_eq!(tags_t2.iter().find(|t| t.id == t1).unwrap().bound_book_count, 2);
    assert_eq!(tags_t2.iter().find(|t| t.id == t_empty).unwrap().bound_book_count, 0);
    assert_eq!(query_book_tag_index(read_pool).await.unwrap().len(), 2);
}

#[tokio::test]
async fn deep_group_hierarchy_computes_effective_archived_and_direct_counts() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();
    let cas = LocalCasRegistry::new();
    register_in_memory_cas(&cas, BookType::Epub, hash_b(9), 1024);
    let (g_root, g_mid, g_leaf, b_deep) = (group_id(10), group_id(11), group_id(12), book_id(10));
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let clk = clock_in(1, 5_000);
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(20), LibraryCommand::CreateGroup {
            group_id: g_root, name: gname("Root"), parent_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(21), LibraryCommand::CreateGroup {
            group_id: g_mid, name: gname("Mid"), parent_id: Some(g_root),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(22), LibraryCommand::CreateGroup {
            group_id: g_leaf, name: gname("Leaf"), parent_id: Some(g_mid),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(23), add_book_cmd(10, 9, "DeepBook", Some(g_leaf))).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk, cmd_id(24), LibraryCommand::ArchiveGroup {
            group_id: g_root, archived: true,
        }).await.unwrap();
        tx.commit().await.unwrap();
    }

    assert!(query_bookshelf_cards(ws.read_pool()).await.unwrap().is_empty());
    let archived = query_archived_books(ws.read_pool()).await.unwrap();
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].id, b_deep);
    assert!(archived[0].effective_archived);
    let tree = query_group_tree(ws.read_pool()).await.unwrap();
    assert_eq!(tree.len(), 3);
    assert!(tree.iter().all(|node| node.effective_archived));
    assert_eq!(tree.iter().find(|n| n.id == g_root).unwrap().direct_book_count, 0);
    assert_eq!(tree.iter().find(|n| n.id == g_mid).unwrap().direct_book_count, 0);
    assert_eq!(tree.iter().find(|n| n.id == g_leaf).unwrap().direct_book_count, 1);
}

#[tokio::test]
async fn direct_book_archive_full_detail_metadata_and_isolated_annotation_projections() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();
    let cas = LocalCasRegistry::new();
    register_in_memory_cas(&cas, BookType::Pdf, hash_b(21), 2048);
    register_in_memory_cas(&cas, BookType::Epub, hash_b(22), 1024);
    let (b_direct, b_other) = (book_id(21), book_id(22));
    let (bm1, bm2, sp1, sp2) = (bookmark_id(21), bookmark_id(22), span_id(21), span_id(22));

    let rect = NormalizedRect::try_new(0.1, 0.2, 0.5, 0.05).unwrap();
    let pdf_span_loc = HighlightLocator::Pdf {
        selection: PdfSelectionTarget {
            pages: vec![
                PdfPageRects { page_index: 2, rects: vec![rect] },
                PdfPageRects { page_index: 5, rects: vec![rect] },
            ],
        },
    };
    let prog1 = BookProgression::try_new(0.35).unwrap();
    let prog2 = BookProgression::try_new(0.70).unwrap();

    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        let clk1 = clock_in(1, 6_000);
        submit_local_command(&mut tx, &cas, &cfg, clk1, cmd_id(30), LibraryCommand::AddBook {
            book_id: b_direct, file_hash: hash_b(21), book_type: BookType::Pdf,
            file_size: fsize(2048), page_count: PageCount::new(120), title: title("Manual"), group_id: None,
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk1, cmd_id(31), add_book_cmd(22, 22, "OtherBook", None)).await.unwrap();
        for (cid, patch) in [
            (32, BookMetadataFieldPatch::Subtitle(Some(subtitle("Vol I")))),
            (33, BookMetadataFieldPatch::Authors(vec![author("Ada Lovelace")])),
            (34, BookMetadataFieldPatch::Publisher(Some(BookPublisher::parse("Chilton Books".into()).unwrap()))),
            (35, BookMetadataFieldPatch::PublishedDate(Some(BookPublishedDate::Date { year: 1965, month: 8, day: 1 }))),
            (36, BookMetadataFieldPatch::Language(Some(BookLanguage::parse("en-US".into()).unwrap()))),
            (37, BookMetadataFieldPatch::Description(Some(BookDescription::parse("Desert chronicle.".into()).unwrap()))),
            (38, BookMetadataFieldPatch::Identifier(Some(BookIdentifier::parse("978-0-441-17271-9".into()).unwrap()))),
        ] {
            submit_local_command(&mut tx, &cas, &cfg, clk1, cmd_id(cid), LibraryCommand::SetBookMetadata {
                book_id: b_direct, patch,
            }).await.unwrap();
        }
        submit_local_command(&mut tx, &cas, &cfg, clk1, cmd_id(39), LibraryCommand::AddBookmark {
            bookmark_id: bm1, book_id: b_direct, locator: pdf_bm_loc(4),
            progression: Some(prog1), label: Some(bm_label("Key page")),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk1, cmd_id(40), LibraryCommand::AddBookSpan {
            span_id: sp1, book_id: b_direct, locator: pdf_span_loc.clone(),
            progression: Some(prog2), quote: quote("Multi-page excerpt"), appearance: yellow_appearance(),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk1, cmd_id(41), LibraryCommand::AddBookmark {
            bookmark_id: bm2, book_id: b_other, locator: epub_bm_loc("OEBPS/ch1.xhtml", "/6/2"),
            progression: None, label: Some(bm_label("Other BM")),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clk1, cmd_id(42), LibraryCommand::AddBookSpan {
            span_id: sp2, book_id: b_other, locator: epub_hl_loc("OEBPS/ch1.xhtml", "/6/2,/1:0,/1:5"),
            progression: None, quote: quote("Other excerpt"), appearance: yellow_appearance(),
        }).await.unwrap();
        submit_local_command(&mut tx, &cas, &cfg, clock_in(1, 7_000), cmd_id(43), LibraryCommand::ArchiveBook {
            book_id: b_direct, archived: true,
        }).await.unwrap();
        tx.commit().await.unwrap();
    }

    // 1) Direct ArchiveBook hides b_direct from active bookshelf and exposes Archived state.
    let active = query_bookshelf_cards(ws.read_pool()).await.unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, b_other);
    let archived = query_archived_books(ws.read_pool()).await.unwrap();
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].id, b_direct);
    assert!(matches!(archived[0].archive_state, ArchiveState::Archived { .. }));
    assert!(archived[0].effective_archived);

    // 2) BookDetailView projects all 7 metadata fields including publisher/date/lang/desc/identifier.
    let detail = query_book_detail(ws.read_pool(), b_direct).await.unwrap().unwrap();
    assert_eq!(detail.card.subtitle.as_deref(), Some("Vol I"));
    assert_eq!(detail.card.authors.as_slice(), &["Ada Lovelace".to_owned()]);
    assert_eq!(detail.publisher.as_deref(), Some("Chilton Books"));
    assert_eq!(detail.published_date.as_deref(), Some("1965-08-01"));
    assert_eq!(detail.language.as_deref(), Some("en-US"));
    assert_eq!(detail.description.as_deref(), Some("Desert chronicle."));
    assert_eq!(detail.identifier.as_deref(), Some("978-0-441-17271-9"));

    // 3) Bookmarks & multi-section spans project every field & never mix b_other into b_direct.
    let bms = query_book_bookmarks(ws.read_pool(), b_direct).await.unwrap();
    assert_eq!(bms.len(), 1);
    assert_eq!(bms[0].id, bm1);
    assert_eq!(bms[0].book_id, b_direct);
    assert_eq!(bms[0].locator, pdf_bm_loc(4));
    assert_eq!(bms[0].progression, Some(prog1));
    assert_eq!(bms[0].label.as_deref(), Some("Key page"));
    assert_eq!(bms[0].created_at, ts(6_000));
    assert_eq!(bms[0].updated_at, ts(6_000));

    let spans = query_book_spans(ws.read_pool(), b_direct).await.unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].id, sp1);
    assert_eq!(spans[0].book_id, b_direct);
    assert_eq!(spans[0].locator, pdf_span_loc);
    assert_eq!(spans[0].progression, Some(prog2));
    assert_eq!(spans[0].quote, "Multi-page excerpt");
    assert_eq!(spans[0].appearance, yellow_appearance());
    assert_eq!(spans[0].section_keys, vec![SectionKey::Pdf(2), SectionKey::Pdf(5)]);
    assert_eq!(spans[0].created_at, ts(6_000));
    assert_eq!(spans[0].updated_at, ts(6_000));

    let other_spans = query_book_spans(ws.read_pool(), b_other).await.unwrap();
    assert_eq!(other_spans.len(), 1);
    assert_eq!(other_spans[0].id, sp2);
    assert_eq!(
        other_spans[0].section_keys,
        vec![SectionKey::Epub(EpubResourcePath::parse("OEBPS/ch1.xhtml".into()).unwrap())]
    );
}
