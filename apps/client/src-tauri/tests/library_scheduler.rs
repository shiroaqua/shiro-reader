mod support;

use std::{io::Cursor, sync::Arc, time::Duration};

use shiro_core::{
    application::library::{
        book::{
            commands::BookCommand,
            dto::{
                ArchivedItemDto, BookSyncState, BookmarkLocatorDto, EpubPointTargetDto,
                EpubRangeTargetDto, HighlightAppearanceDto, HighlightLocatorDto, HighlightStyleDto,
                NormalizedRectDto, PdfDestDto, PdfSelectionTargetDto,
            },
        },
        group::commands::GroupCommand,
        tag::commands::TagCommand,
    },
    domain::library::{
        book::value_objects::{BookId, BookType},
        tag::value_objects::TagUndefineStrategy,
    },
    infrastructure::{db::pool::checkpoint_library_wal, library_runtime::LocalLibrary},
};
use shiro_reader_client_lib::library_scheduler::{
    ClientLocalLibrary, LibraryRegion, LibrarySchedulerHandle, SharedWireFrame, WireDiffUpserts,
    WireLibraryRegionFrame, WireSnapshotData, open_client_local_library,
};
use support::{recv_frame_timeout, smoke_cover_epub, smoke_pattern_pdf};
use tokio::sync::mpsc;
use uuid::Uuid;

async fn upload_bytes(library: &ClientLocalLibrary, bytes: &[u8]) -> String {
    let hash = blake3::hash(bytes).to_hex().to_string();
    library
        .book_file_service()
        .upload_book_file(hash.clone(), bytes.len() as u64, Cursor::new(bytes.to_vec()))
        .await
        .expect("upload book file");
    hash
}

async fn add_book_returning_id(
    library: &ClientLocalLibrary,
    title: impl Into<String>,
    file_hash: impl Into<String>,
) -> String {
    let id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::Add {
            id: id.clone(),
            title: title.into(),
            file_hash: file_hash.into(),
            group_id: None,
        })
        .await
        .expect("add book");
    id
}

async fn define_tag_returning_id(
    library: &ClientLocalLibrary,
    name: impl Into<String>,
    parent_id: Option<String>,
    color: impl Into<String>,
) -> String {
    let id = Uuid::now_v7().to_string();
    library
        .tag_command_service()
        .execute(TagCommand::Define {
            id: id.clone(),
            name: name.into(),
            parent_id,
            color: color.into(),
            allows_value: false,
            value_regex: None,
        })
        .await
        .expect("define tag");
    id
}

async fn assert_no_frame(rx: &mut mpsc::UnboundedReceiver<SharedWireFrame>, wait: Duration) {
    if let Ok(Some(unexpected)) = tokio::time::timeout(wait, rx.recv()).await {
        panic!("expected no frame within {wait:?}, but got {unexpected:?}");
    }
}

#[tokio::test]
async fn all_seven_regions_emit_initial_snapshots_and_coalesced_updates() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();

    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let scheduler = LibrarySchedulerHandle::new(Some(attached));

    // Unsubscribed writes perform zero projection queries and allocate zero caches.
    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let pdf_hash = upload_bytes(&library, &pdf_bytes).await;
    let stats_before_sub = scheduler.diagnostics().await.unwrap();
    assert_eq!(stats_before_sub.cached_regions, 0);
    assert_eq!(stats_before_sub.dirty_regions, 0);
    assert_eq!(stats_before_sub.projection_queries, 0);

    let book_id_str = add_book_returning_id(&library, "Initial EPUB", &epub_hash).await;
    let book_id = BookId::parse(&book_id_str).unwrap();

    let stats_still_unsubscribed = scheduler.diagnostics().await.unwrap();
    assert_eq!(stats_still_unsubscribed.projection_queries, 0);
    assert_eq!(stats_still_unsubscribed.cached_regions, 0);

    let mut rx_shelf = scheduler.connect_memory_channel("shelf").await;
    let mut rx_archived = scheduler.connect_memory_channel("archived").await;
    let mut rx_tags = scheduler.connect_memory_channel("tags").await;
    let mut rx_tag_idx = scheduler.connect_memory_channel("tag-idx").await;
    let mut rx_detail = scheduler.connect_memory_channel("detail").await;
    let mut rx_bookmarks = scheduler.connect_memory_channel("bookmarks").await;
    let mut rx_highlights = scheduler.connect_memory_channel("highlights").await;

    scheduler.subscribe("shelf", LibraryRegion::Bookshelf).await;
    scheduler
        .subscribe("archived", LibraryRegion::ArchivedItems)
        .await;
    scheduler.subscribe("tags", LibraryRegion::TagTree).await;
    scheduler
        .subscribe("tag-idx", LibraryRegion::BookshelfTagIndex)
        .await;
    scheduler
        .subscribe(
            "detail",
            LibraryRegion::BookDetail {
                book_id: book_id.clone(),
            },
        )
        .await;
    scheduler
        .subscribe(
            "bookmarks",
            LibraryRegion::BookBookmarks {
                book_id: book_id.clone(),
            },
        )
        .await;
    scheduler
        .subscribe(
            "highlights",
            LibraryRegion::BookHighlights {
                book_id: book_id.clone(),
            },
        )
        .await;

    // 1. Verify initial snapshots (rev = 1) across all 7 regions.
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::Bookshelf(books),
            ..
        } => {
            assert_eq!(books.len(), 1);
            assert_eq!(books[0].id, book_id_str);
            assert_eq!(books[0].title, "Initial EPUB");
        }
        other => panic!("unexpected bookshelf snapshot: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::ArchivedItems(books),
            ..
        } => assert!(books.is_empty()),
        other => panic!("unexpected archived snapshot: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_tags).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::TagTree(nodes),
            ..
        } => assert!(nodes.is_empty()),
        other => panic!("unexpected tag tree snapshot: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_tag_idx).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::BookshelfTagIndex(entries),
            ..
        } => assert!(entries.is_empty()),
        other => panic!("unexpected tag index snapshot: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert_eq!(detail.title, "Initial EPUB"),
        other => panic!("unexpected detail snapshot: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_bookmarks).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::BookBookmarks(data),
            ..
        } => assert!(data.is_empty()),
        other => panic!("unexpected bookmarks snapshot: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_highlights).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::BookHighlights(data),
            ..
        } => assert!(data.is_empty()),
        other => panic!("unexpected highlights snapshot: {other:?}"),
    }

    // 2. TagTree + BookshelfTagIndex + BookDetail updates.
    let tag_id = define_tag_returning_id(&library, "SciFi", None, "#123456").await;
    match &*recv_frame_timeout(&mut rx_tags).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::TagTree(nodes),
            ..
        } => {
            assert_eq!(nodes.len(), 1);
            assert_eq!(nodes[0].tag.id, tag_id);
            assert_eq!(nodes[0].tag.name, "SciFi");
        }
        other => panic!("unexpected tag tree update: {other:?}"),
    }

    library
        .tag_command_service()
        .execute(TagCommand::Rename {
            id: tag_id.clone(),
            name: "HardSciFi".into(),
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_tags).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 3,
            data: WireSnapshotData::TagTree(nodes),
            ..
        } => assert_eq!(nodes[0].tag.name, "HardSciFi"),
        other => panic!("unexpected tag rename snapshot: {other:?}"),
    }

    library
        .tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: book_id_str.clone(),
            tag_id: tag_id.clone(),
            value: None,
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_tag_idx).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::BookshelfTagIndex(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].book_id, book_id_str);
            assert_eq!(upserts[0].tags.len(), 1);
            assert_eq!(upserts[0].tags[0].tag_id, tag_id);
        }
        other => panic!("unexpected tag index diff: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert_eq!(detail.tags.len(), 1),
        other => panic!("unexpected book detail snapshot after tag bind: {other:?}"),
    }

    // Unbinding the last tag removes the book_id from BookshelfTagIndex.
    library
        .tag_command_service()
        .execute(TagCommand::UnbindBook {
            book_id: book_id_str.clone(),
            tag_id: tag_id.clone(),
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_tag_idx).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::BookshelfTagIndex(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![book_id_str.clone()]);
        }
        other => panic!("unexpected tag index unbind diff: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 3,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert!(detail.tags.is_empty()),
        other => panic!("unexpected book detail snapshot after tag unbind: {other:?}"),
    }

    // 3. BookMetadataEdited updates BookDetail without disturbing Bookshelf.
    library
        .book_command_service()
        .execute(BookCommand::EditMetadata {
            id: book_id_str.clone(),
            subtitle: "Revised Edition".into(),
            authors: vec!["Author A".into()],
            publisher: String::new(),
            published_date: String::new(),
            language: "en".into(),
            description: String::new(),
            identifier: String::new(),
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 4,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert_eq!(detail.metadata.subtitle.as_deref(), Some("Revised Edition")),
        other => panic!("unexpected book detail metadata snapshot: {other:?}"),
    }
    assert_no_frame(&mut rx_shelf, Duration::from_millis(30)).await;

    // 4. Bookmarks & Highlights diffs (add -> modify -> remove).
    let bm_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddBookmark {
            id: bm_id.clone(),
            book_id: book_id_str.clone(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubPointTargetDto::Cfi {
                    cfi: "epubcfi(/6/4!/4/2:0)".into(),
                },
            },
            progression: Some(0.25),
            label: Some("Intro".into()),
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_bookmarks).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::BookBookmarks(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, bm_id);
            assert_eq!(upserts[0].label.as_deref(), Some("Intro"));
        }
        other => panic!("unexpected bookmark add diff: {other:?}"),
    }

    library
        .book_command_service()
        .execute(BookCommand::ChangeBookmarkLabel {
            book_id: book_id_str.clone(),
            bookmark_id: bm_id.clone(),
            label: "Prologue".into(),
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_bookmarks).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::BookBookmarks(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts[0].label.as_deref(), Some("Prologue"));
        }
        other => panic!("unexpected bookmark label diff: {other:?}"),
    }

    library
        .book_command_service()
        .execute(BookCommand::RemoveBookmark {
            book_id: book_id_str.clone(),
            bookmark_id: bm_id.clone(),
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_bookmarks).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::BookBookmarks(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![bm_id]);
        }
        other => panic!("unexpected bookmark remove diff: {other:?}"),
    }

    let hl_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddHighlight {
            id: hl_id.clone(),
            book_id: book_id_str.clone(),
            locator: HighlightLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubRangeTargetDto {
                    cfi: "epubcfi(/6/4[ch1]!/4/2,/1:0,/3:15)".into(),
                },
            },
            progression: Some(0.3),
            quote: "Opening quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#ffeb3b".into()),
            },
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_highlights).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::BookHighlights(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, hl_id);
        }
        other => panic!("unexpected highlight add diff: {other:?}"),
    }

    library
        .book_command_service()
        .execute(BookCommand::RestyleHighlight {
            book_id: book_id_str.clone(),
            highlight_id: hl_id.clone(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Underline,
                color: Some("#4caf50".into()),
            },
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_highlights).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::BookHighlights(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts[0].appearance.style, HighlightStyleDto::Underline);
        }
        other => panic!("unexpected highlight restyle diff: {other:?}"),
    }

    library
        .book_command_service()
        .execute(BookCommand::RemoveHighlight {
            book_id: book_id_str.clone(),
            highlight_id: hl_id.clone(),
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_highlights).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::BookHighlights(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![hl_id]);
        }
        other => panic!("unexpected highlight remove diff: {other:?}"),
    }

    // 5. Add a second book, archive it, then purge it to verify Bookshelf & ArchivedBooks diffs.
    let pdf_book_id = add_book_returning_id(&library, "Temp PDF", &pdf_hash).await;
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, pdf_book_id);
        }
        other => panic!("unexpected bookshelf add diff: {other:?}"),
    }

    library
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![pdf_book_id.clone()],
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![pdf_book_id.clone()]);
        }
        other => panic!("unexpected bookshelf archive diff: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::ArchivedItems(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            let ArchivedItemDto::Book(ref archived) = upserts[0] else {
                panic!("expected archived book");
            };
            assert_eq!(archived.book.id, pdf_book_id);
        }
        other => panic!("unexpected archived items diff: {other:?}"),
    }

    library
        .book_command_service()
        .execute(BookCommand::PurgeArchived {
            ids: vec![pdf_book_id.clone()],
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::ArchivedItems(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![format!("book:{pdf_book_id}")]);
        }
        other => panic!("unexpected archived items purge diff: {other:?}"),
    }

    scheduler.shutdown().await;
    drop(library);
}

#[tokio::test]
async fn rapid_writes_within_15ms_window_coalesce_into_single_diff_and_monotonic_revs() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();

    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let pdf_hash = upload_bytes(&library, &pdf_bytes).await;

    let scheduler = LibrarySchedulerHandle::new(Some(attached));
    let mut rx = scheduler.connect_memory_channel("main").await;
    scheduler.subscribe("main", LibraryRegion::Bookshelf).await;

    let first = recv_frame_timeout(&mut rx).await;
    assert_eq!(first.0.rev(), 1);
    assert!(first.0.is_snapshot());

    let before_stats = scheduler.diagnostics().await.unwrap();
    let queries_before = before_stats.projection_queries;

    // Issue 3 consecutive mutations back-to-back inside the 15ms coalescing window.
    let id_a = add_book_returning_id(&library, "Draft A", &epub_hash).await;
    let id_b = add_book_returning_id(&library, "Draft B", &pdf_hash).await;
    library
        .book_command_service()
        .execute(BookCommand::Rename {
            id: id_a.clone(),
            title: "Final A".into(),
        })
        .await
        .unwrap();

    let coalesced = recv_frame_timeout(&mut rx).await;
    match &*coalesced.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 2);
            let by_id: std::collections::HashMap<_, _> = upserts
                .iter()
                .map(|b| (b.id.as_str(), b.title.as_str()))
                .collect();
            assert_eq!(by_id.get(id_a.as_str()), Some(&"Final A"));
            assert_eq!(by_id.get(id_b.as_str()), Some(&"Draft B"));
        }
        other => panic!("expected coalesced KeyedDiff(1 -> 2), got {other:?}"),
    }

    assert_no_frame(&mut rx, Duration::from_millis(25)).await;
    let after_stats = scheduler.diagnostics().await.unwrap();
    assert_eq!(
        after_stats.projection_queries - queries_before,
        1,
        "multiple writes within 15ms must trigger only a single SQLite projection query"
    );

    // Subsequent write advances monotonically 2 -> 3.
    library
        .book_command_service()
        .execute(BookCommand::Rename {
            id: id_b.clone(),
            title: "Final B".into(),
        })
        .await
        .unwrap();

    let next_diff = recv_frame_timeout(&mut rx).await;
    assert_eq!(next_diff.0.base_rev(), Some(2));
    assert_eq!(next_diff.0.rev(), 3);

    scheduler.shutdown().await;
    drop(library);
}

#[tokio::test]
async fn multi_session_warm_cache_hit_and_zero_copy_arc_frame_broadcast() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();

    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let scheduler = LibrarySchedulerHandle::new(Some(attached));

    let mut rx_main = scheduler.connect_memory_channel("main").await;
    let mut rx_reader = scheduler.connect_memory_channel("reader-1").await;

    // Session 1 subscribes -> populates cache via 1 SQL query.
    scheduler.subscribe("main", LibraryRegion::Bookshelf).await;
    let snap_main = recv_frame_timeout(&mut rx_main).await;
    assert_eq!(snap_main.0.rev(), 1);
    assert!(snap_main.0.is_snapshot());

    let stats_after_first = scheduler.diagnostics().await.unwrap();
    assert_eq!(stats_after_first.projection_queries, 1);

    // Session 2 subscribes while non-dirty -> hits in-memory cache with 0 SQL queries!
    scheduler
        .subscribe("reader-1", LibraryRegion::Bookshelf)
        .await;
    let snap_reader = recv_frame_timeout(&mut rx_reader).await;
    assert_eq!(snap_reader.0.rev(), 1);
    assert!(snap_reader.0.is_snapshot());

    let stats_after_second = scheduler.diagnostics().await.unwrap();
    assert_eq!(
        stats_after_second.projection_queries, 1,
        "warm non-dirty subscribe must serve snapshot from memory with zero SQL queries"
    );

    // Idempotent re-subscribe on an already-subscribed session re-pushes Snapshot with zero SQL queries.
    scheduler.subscribe("main", LibraryRegion::Bookshelf).await;
    let resync_snap = recv_frame_timeout(&mut rx_main).await;
    assert_eq!(resync_snap.0.rev(), 1);
    assert!(resync_snap.0.is_snapshot());
    assert_eq!(scheduler.diagnostics().await.unwrap().projection_queries, 1);

    // Single write broadcasts the exact same Arc<WireLibraryRegionFrame> to both sessions via 1 SQL query.
    let _book_id = add_book_returning_id(&library, "Shared Broadcast Book", &epub_hash).await;
    let diff_main = recv_frame_timeout(&mut rx_main).await;
    let diff_reader = recv_frame_timeout(&mut rx_reader).await;
    assert_eq!(diff_main.0.base_rev(), Some(1));
    assert_eq!(diff_main.0.rev(), 2);
    assert!(
        Arc::ptr_eq(&diff_main.0, &diff_reader.0),
        "broadcast frame must be shared via Arc<WireLibraryRegionFrame> across sessions without deep cloning"
    );
    assert_eq!(scheduler.diagnostics().await.unwrap().projection_queries, 2);

    scheduler.shutdown().await;
    drop(library);
}

#[tokio::test]
async fn subscribe_during_dirty_window_early_flushes_without_base_rev_gap() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();

    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let pdf_hash = upload_bytes(&library, &pdf_bytes).await;

    let scheduler = LibrarySchedulerHandle::new(Some(attached));
    let mut rx_a = scheduler.connect_memory_channel("session-a").await;
    let mut rx_b = scheduler.connect_memory_channel("session-b").await;

    // Session A subscribes to Bookshelf (rev = 1).
    scheduler
        .subscribe("session-a", LibraryRegion::Bookshelf)
        .await;
    let snap_a = recv_frame_timeout(&mut rx_a).await;
    assert_eq!(snap_a.0.rev(), 1);

    // Trigger a write entering the 15ms dirty coalescing window, then immediately subscribe Session B.
    let book1_id = add_book_returning_id(&library, "Dirty Window Book 1", &epub_hash).await;
    scheduler
        .subscribe("session-b", LibraryRegion::Bookshelf)
        .await;

    // Session A must immediately receive KeyedDiff { base_rev: 1, rev: 2 },
    // and Session B must immediately receive Snapshot { rev: 2 }.
    let frame_a_early = recv_frame_timeout(&mut rx_a).await;
    match &*frame_a_early.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, book1_id);
        }
        other => panic!("expected early-flushed KeyedDiff(1 -> 2) for session A, got {other:?}"),
    }

    let frame_b_early = recv_frame_timeout(&mut rx_b).await;
    match &*frame_b_early.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::Bookshelf(books),
            ..
        } => {
            assert_eq!(books.len(), 1);
            assert_eq!(books[0].id, book1_id);
        }
        other => panic!("expected early-flushed Snapshot(rev = 2) for session B, got {other:?}"),
    }

    // Original 15ms window must NOT fire a duplicate flush afterwards.
    assert_no_frame(&mut rx_a, Duration::from_millis(30)).await;
    assert_no_frame(&mut rx_b, Duration::from_millis(5)).await;

    // Next write smoothly advances both Session A and Session B from base_rev: 2 -> rev: 3!
    let book2_id = add_book_returning_id(&library, "Dirty Window Book 2", &pdf_hash).await;
    let next_a = recv_frame_timeout(&mut rx_a).await;
    let next_b = recv_frame_timeout(&mut rx_b).await;
    assert!(Arc::ptr_eq(&next_a.0, &next_b.0));
    match &*next_a.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, book2_id);
        }
        other => panic!("expected seamless KeyedDiff(2 -> 3), got {other:?}"),
    }

    scheduler.shutdown().await;
    drop(library);
}

#[tokio::test]
async fn cloud_book_upload_archive_downgrade_and_restore_region_flow() {
    let dir = tempfile::tempdir().unwrap();
    let pdf_bytes = smoke_pattern_pdf();
    let pdf_hash = blake3::hash(&pdf_bytes).to_hex().to_string();

    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let scheduler = LibrarySchedulerHandle::new(Some(attached));

    let cloud_id_str = Uuid::now_v7().to_string();
    let cloud_id = BookId::parse(&cloud_id_str).unwrap();

    let mut rx_shelf = scheduler.connect_memory_channel("shelf").await;
    let mut rx_archived = scheduler.connect_memory_channel("archived").await;
    let mut rx_detail = scheduler.connect_memory_channel("detail").await;
    let mut rx_bookmarks = scheduler.connect_memory_channel("bookmarks").await;
    let mut rx_highlights = scheduler.connect_memory_channel("highlights").await;

    scheduler.subscribe("shelf", LibraryRegion::Bookshelf).await;
    scheduler
        .subscribe("archived", LibraryRegion::ArchivedItems)
        .await;
    scheduler
        .subscribe(
            "detail",
            LibraryRegion::BookDetail {
                book_id: cloud_id.clone(),
            },
        )
        .await;
    scheduler
        .subscribe(
            "bookmarks",
            LibraryRegion::BookBookmarks {
                book_id: cloud_id.clone(),
            },
        )
        .await;
    scheduler
        .subscribe(
            "highlights",
            LibraryRegion::BookHighlights {
                book_id: cloud_id.clone(),
            },
        )
        .await;

    // Consume initial empty snapshots (rev = 1).
    assert_eq!(recv_frame_timeout(&mut rx_shelf).await.0.rev(), 1);
    assert_eq!(recv_frame_timeout(&mut rx_archived).await.0.rev(), 1);
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::BookDetail(None),
            ..
        } => {}
        other => panic!("expected initial None BookDetail, got {other:?}"),
    }
    assert_eq!(recv_frame_timeout(&mut rx_bookmarks).await.0.rev(), 1);
    assert_eq!(recv_frame_timeout(&mut rx_highlights).await.0.rev(), 1);

    // 1. register_cloud_book -> has_local_file == false, sync_state == CloudSynced.
    library
        .book_command_service()
        .execute(BookCommand::RegisterCloud {
            id: cloud_id_str.clone(),
            title: "Cloud Book".into(),
            file_hash: pdf_hash.clone(),
            book_type: BookType::PDF,
            file_size: pdf_bytes.len() as u64,
            page_count: Some(4),
            group_id: None,
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .unwrap();

    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            ..
        } => {
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, cloud_id_str);
            assert_eq!(upserts[0].sync_state, BookSyncState::CloudSynced);
            assert!(!upserts[0].has_local_file);
        }
        other => panic!("unexpected shelf frame after register_cloud_book: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => {
            assert_eq!(detail.sync_state, BookSyncState::CloudSynced);
            assert!(!detail.has_local_file);
        }
        other => panic!("unexpected detail frame after register_cloud_book: {other:?}"),
    }

    // Annotations can be added while cloud book is still undownloaded (page_count == 4 in DB).
    let cloud_bm_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddBookmark {
            id: cloud_bm_id.clone(),
            book_id: cloud_id_str.clone(),
            locator: BookmarkLocatorDto::Pdf {
                page_index: 1,
                target: PdfDestDto::Xyz {
                    left: Some(0.0),
                    top: Some(80.0),
                    zoom: Some(1.0),
                    normalized_top: Some(0.2),
                },
            },
            progression: Some(0.25),
            label: Some("Cloud Bookmark".into()),
        })
        .await
        .unwrap();
    assert_eq!(recv_frame_timeout(&mut rx_bookmarks).await.0.rev(), 2);

    let cloud_hl_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddHighlight {
            id: cloud_hl_id.clone(),
            book_id: cloud_id_str.clone(),
            locator: HighlightLocatorDto::Pdf {
                page_index: 1,
                target: PdfSelectionTargetDto {
                    rects: vec![NormalizedRectDto {
                        left: 0.1,
                        top: 0.2,
                        width: 0.5,
                        height: 0.05,
                    }],
                    extra_pages: Vec::new(),
                },
            },
            progression: Some(0.25),
            quote: "Cloud quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#ffeb3b".into()),
            },
        })
        .await
        .unwrap();
    assert_eq!(recv_frame_timeout(&mut rx_highlights).await.0.rev(), 2);

    // 2. upload_book_file emits BookFileStored -> refreshes Bookshelf and active BookDetail to has_local_file == true!
    library
        .book_file_service()
        .upload_book_file(
            pdf_hash.clone(),
            pdf_bytes.len() as u64,
            Cursor::new(pdf_bytes),
        )
        .await
        .unwrap();

    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            ..
        } => {
            assert_eq!(upserts.len(), 1);
            assert!(upserts[0].has_local_file);
            assert_eq!(upserts[0].sync_state, BookSyncState::CloudSynced);
        }
        other => panic!("unexpected shelf frame after upload_book_file: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 3,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => {
            assert!(detail.has_local_file);
            assert_eq!(detail.sync_state, BookSyncState::CloudSynced);
        }
        other => panic!("unexpected detail frame after upload_book_file: {other:?}"),
    }

    // 3. archive_books -> removed from Bookshelf, added to ArchivedBooks (keeping CloudSynced), BookDetail becomes None.
    library
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![cloud_id_str.clone()],
        })
        .await
        .unwrap();

    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![cloud_id_str.clone()]);
        }
        other => panic!("unexpected shelf frame after archive_books: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::ArchivedItems(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            let ArchivedItemDto::Book(ref archived) = upserts[0] else {
                panic!("expected archived book");
            };
            assert_eq!(archived.book.id, cloud_id_str);
            assert_eq!(archived.book.sync_state, BookSyncState::CloudSynced);
            assert!(archived.book.has_local_file);
        }
        other => panic!("unexpected archived frame after archive_books: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 4,
            data: WireSnapshotData::BookDetail(None),
            ..
        } => {}
        other => panic!("expected BookDetail None after archive_books, got {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_bookmarks).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::BookBookmarks(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![cloud_bm_id.clone()]);
        }
        other => panic!("expected bookmark removal diff on archive, got {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_highlights).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::BookHighlights(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![cloud_hl_id.clone()]);
        }
        other => panic!("expected highlight removal diff on archive, got {other:?}"),
    }

    // 4. mark_book_local_only while archived -> ArchivedBooks pushes KeyedDiff with LocalOnly.
    library
        .book_command_service()
        .execute(BookCommand::MarkLocalOnly {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();

    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::ArchivedItems(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            let ArchivedItemDto::Book(ref archived) = upserts[0] else {
                panic!("expected archived book");
            };
            assert_eq!(archived.book.sync_state, BookSyncState::LocalOnly);
        }
        other => panic!("unexpected archived frame after mark_book_local_only: {other:?}"),
    }

    // 5. restore_book -> removed from ArchivedItems, restored to Bookshelf & BookDetail as LocalOnly.
    library
        .book_command_service()
        .execute(BookCommand::Restore {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();

    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 4,
            rev: 5,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, cloud_id_str);
            assert_eq!(upserts[0].sync_state, BookSyncState::LocalOnly);
            assert!(upserts[0].has_local_file);
        }
        other => panic!("unexpected shelf frame after restore_book: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::ArchivedItems(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![format!("book:{cloud_id_str}")]);
        }
        other => panic!("unexpected archived frame after restore_book: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 5,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => {
            assert_eq!(detail.sync_state, BookSyncState::LocalOnly);
            assert!(detail.has_local_file);
        }
        other => panic!("unexpected detail frame after restore_book: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_bookmarks).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::BookBookmarks(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, cloud_bm_id);
        }
        other => panic!("expected bookmark restore diff on restore_book, got {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_highlights).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::BookHighlights(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, cloud_hl_id);
        }
        other => panic!("expected highlight restore diff on restore_book, got {other:?}"),
    }

    scheduler.shutdown().await;
    drop(library);
}

#[tokio::test]
async fn undefine_tag_cascade_refreshes_tag_tree_tag_index_and_active_book_details() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();

    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let book_id_str = add_book_returning_id(&library, "Tagged Book", &epub_hash).await;
    let book_id = BookId::parse(&book_id_str).unwrap();
    let tag_id = define_tag_returning_id(&library, "CascadeTag", None, "#abcdef").await;

    library
        .tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: book_id_str.clone(),
            tag_id: tag_id.clone(),
            value: None,
        })
        .await
        .unwrap();

    let scheduler = LibrarySchedulerHandle::new(Some(attached));
    let mut rx_tree = scheduler.connect_memory_channel("tree").await;
    let mut rx_idx = scheduler.connect_memory_channel("idx").await;
    let mut rx_detail = scheduler.connect_memory_channel("detail").await;

    scheduler.subscribe("tree", LibraryRegion::TagTree).await;
    scheduler
        .subscribe("idx", LibraryRegion::BookshelfTagIndex)
        .await;
    scheduler
        .subscribe(
            "detail",
            LibraryRegion::BookDetail {
                book_id: book_id.clone(),
            },
        )
        .await;

    // Initial snapshots reflect the bound tag.
    assert_eq!(recv_frame_timeout(&mut rx_tree).await.0.rev(), 1);
    assert_eq!(recv_frame_timeout(&mut rx_idx).await.0.rev(), 1);
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert_eq!(detail.tags.len(), 1),
        other => panic!("unexpected initial detail snapshot: {other:?}"),
    }

    // Undefine tag -> SQLite ON DELETE CASCADE removes book_tags; scheduler refreshes all 3 regions.
    library
        .tag_command_service()
        .execute(TagCommand::Undefine {
            id: tag_id,
            strategy: TagUndefineStrategy::Cascade,
        })
        .await
        .unwrap();

    match &*recv_frame_timeout(&mut rx_tree).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::TagTree(nodes),
            ..
        } => assert!(nodes.is_empty()),
        other => panic!("unexpected tag tree after undefine: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_idx).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::BookshelfTagIndex(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![book_id_str]);
        }
        other => panic!("unexpected tag index diff after undefine: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert!(detail.tags.is_empty()),
        other => panic!("unexpected book detail after undefine: {other:?}"),
    }

    scheduler.shutdown().await;
    drop(library);
}

#[tokio::test]
async fn cache_evicts_immediately_on_zero_subscribers_or_disconnect_and_wal_checkpoints_after_detach()
{
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();

    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let pdf_hash = upload_bytes(&library, &pdf_bytes).await;
    let book1_id = add_book_returning_id(&library, "Book One", &epub_hash).await;

    let scheduler = LibrarySchedulerHandle::new(Some(attached));
    let mut rx_a = scheduler.connect_memory_channel("win-a").await;
    let mut rx_b = scheduler.connect_memory_channel("win-b").await;

    scheduler
        .subscribe("win-a", LibraryRegion::Bookshelf)
        .await;
    scheduler
        .subscribe("win-b", LibraryRegion::Bookshelf)
        .await;
    assert_eq!(recv_frame_timeout(&mut rx_a).await.0.rev(), 1);
    assert_eq!(recv_frame_timeout(&mut rx_b).await.0.rev(), 1);

    // Advance rev to 2.
    library
        .book_command_service()
        .execute(BookCommand::Rename {
            id: book1_id.clone(),
            title: "Book One Renamed".into(),
        })
        .await
        .unwrap();
    assert_eq!(recv_frame_timeout(&mut rx_a).await.0.rev(), 2);
    assert_eq!(recv_frame_timeout(&mut rx_b).await.0.rev(), 2);

    // Unsubscribe win-a: win-b remains subscribed so cache stays alive (cached_regions == 1).
    scheduler
        .unsubscribe("win-a", LibraryRegion::Bookshelf)
        .await;
    assert_eq!(scheduler.diagnostics().await.unwrap().cached_regions, 1);

    // Disconnect win-b: subscriber count hits 0 -> cache immediately evicted!
    scheduler.remove_window_and_wait("win-b").await;
    let stats_evicted = scheduler.diagnostics().await.unwrap();
    assert_eq!(stats_evicted.cached_regions, 0);
    assert_eq!(stats_evicted.subscribed_regions, 0);
    assert_eq!(stats_evicted.dirty_regions, 0);
    let queries_at_evict = stats_evicted.projection_queries;

    // Writes while zero subscribers exist perform zero projection queries.
    let _book2_id = add_book_returning_id(&library, "Book Two While Unsubscribed", &pdf_hash).await;
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(
        scheduler.diagnostics().await.unwrap().projection_queries,
        queries_at_evict
    );

    // Re-subscribing win-a starts cleanly from a fresh Snapshot at rev == 1 with both books!
    scheduler
        .subscribe("win-a", LibraryRegion::Bookshelf)
        .await;
    match &*recv_frame_timeout(&mut rx_a).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::Bookshelf(books),
            ..
        } => assert_eq!(books.len(), 2),
        other => panic!("expected fresh Snapshot(rev = 1) after cache eviction, got {other:?}"),
    }

    // Reconnecting win-a (simulating Webview F5 reload) clears its old subscription & evicts cache.
    let _rx_a_reloaded = scheduler.connect_memory_channel("win-a").await;
    let stats_after_reload = scheduler.diagnostics().await.unwrap();
    assert_eq!(stats_after_reload.cached_regions, 0);
    assert_eq!(stats_after_reload.subscribed_regions, 0);

    // Detaching drains all attached SQLite QueryService handles so WAL checkpoint succeeds cleanly.
    let db_path = library.db_path().to_path_buf();
    scheduler.detach_library().await;
    drop(library);

    checkpoint_library_wal(&db_path)
        .await
        .expect("checkpoint_library_wal must succeed cleanly after detach_library");

    let reopened = LocalLibrary::open(dir.path(), None).await.unwrap();
    let persisted = reopened
        .book_query_service()
        .project_bookshelf()
        .await
        .unwrap();
    assert_eq!(persisted.len(), 2);
}

#[tokio::test]
async fn group_tree_and_archived_items_react_to_all_group_and_book_group_invalidations() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let scheduler = LibrarySchedulerHandle::new(Some(attached));
    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let book_id_str = add_book_returning_id(&library, "Grouped EPUB", &epub_hash).await;
    let book_id = BookId::parse(&book_id_str).unwrap();

    let mut rx_groups = scheduler.connect_memory_channel("groups").await;
    let mut rx_shelf = scheduler.connect_memory_channel("shelf").await;
    let mut rx_archived = scheduler.connect_memory_channel("archived").await;
    let mut rx_detail = scheduler.connect_memory_channel("detail").await;

    scheduler.subscribe("groups", LibraryRegion::GroupTree).await;
    scheduler.subscribe("shelf", LibraryRegion::Bookshelf).await;
    scheduler
        .subscribe("archived", LibraryRegion::ArchivedItems)
        .await;
    scheduler
        .subscribe(
            "detail",
            LibraryRegion::BookDetail {
                book_id: book_id.clone(),
            },
        )
        .await;

    let _ = recv_frame_timeout(&mut rx_groups).await;
    let _ = recv_frame_timeout(&mut rx_shelf).await;
    let _ = recv_frame_timeout(&mut rx_archived).await;
    let _ = recv_frame_timeout(&mut rx_detail).await;

    // 1. Create + Rename + Move group -> GroupTree emits snapshot updates.
    let g1_id = Uuid::now_v7().to_string();
    library
        .group_command_service()
        .execute(GroupCommand::Create {
            id: g1_id.clone(),
            name: "Root Group".into(),
            parent_id: None,
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_groups).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::GroupTree(nodes),
            ..
        } => {
            assert_eq!(nodes.len(), 1);
            assert_eq!(nodes[0].group.id, g1_id);
        }
        other => panic!("unexpected GroupTree after create: {other:?}"),
    }

    let g2_id = Uuid::now_v7().to_string();
    library
        .group_command_service()
        .execute(GroupCommand::Create {
            id: g2_id.clone(),
            name: "Child Group".into(),
            parent_id: Some(g1_id.clone()),
        })
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut rx_groups).await;

    library
        .group_command_service()
        .execute(GroupCommand::Rename {
            id: g2_id.clone(),
            name: "Child Renamed".into(),
        })
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut rx_groups).await;

    // 2. Move book into g2 -> Bookshelf KeyedDiff & BookDetail Snapshot carry group_id.
    library
        .book_command_service()
        .execute(BookCommand::MoveToGroup {
            book_ids: vec![book_id_str.clone()],
            group_id: Some(g2_id.clone()),
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::Bookshelf(items),
            ..
        } => {
            assert_eq!(items[0].group_id.as_deref(), Some(g2_id.as_str()));
        }
        other => panic!("unexpected Bookshelf after move_books_to_group: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => {
            assert_eq!(detail.group_id.as_deref(), Some(g2_id.as_str()));
        }
        other => panic!("unexpected BookDetail after move_books_to_group: {other:?}"),
    }

    // 3. Dissolve g2 -> GroupTree updates, Bookshelf & BookDetail update group_id -> g1_id!
    library
        .group_command_service()
        .execute(GroupCommand::Dissolve { id: g2_id.clone() })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_groups).await.0 {
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::GroupTree(nodes),
            ..
        } => {
            assert_eq!(nodes.len(), 1);
            assert!(nodes[0].children.is_empty());
        }
        other => panic!("unexpected GroupTree after dissolve: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::Bookshelf(items),
            ..
        } => {
            assert_eq!(items[0].group_id.as_deref(), Some(g1_id.as_str()));
        }
        other => panic!("unexpected Bookshelf after dissolve: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => {
            assert_eq!(detail.group_id.as_deref(), Some(g1_id.as_str()));
        }
        other => panic!("unexpected BookDetail after dissolve: {other:?}"),
    }

    // 4. Archive g1 -> GroupTree empty, Bookshelf removes book, ArchivedItems adds group:<g1_id>, BookDetail None.
    library
        .group_command_service()
        .execute(GroupCommand::Archive { id: g1_id.clone() })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_groups).await.0 {
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::GroupTree(nodes),
            ..
        } => assert!(nodes.is_empty()),
        other => panic!("unexpected GroupTree after archive_group: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff { removed, .. } => {
            assert_eq!(removed, &vec![book_id_str.clone()]);
        }
        other => panic!("unexpected Bookshelf after archive_group: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::ArchivedItems(items),
            ..
        } => {
            assert_eq!(items.len(), 1);
            assert!(matches!(
                &items[0],
                ArchivedItemDto::Group(g) if g.id == g1_id && g.book_count == 1
            ));
        }
        other => panic!("unexpected ArchivedItems after archive_group: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::BookDetail(None),
            ..
        } => {}
        other => panic!("unexpected BookDetail after archive_group: {other:?}"),
    }

    // 5. Restore g1 -> GroupTree restored, ArchivedItems removes group:<g1_id>, Bookshelf & BookDetail restored.
    library
        .group_command_service()
        .execute(GroupCommand::Restore { id: g1_id.clone() })
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut rx_groups).await;
    let _ = recv_frame_timeout(&mut rx_shelf).await;
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::ArchivedItems(items),
            removed,
            ..
        } => {
            assert!(items.is_empty());
            assert_eq!(removed, &vec![format!("group:{g1_id}")]);
        }
        other => panic!("unexpected ArchivedItems after restore_group: {other:?}"),
    }
    let _ = recv_frame_timeout(&mut rx_detail).await;

    // 6. Move g1 under new root, archive new root, then purge -> ArchivedItems removes group:<new_root>.
    let g_outer_id = Uuid::now_v7().to_string();
    library
        .group_command_service()
        .execute(GroupCommand::Create {
            id: g_outer_id.clone(),
            name: "Outer".into(),
            parent_id: None,
        })
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut rx_groups).await;
    library
        .group_command_service()
        .execute(GroupCommand::Move {
            id: g1_id,
            parent_id: Some(g_outer_id.clone()),
        })
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut rx_groups).await;

    library
        .group_command_service()
        .execute(GroupCommand::Archive {
            id: g_outer_id.clone(),
        })
        .await
        .unwrap();
    let _ = recv_frame_timeout(&mut rx_groups).await;
    let _ = recv_frame_timeout(&mut rx_shelf).await;
    let _ = recv_frame_timeout(&mut rx_archived).await;
    let _ = recv_frame_timeout(&mut rx_detail).await;

    library
        .group_command_service()
        .execute(GroupCommand::PurgeArchived {
            ids: vec![g_outer_id.clone()],
        })
        .await
        .unwrap();
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::ArchivedItems(items),
            removed,
            ..
        } => {
            assert!(items.is_empty());
            assert_eq!(removed, &vec![format!("group:{g_outer_id}")]);
        }
        other => panic!("unexpected ArchivedItems after purge_archived_groups: {other:?}"),
    }

    scheduler.shutdown().await;
    drop(library);
}

#[tokio::test]
async fn scheduler_book_eviction_handler_fires_only_on_archive_and_purge() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();
    let (library, attached) = open_client_local_library(dir.path(), None).await.unwrap();
    let scheduler = LibrarySchedulerHandle::new(Some(attached));

    let evicted_batches = Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let sink = Arc::clone(&evicted_batches);
    scheduler
        .add_book_eviction_handler(move |ids| {
            sink.lock().unwrap().push(ids.to_vec());
        })
        .await;

    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let pdf_hash = upload_bytes(&library, &pdf_bytes).await;
    let book_a = add_book_returning_id(&library, "Book A", &epub_hash).await;
    let book_b = add_book_returning_id(&library, "Book B", &pdf_hash).await;
    let group_id = Uuid::now_v7().to_string();
    library
        .group_command_service()
        .execute(GroupCommand::Create {
            id: group_id.clone(),
            name: "Shelf".into(),
            parent_id: None,
        })
        .await
        .unwrap();
    library
        .book_command_service()
        .execute(BookCommand::MoveToGroup {
            book_ids: vec![book_b.clone()],
            group_id: Some(group_id.clone()),
        })
        .await
        .unwrap();
    scheduler.sync_pending_invalidations().await;
    assert!(evicted_batches.lock().unwrap().is_empty());

    // Book archive & restore & purge.
    library
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![book_a.clone()],
        })
        .await
        .unwrap();
    scheduler.sync_pending_invalidations().await;
    assert_eq!(*evicted_batches.lock().unwrap(), vec![vec![book_a.clone()]]);

    evicted_batches.lock().unwrap().clear();
    library
        .book_command_service()
        .execute(BookCommand::Restore { id: book_a.clone() })
        .await
        .unwrap();
    scheduler.sync_pending_invalidations().await;
    assert!(
        evicted_batches.lock().unwrap().is_empty(),
        "BookRestored must not fire eviction"
    );

    library
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![book_a.clone()],
        })
        .await
        .unwrap();
    library
        .book_command_service()
        .execute(BookCommand::PurgeArchived {
            ids: vec![book_a.clone()],
        })
        .await
        .unwrap();
    scheduler.sync_pending_invalidations().await;
    assert_eq!(
        *evicted_batches.lock().unwrap(),
        vec![vec![book_a.clone()], vec![book_a]]
    );

    // Group archive & restore & purge.
    evicted_batches.lock().unwrap().clear();
    library
        .group_command_service()
        .execute(GroupCommand::Archive {
            id: group_id.clone(),
        })
        .await
        .unwrap();
    scheduler.sync_pending_invalidations().await;
    assert_eq!(*evicted_batches.lock().unwrap(), vec![vec![book_b.clone()]]);

    evicted_batches.lock().unwrap().clear();
    library
        .group_command_service()
        .execute(GroupCommand::Restore {
            id: group_id.clone(),
        })
        .await
        .unwrap();
    scheduler.sync_pending_invalidations().await;
    assert!(
        evicted_batches.lock().unwrap().is_empty(),
        "GroupRestored must not fire eviction"
    );

    library
        .group_command_service()
        .execute(GroupCommand::Archive {
            id: group_id.clone(),
        })
        .await
        .unwrap();
    library
        .group_command_service()
        .execute(GroupCommand::PurgeArchived {
            ids: vec![group_id],
        })
        .await
        .unwrap();
    scheduler.sync_pending_invalidations().await;
    assert_eq!(
        *evicted_batches.lock().unwrap(),
        vec![vec![book_b.clone()], vec![book_b]]
    );

    scheduler.shutdown().await;
    drop(library);
}
