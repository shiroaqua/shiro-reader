#![cfg(test)]

mod support;

use std::{
    collections::HashMap, io::Cursor, num::NonZeroUsize, path::Path, sync::Arc, time::Duration,
};

use shiro_book_container::CommittedCasToken;
use shiro_client_engine::{
    BookEvictionHandler, BookEvictionNotice, BookEvictionReason, LocalCasStore, RegionKind,
    SqliteDriverConfig, WalCheckpointReport, WorkspaceHandle,
    dag::{LocalWriteClockInput, LocalWriteOutcome, submit_single_tx_fanout},
    default_client_runtime_config, map_footprint_to_regions,
};
use shiro_domain::{
    BookAuthor, BookId, BookLanguage, BookProgression, BookSubtitle, BookTitle, BookType,
    BookmarkId, BookmarkLabel, BookmarkLocator, CommandId, DeviceId, EpubPointCfi,
    EpubPointTarget, EpubRangeCfi, EpubResourcePath, FileSize, GroupId, GroupName,
    HighlightAppearance, HighlightColor, HighlightLocator, PageCount, SpanId, SpanQuote, TagColor,
    TagId, TagName, TagValueRule, Timestamp,
};
use shiro_protocol::{BookMetadataFieldPatch, LibraryCommand, NonZeroDuration, ValidatedRuntimeConfig};
use shiro_reader_client_lib::{
    dto::{ArchivedItemDto, HighlightStyleDto},
    library_scheduler::{
        AttachedEnginePool, LibraryRegion, LibrarySchedulerHandle, SharedWireFrame,
        WireDiffUpserts, WireLibraryRegionFrame, WireSnapshotData,
    },
};
use support::{recv_frame_timeout, smoke_cover_epub, smoke_pattern_pdf};
use tokio::sync::mpsc;
use uuid::Uuid;

fn test_driver_config() -> SqliteDriverConfig {
    SqliteDriverConfig {
        busy_timeout: NonZeroDuration::try_new(Duration::from_secs(5))
            .expect("non-zero busy timeout"),
        read_pool_max_connections: NonZeroUsize::new(4).expect("non-zero read pool size"),
    }
}

struct EngineSchedulerCtx {
    workspace: WorkspaceHandle,
    cas: LocalCasStore,
    cfg: ValidatedRuntimeConfig,
    device_id: DeviceId,
    now_ms: i64,
    dirty_tx: mpsc::Sender<Vec<RegionKind>>,
    _eviction_rx: shiro_client_engine::BookEvictionReceiver,
}

impl EngineSchedulerCtx {
    async fn open(root: &Path) -> (Self, LibrarySchedulerHandle) {
        let workspace = WorkspaceHandle::open_local(&root.join("workspaces"), &test_driver_config())
            .await
            .expect("open local workspace");
        let cas = LocalCasStore::open_or_create(
            root.join("cas"),
            root.join("staging"),
            root.join("covers"),
        )
        .expect("open local cas store");
        let cfg = default_client_runtime_config().expect("default client runtime config");
        let (dirty_tx, dirty_regions_rx) = mpsc::channel(64);
        let (eviction, eviction_rx) = BookEvictionHandler::bounded_channel(
            NonZeroUsize::new(64).expect("non-zero eviction capacity"),
        );
        let scheduler = LibrarySchedulerHandle::with_coalesce_window(
            None,
            cfg.ui_diff_coalesce_window(),
        );
        let attached = AttachedEnginePool {
            read_pool: workspace.read_pool().clone(),
            cfg: cfg.clone(),
            dirty_regions_rx,
            eviction,
        };
        scheduler.attach_engine_pool(attached).await;
        let ctx = Self {
            workspace,
            cas,
            cfg,
            device_id: DeviceId::from_uuid(Uuid::now_v7()),
            now_ms: 1_700_000_000_000,
            dirty_tx,
            _eviction_rx: eviction_rx,
        };
        (ctx, scheduler)
    }

    fn next_clock(&mut self) -> LocalWriteClockInput {
        self.now_ms += 1;
        LocalWriteClockInput {
            local_device_id: self.device_id,
            local_now_ms: Timestamp::from_millis(self.now_ms),
        }
    }

    fn import_bytes(&self, book_type: BookType, bytes: &[u8]) -> CommittedCasToken {
        let size = FileSize::try_new(bytes.len() as u64).expect("non-empty book payload");
        let mut reader = Cursor::new(bytes);
        self.cas
            .import_payload_fsync(book_type, size, &mut reader)
            .expect("import payload into local CAS")
    }

    async fn dispatch_outcome(
        &self,
        scheduler: &LibrarySchedulerHandle,
        outcome: &LocalWriteOutcome,
    ) {
        let regions = map_footprint_to_regions(&outcome.affected_footprint);
        if !regions.is_empty() {
            let _ = self.dirty_tx.send(regions).await;
        }
        if let Some(notice) = outcome.eviction_notice.clone() {
            scheduler.notify_book_eviction(notice).await;
        }
    }

    async fn execute(
        &mut self,
        scheduler: &LibrarySchedulerHandle,
        command: LibraryCommand,
    ) -> LocalWriteOutcome {
        let clock = self.next_clock();
        let command_id = CommandId::from_uuid(Uuid::now_v7());
        let mut tx = self
            .workspace
            .write_db_mut()
            .begin_local_write_tx()
            .await
            .expect("begin local write tx");
        let outcome = shiro_client_engine::dag::submit_local_command(
            &mut tx,
            self.cas.registry(),
            &self.cfg,
            clock,
            command_id,
            command,
        )
        .await
        .expect("submit local command");
        tx.commit().await.expect("commit local write tx");
        self.dispatch_outcome(scheduler, &outcome).await;
        outcome
    }

    async fn execute_fanout(
        &mut self,
        scheduler: &LibrarySchedulerHandle,
        commands: Vec<LibraryCommand>,
    ) -> LocalWriteOutcome {
        let clock = self.next_clock();
        let batch = commands
            .into_iter()
            .map(|cmd| (CommandId::from_uuid(Uuid::now_v7()), cmd))
            .collect();
        let mut tx = self
            .workspace
            .write_db_mut()
            .begin_local_write_tx()
            .await
            .expect("begin local write tx");
        let outcome = submit_single_tx_fanout(
            &mut tx,
            self.cas.registry(),
            &self.cfg,
            clock,
            batch,
        )
        .await
        .expect("submit single-tx fanout");
        tx.commit().await.expect("commit local write tx");
        self.dispatch_outcome(scheduler, &outcome).await;
        outcome
    }

    async fn add_book(
        &mut self,
        scheduler: &LibrarySchedulerHandle,
        title: impl Into<String>,
        token: CommittedCasToken,
        page_count: u32,
    ) -> BookId {
        let book_id = BookId::from_uuid(Uuid::now_v7());
        self.execute(
            scheduler,
            LibraryCommand::AddBook {
                book_id,
                file_hash: token.content_hash(),
                book_type: token.book_type(),
                file_size: token.payload_size(),
                page_count: PageCount::new(page_count),
                title: BookTitle::parse(title.into()).expect("valid book title"),
                group_id: None,
            },
        )
        .await;
        book_id
    }

    async fn create_tag(
        &mut self,
        scheduler: &LibrarySchedulerHandle,
        name: impl Into<String>,
        parent_id: Option<TagId>,
        color: impl Into<String>,
    ) -> TagId {
        let tag_id = TagId::from_uuid(Uuid::now_v7());
        self.execute(
            scheduler,
            LibraryCommand::CreateTag {
                tag_id,
                name: TagName::parse(name.into()).expect("valid tag name"),
                parent_id,
                color: TagColor::parse(color.into()).expect("valid tag color"),
                value_rule: TagValueRule::FlagOnly,
            },
        )
        .await;
        tag_id
    }

    async fn close_and_checkpoint(self) -> WalCheckpointReport {
        self.workspace
            .close_and_checkpoint()
            .await
            .expect("close_and_checkpoint must succeed cleanly after detach_engine_pool")
    }
}

async fn assert_no_frame(rx: &mut mpsc::Receiver<SharedWireFrame>, wait: Duration) {
    if let Ok(Some(unexpected)) = tokio::time::timeout(wait, rx.recv()).await {
        panic!("expected no frame within {wait:?}, but got {unexpected:?}");
    }
}

#[tokio::test]
async fn all_eight_regions_emit_initial_snapshots_and_coalesced_updates() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();

    let (mut ctx, scheduler) = EngineSchedulerCtx::open(dir.path()).await;

    // Unsubscribed writes perform zero projection queries and allocate zero caches.
    let epub_token = ctx.import_bytes(BookType::Epub, &epub_bytes);
    let pdf_token = ctx.import_bytes(BookType::Pdf, &pdf_bytes);
    let stats_before_sub = scheduler.diagnostics().await.unwrap();
    assert_eq!(stats_before_sub.cached_regions, 0);
    assert_eq!(stats_before_sub.dirty_regions, 0);
    assert_eq!(stats_before_sub.projection_queries, 0);

    let book_id = ctx.add_book(&scheduler, "Initial EPUB", epub_token, 12).await;
    let book_id_str = book_id.as_uuid().to_string();

    let stats_still_unsubscribed = scheduler.diagnostics().await.unwrap();
    assert_eq!(stats_still_unsubscribed.projection_queries, 0);
    assert_eq!(stats_still_unsubscribed.cached_regions, 0);

    let mut rx_shelf = scheduler.connect_memory_channel("shelf").await;
    let mut rx_archived = scheduler.connect_memory_channel("archived").await;
    let mut rx_groups = scheduler.connect_memory_channel("groups").await;
    let mut rx_tags = scheduler.connect_memory_channel("tags").await;
    let mut rx_tag_idx = scheduler.connect_memory_channel("tag-idx").await;
    let mut rx_detail = scheduler.connect_memory_channel("detail").await;
    let mut rx_bookmarks = scheduler.connect_memory_channel("bookmarks").await;
    let mut rx_highlights = scheduler.connect_memory_channel("highlights").await;

    scheduler.subscribe("shelf", LibraryRegion::Bookshelf).await;
    scheduler
        .subscribe("archived", LibraryRegion::ArchivedItems)
        .await;
    scheduler
        .subscribe("groups", LibraryRegion::GroupTree)
        .await;
    scheduler.subscribe("tags", LibraryRegion::TagTree).await;
    scheduler
        .subscribe("tag-idx", LibraryRegion::BookshelfTagIndex)
        .await;
    scheduler
        .subscribe("detail", LibraryRegion::BookDetail { book_id })
        .await;
    scheduler
        .subscribe("bookmarks", LibraryRegion::BookBookmarks { book_id })
        .await;
    scheduler
        .subscribe("highlights", LibraryRegion::BookHighlights { book_id })
        .await;

    // 1. Verify atomic initial snapshots (rev = 1) across all 8 RegionStores.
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
    match &*recv_frame_timeout(&mut rx_groups).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 1,
            data: WireSnapshotData::GroupTree(groups),
            ..
        } => assert!(groups.is_empty()),
        other => panic!("unexpected group tree snapshot: {other:?}"),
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
    let tag_id = ctx.create_tag(&scheduler, "SciFi", None, "#123456").await;
    let tag_id_str = tag_id.as_uuid().to_string();
    match &*recv_frame_timeout(&mut rx_tags).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::TagTree(nodes),
            ..
        } => {
            assert_eq!(nodes.len(), 1);
            assert_eq!(nodes[0].tag.id, tag_id_str);
            assert_eq!(nodes[0].tag.name, "SciFi");
        }
        other => panic!("unexpected tag tree update: {other:?}"),
    }

    ctx.execute(
        &scheduler,
        LibraryCommand::RenameTag {
            tag_id,
            name: TagName::parse("HardSciFi".into()).unwrap(),
        },
    )
    .await;
    match &*recv_frame_timeout(&mut rx_tags).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 3,
            data: WireSnapshotData::TagTree(nodes),
            ..
        } => assert_eq!(nodes[0].tag.name, "HardSciFi"),
        other => panic!("unexpected tag rename snapshot: {other:?}"),
    }

    ctx.execute(
        &scheduler,
        LibraryCommand::AttachBookTag {
            book_id,
            tag_id,
            value: None,
        },
    )
    .await;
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
            assert_eq!(upserts[0].tags[0].tag_id, tag_id_str);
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
    ctx.execute(&scheduler, LibraryCommand::DetachBookTag { book_id, tag_id })
        .await;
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

    // 3. SetBookMetadata updates BookDetail and advances Book.updated_at on Bookshelf (Rule G-5(3) / Row 3).
    ctx.execute_fanout(
        &scheduler,
        vec![
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Subtitle(Some(
                    BookSubtitle::parse("Revised Edition".into()).unwrap(),
                )),
            },
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Authors(vec![
                    BookAuthor::parse("Author A".into()).unwrap(),
                ]),
            },
            LibraryCommand::SetBookMetadata {
                book_id,
                patch: BookMetadataFieldPatch::Language(Some(
                    BookLanguage::parse("en".into()).unwrap(),
                )),
            },
        ],
    )
    .await;
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 4,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert_eq!(detail.metadata.subtitle.as_deref(), Some("Revised Edition")),
        other => panic!("unexpected book detail metadata snapshot: {other:?}"),
    }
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
            assert_eq!(upserts[0].id, book_id_str);
        }
        other => panic!("unexpected bookshelf metadata updated_at diff: {other:?}"),
    }
    assert_no_frame(&mut rx_shelf, Duration::from_millis(30)).await;

    // 4. Bookmarks & Highlights diffs (add -> modify -> remove).
    let bm_id = BookmarkId::from_uuid(Uuid::now_v7());
    let bm_id_str = bm_id.as_uuid().to_string();
    ctx.execute(
        &scheduler,
        LibraryCommand::AddBookmark {
            bookmark_id: bm_id,
            book_id,
            locator: BookmarkLocator::Epub {
                resource_path: EpubResourcePath::parse("OEBPS/ch1.xhtml".into()).unwrap(),
                fragment: None,
                target: EpubPointTarget::Cfi(
                    EpubPointCfi::parse("epubcfi(/6/4!/4/2:0)".into()).unwrap(),
                ),
            },
            progression: Some(BookProgression::try_new(0.25).unwrap()),
            label: Some(BookmarkLabel::parse("Intro".into()).unwrap()),
        },
    )
    .await;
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
            assert_eq!(upserts[0].id, bm_id_str);
            assert_eq!(upserts[0].label.as_deref(), Some("Intro"));
        }
        other => panic!("unexpected bookmark add diff: {other:?}"),
    }

    ctx.execute(
        &scheduler,
        LibraryCommand::UpdateBookmarkLabel {
            book_id,
            bookmark_id: bm_id,
            label: Some(BookmarkLabel::parse("Prologue".into()).unwrap()),
        },
    )
    .await;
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

    ctx.execute(
        &scheduler,
        LibraryCommand::DeleteBookmark {
            book_id,
            bookmark_id: bm_id,
        },
    )
    .await;
    match &*recv_frame_timeout(&mut rx_bookmarks).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::BookBookmarks(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![bm_id_str]);
        }
        other => panic!("unexpected bookmark remove diff: {other:?}"),
    }

    let span_id = SpanId::from_uuid(Uuid::now_v7());
    let span_id_str = span_id.as_uuid().to_string();
    ctx.execute(
        &scheduler,
        LibraryCommand::AddBookSpan {
            span_id,
            book_id,
            locator: HighlightLocator::Epub {
                resource_path: EpubResourcePath::parse("OEBPS/ch1.xhtml".into()).unwrap(),
                range_cfi: EpubRangeCfi::parse("epubcfi(/6/4[ch1]!/4/2,/1:0,/3:15)".into())
                    .unwrap(),
            },
            progression: Some(BookProgression::try_new(0.3).unwrap()),
            quote: SpanQuote::parse("Opening quote".into()).unwrap(),
            appearance: HighlightAppearance::Highlight {
                color: HighlightColor::parse("#ffeb3b".into()).unwrap(),
            },
        },
    )
    .await;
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
            assert_eq!(upserts[0].id, span_id_str);
        }
        other => panic!("unexpected highlight add diff: {other:?}"),
    }

    ctx.execute(
        &scheduler,
        LibraryCommand::RestyleBookSpan {
            book_id,
            span_id,
            appearance: HighlightAppearance::Underline {
                color: HighlightColor::parse("#4caf50".into()).unwrap(),
            },
        },
    )
    .await;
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

    ctx.execute(&scheduler, LibraryCommand::DeleteBookSpan { book_id, span_id })
        .await;
    match &*recv_frame_timeout(&mut rx_highlights).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::BookHighlights(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![span_id_str]);
        }
        other => panic!("unexpected highlight remove diff: {other:?}"),
    }

    // 5. Add a second book, archive it, then delete it to verify Bookshelf & ArchivedItems diffs.
    let pdf_book_id = ctx.add_book(&scheduler, "Temp PDF", pdf_token, 4).await;
    let pdf_book_id_str = pdf_book_id.as_uuid().to_string();
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(removed.is_empty());
            assert_eq!(upserts.len(), 1);
            assert_eq!(upserts[0].id, pdf_book_id_str);
        }
        other => panic!("unexpected bookshelf add diff: {other:?}"),
    }

    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveBook {
            book_id: pdf_book_id,
            archived: true,
        },
    )
    .await;
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 3,
            rev: 4,
            upserts: WireDiffUpserts::Bookshelf(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![pdf_book_id_str.clone()]);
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
            assert_eq!(archived.book.id, pdf_book_id_str);
        }
        other => panic!("unexpected archived items diff: {other:?}"),
    }

    ctx.execute(
        &scheduler,
        LibraryCommand::DeleteBook {
            book_id: pdf_book_id,
        },
    )
    .await;
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::ArchivedItems(upserts),
            removed,
            ..
        } => {
            assert!(upserts.is_empty());
            assert_eq!(removed, &vec![format!("book:{pdf_book_id_str}")]);
        }
        other => panic!("unexpected archived items delete diff: {other:?}"),
    }

    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _ = ctx.close_and_checkpoint().await;
}

#[tokio::test]
async fn rapid_writes_within_coalesce_window_coalesce_into_single_diff_and_monotonic_revs() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();

    let (mut ctx, scheduler) = EngineSchedulerCtx::open(dir.path()).await;
    let epub_token = ctx.import_bytes(BookType::Epub, &epub_bytes);
    let pdf_token = ctx.import_bytes(BookType::Pdf, &pdf_bytes);

    let mut rx = scheduler.connect_memory_channel("main").await;
    scheduler.subscribe("main", LibraryRegion::Bookshelf).await;

    let first = recv_frame_timeout(&mut rx).await;
    assert_eq!(first.0.rev(), 1);
    assert!(first.0.is_snapshot());

    let queries_before = scheduler.diagnostics().await.unwrap().projection_queries;

    // Issue 3 consecutive mutations back-to-back inside UI_DIFF_COALESCE_WINDOW.
    let id_a = ctx.add_book(&scheduler, "Draft A", epub_token, 10).await;
    let id_b = ctx.add_book(&scheduler, "Draft B", pdf_token, 5).await;
    ctx.execute(
        &scheduler,
        LibraryCommand::SetBookTitle {
            book_id: id_a,
            title: BookTitle::parse("Final A".into()).unwrap(),
        },
    )
    .await;

    let id_a_str = id_a.as_uuid().to_string();
    let id_b_str = id_b.as_uuid().to_string();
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
            let by_id: HashMap<_, _> = upserts
                .iter()
                .map(|b| (b.id.as_str(), b.title.as_str()))
                .collect();
            assert_eq!(by_id.get(id_a_str.as_str()), Some(&"Final A"));
            assert_eq!(by_id.get(id_b_str.as_str()), Some(&"Draft B"));
        }
        other => panic!("expected coalesced KeyedDiff(1 -> 2), got {other:?}"),
    }

    let settle_wait = ctx.cfg.ui_diff_coalesce_window() + Duration::from_millis(15);
    assert_no_frame(&mut rx, settle_wait).await;
    let after_stats = scheduler.diagnostics().await.unwrap();
    assert_eq!(
        after_stats.projection_queries - queries_before,
        1,
        "multiple writes within UI_DIFF_COALESCE_WINDOW must trigger only a single SQLite projection query"
    );

    // Subsequent write advances monotonically 2 -> 3.
    ctx.execute(
        &scheduler,
        LibraryCommand::SetBookTitle {
            book_id: id_b,
            title: BookTitle::parse("Final B".into()).unwrap(),
        },
    )
    .await;

    let next_diff = recv_frame_timeout(&mut rx).await;
    assert_eq!(next_diff.0.base_rev(), Some(2));
    assert_eq!(next_diff.0.rev(), 3);

    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _ = ctx.close_and_checkpoint().await;
}

#[tokio::test]
async fn multi_session_warm_cache_hit_and_zero_copy_arc_frame_broadcast() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();

    let (mut ctx, scheduler) = EngineSchedulerCtx::open(dir.path()).await;
    let epub_token = ctx.import_bytes(BookType::Epub, &epub_bytes);

    let mut rx_main = scheduler.connect_memory_channel("main").await;
    let mut rx_reader = scheduler.connect_memory_channel("reader-1").await;

    // Session 1 subscribes -> populates cache via 1 SQL query.
    scheduler.subscribe("main", LibraryRegion::Bookshelf).await;
    let snap_main = recv_frame_timeout(&mut rx_main).await;
    assert_eq!(snap_main.0.rev(), 1);
    assert!(snap_main.0.is_snapshot());
    assert_eq!(scheduler.diagnostics().await.unwrap().projection_queries, 1);

    // Session 2 subscribes while non-dirty -> hits in-memory cache with 0 SQL queries.
    scheduler
        .subscribe("reader-1", LibraryRegion::Bookshelf)
        .await;
    let snap_reader = recv_frame_timeout(&mut rx_reader).await;
    assert_eq!(snap_reader.0.rev(), 1);
    assert!(snap_reader.0.is_snapshot());
    assert_eq!(
        scheduler.diagnostics().await.unwrap().projection_queries,
        1,
        "warm non-dirty subscribe must serve snapshot from memory with zero SQL queries"
    );

    // Idempotent re-subscribe on an already-subscribed session re-pushes Snapshot with zero SQL queries.
    scheduler.subscribe("main", LibraryRegion::Bookshelf).await;
    let resync_snap = recv_frame_timeout(&mut rx_main).await;
    assert_eq!(resync_snap.0.rev(), 1);
    assert!(resync_snap.0.is_snapshot());
    assert_eq!(scheduler.diagnostics().await.unwrap().projection_queries, 1);

    // Single write broadcasts the exact same Arc<WireLibraryRegionFrame> to both sessions via 1 SQL query.
    let _book_id = ctx
        .add_book(&scheduler, "Shared Broadcast Book", epub_token, 8)
        .await;
    let diff_main = recv_frame_timeout(&mut rx_main).await;
    let diff_reader = recv_frame_timeout(&mut rx_reader).await;
    assert_eq!(diff_main.0.base_rev(), Some(1));
    assert_eq!(diff_main.0.rev(), 2);
    assert!(
        Arc::ptr_eq(&diff_main.0, &diff_reader.0),
        "broadcast frame must be shared via Arc<WireLibraryRegionFrame> across sessions without deep cloning"
    );
    assert_eq!(scheduler.diagnostics().await.unwrap().projection_queries, 2);

    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _ = ctx.close_and_checkpoint().await;
}

#[tokio::test]
async fn subscribe_during_dirty_window_early_flushes_without_base_rev_gap() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();

    let (mut ctx, scheduler) = EngineSchedulerCtx::open(dir.path()).await;
    let epub_token = ctx.import_bytes(BookType::Epub, &epub_bytes);
    let pdf_token = ctx.import_bytes(BookType::Pdf, &pdf_bytes);

    let mut rx_a = scheduler.connect_memory_channel("session-a").await;
    let mut rx_b = scheduler.connect_memory_channel("session-b").await;

    scheduler
        .subscribe("session-a", LibraryRegion::Bookshelf)
        .await;
    let snap_a = recv_frame_timeout(&mut rx_a).await;
    assert_eq!(snap_a.0.rev(), 1);

    // Trigger a write entering the dirty coalescing window, then immediately subscribe Session B.
    let book1_id = ctx
        .add_book(&scheduler, "Dirty Window Book 1", epub_token, 12)
        .await;
    let book1_id_str = book1_id.as_uuid().to_string();
    scheduler
        .subscribe("session-b", LibraryRegion::Bookshelf)
        .await;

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
            assert_eq!(upserts[0].id, book1_id_str);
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
            assert_eq!(books[0].id, book1_id_str);
        }
        other => panic!("expected early-flushed Snapshot(rev = 2) for session B, got {other:?}"),
    }

    // Original coalescing timer must NOT fire a duplicate flush afterwards.
    assert_no_frame(
        &mut rx_a,
        ctx.cfg.ui_diff_coalesce_window() + Duration::from_millis(15),
    )
    .await;
    assert_no_frame(&mut rx_b, Duration::from_millis(5)).await;

    // Next write smoothly advances both Session A and Session B from base_rev: 2 -> rev: 3.
    let book2_id = ctx
        .add_book(&scheduler, "Dirty Window Book 2", pdf_token, 6)
        .await;
    let book2_id_str = book2_id.as_uuid().to_string();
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
            assert_eq!(upserts[0].id, book2_id_str);
        }
        other => panic!("expected seamless KeyedDiff(2 -> 3), got {other:?}"),
    }

    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _ = ctx.close_and_checkpoint().await;
}

#[tokio::test]
async fn undefine_tag_cascade_refreshes_tag_tree_tag_index_and_active_book_details() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();

    let (mut ctx, scheduler) = EngineSchedulerCtx::open(dir.path()).await;
    let epub_token = ctx.import_bytes(BookType::Epub, &epub_bytes);
    let book_id = ctx.add_book(&scheduler, "Tagged Book", epub_token, 10).await;
    let book_id_str = book_id.as_uuid().to_string();
    let tag_id = ctx
        .create_tag(&scheduler, "CascadeTag", None, "#abcdef")
        .await;

    ctx.execute(
        &scheduler,
        LibraryCommand::AttachBookTag {
            book_id,
            tag_id,
            value: None,
        },
    )
    .await;

    let mut rx_tree = scheduler.connect_memory_channel("tree").await;
    let mut rx_idx = scheduler.connect_memory_channel("idx").await;
    let mut rx_detail = scheduler.connect_memory_channel("detail").await;

    scheduler.subscribe("tree", LibraryRegion::TagTree).await;
    scheduler
        .subscribe("idx", LibraryRegion::BookshelfTagIndex)
        .await;
    scheduler
        .subscribe("detail", LibraryRegion::BookDetail { book_id })
        .await;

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

    // DeleteTag cascades book-tag bindings and refreshes TagTree, BookshelfTagIndex, and BookDetail.
    ctx.execute(&scheduler, LibraryCommand::DeleteTag { tag_id })
        .await;

    match &*recv_frame_timeout(&mut rx_tree).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::TagTree(nodes),
            ..
        } => assert!(nodes.is_empty()),
        other => panic!("unexpected tag tree after delete: {other:?}"),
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
        other => panic!("unexpected tag index diff after delete: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert!(detail.tags.is_empty()),
        other => panic!("unexpected book detail after delete: {other:?}"),
    }

    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _ = ctx.close_and_checkpoint().await;
}

#[tokio::test]
async fn cache_evicts_immediately_on_zero_subscribers_or_disconnect_and_wal_checkpoints_after_detach()
{
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();

    let (mut ctx, scheduler) = EngineSchedulerCtx::open(dir.path()).await;
    let epub_token = ctx.import_bytes(BookType::Epub, &epub_bytes);
    let pdf_token = ctx.import_bytes(BookType::Pdf, &pdf_bytes);
    let book1_id = ctx.add_book(&scheduler, "Book One", epub_token, 10).await;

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
    ctx.execute(
        &scheduler,
        LibraryCommand::SetBookTitle {
            book_id: book1_id,
            title: BookTitle::parse("Book One Renamed".into()).unwrap(),
        },
    )
    .await;
    assert_eq!(recv_frame_timeout(&mut rx_a).await.0.rev(), 2);
    assert_eq!(recv_frame_timeout(&mut rx_b).await.0.rev(), 2);

    // Unsubscribe win-a: win-b remains subscribed so cache stays alive (cached_regions == 1).
    scheduler
        .unsubscribe("win-a", LibraryRegion::Bookshelf)
        .await;
    assert_eq!(scheduler.diagnostics().await.unwrap().cached_regions, 1);

    // Disconnect win-b: subscriber count hits 0 -> cache immediately evicted.
    scheduler.remove_window_and_wait("win-b").await;
    let stats_evicted = scheduler.diagnostics().await.unwrap();
    assert_eq!(stats_evicted.cached_regions, 0);
    assert_eq!(stats_evicted.subscribed_regions, 0);
    assert_eq!(stats_evicted.dirty_regions, 0);
    let queries_at_evict = stats_evicted.projection_queries;

    // Writes while zero subscribers exist perform zero projection queries.
    let _book2_id = ctx
        .add_book(&scheduler, "Book Two While Unsubscribed", pdf_token, 6)
        .await;
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(
        scheduler.diagnostics().await.unwrap().projection_queries,
        queries_at_evict
    );

    // Re-subscribing win-a starts cleanly from a fresh Snapshot at rev == 1 with both books.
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

    // Detaching drains all attached ClientReadPool clones so WorkspaceHandle::close_and_checkpoint
    // completes its DrainedSqlitePath + WAL checkpoint cleanly.
    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _report = ctx.close_and_checkpoint().await;

    let reopened =
        WorkspaceHandle::open_local(&dir.path().join("workspaces"), &test_driver_config())
            .await
            .unwrap();
    let mut read_handle = reopened.read_pool().checkout();
    let mut read_tx = read_handle.begin_read_tx().await.unwrap();
    let persisted = read_tx.select_bookshelf_cards(false).await.unwrap();
    read_tx.finish().await.unwrap();
    assert_eq!(persisted.len(), 2);
    let _ = reopened.close_and_checkpoint().await.unwrap();
}

#[tokio::test]
async fn group_tree_and_archived_items_derive_effective_archived_across_ancestor_chain() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let (mut ctx, scheduler) = EngineSchedulerCtx::open(dir.path()).await;
    let epub_token = ctx.import_bytes(BookType::Epub, &epub_bytes);
    let book_id = ctx.add_book(&scheduler, "Grouped EPUB", epub_token, 12).await;
    let book_id_str = book_id.as_uuid().to_string();

    let mut rx_groups = scheduler.connect_memory_channel("groups").await;
    let mut rx_shelf = scheduler.connect_memory_channel("shelf").await;
    let mut rx_archived = scheduler.connect_memory_channel("archived").await;
    let mut rx_detail = scheduler.connect_memory_channel("detail").await;

    scheduler
        .subscribe("groups", LibraryRegion::GroupTree)
        .await;
    scheduler.subscribe("shelf", LibraryRegion::Bookshelf).await;
    scheduler
        .subscribe("archived", LibraryRegion::ArchivedItems)
        .await;
    scheduler
        .subscribe("detail", LibraryRegion::BookDetail { book_id })
        .await;

    let _ = recv_frame_timeout(&mut rx_groups).await;
    let _ = recv_frame_timeout(&mut rx_shelf).await;
    let _ = recv_frame_timeout(&mut rx_archived).await;
    let _ = recv_frame_timeout(&mut rx_detail).await;

    // 1. Create + Rename group -> GroupTree emits snapshot updates.
    let g1_id = GroupId::from_uuid(Uuid::now_v7());
    let g1_id_str = g1_id.as_uuid().to_string();
    ctx.execute(
        &scheduler,
        LibraryCommand::CreateGroup {
            group_id: g1_id,
            name: GroupName::parse("Root Group".into()).unwrap(),
            parent_id: None,
        },
    )
    .await;
    match &*recv_frame_timeout(&mut rx_groups).await.0 {
        WireLibraryRegionFrame::Snapshot {
            rev: 2,
            data: WireSnapshotData::GroupTree(nodes),
            ..
        } => {
            assert_eq!(nodes.len(), 1);
            assert_eq!(nodes[0].group.id, g1_id_str);
        }
        other => panic!("unexpected GroupTree after create: {other:?}"),
    }

    let g2_id = GroupId::from_uuid(Uuid::now_v7());
    let g2_id_str = g2_id.as_uuid().to_string();
    ctx.execute(
        &scheduler,
        LibraryCommand::CreateGroup {
            group_id: g2_id,
            name: GroupName::parse("Child Group".into()).unwrap(),
            parent_id: Some(g1_id),
        },
    )
    .await;
    let _ = recv_frame_timeout(&mut rx_groups).await;

    ctx.execute(
        &scheduler,
        LibraryCommand::RenameGroup {
            group_id: g2_id,
            name: GroupName::parse("Child Renamed".into()).unwrap(),
        },
    )
    .await;
    let _ = recv_frame_timeout(&mut rx_groups).await;

    // 2. Move book into g2 -> Bookshelf KeyedDiff & BookDetail Snapshot carry group_id.
    ctx.execute(
        &scheduler,
        LibraryCommand::MoveBook {
            book_id,
            group_id: Some(g2_id),
        },
    )
    .await;
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::Bookshelf(items),
            ..
        } => assert_eq!(items[0].group_id.as_deref(), Some(g2_id_str.as_str())),
        other => panic!("unexpected Bookshelf after move_book: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert_eq!(detail.group_id.as_deref(), Some(g2_id_str.as_str())),
        other => panic!("unexpected BookDetail after move_book: {other:?}"),
    }

    // 3. Single-Tx Fan-out dissolve of g2 (evacuate book to g1 + delete empty g2).
    ctx.execute_fanout(
        &scheduler,
        vec![
            LibraryCommand::MoveBook {
                book_id,
                group_id: Some(g1_id),
            },
            LibraryCommand::DeleteGroup { group_id: g2_id },
        ],
    )
    .await;
    match &*recv_frame_timeout(&mut rx_groups).await.0 {
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::GroupTree(nodes),
            ..
        } => {
            assert_eq!(nodes.len(), 1);
            assert!(nodes[0].children.is_empty());
        }
        other => panic!("unexpected GroupTree after dissolve fan-out: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::Bookshelf(items),
            ..
        } => assert_eq!(items[0].group_id.as_deref(), Some(g1_id_str.as_str())),
        other => panic!("unexpected Bookshelf after dissolve fan-out: {other:?}"),
    }
    match &*recv_frame_timeout(&mut rx_detail).await.0 {
        WireLibraryRegionFrame::Snapshot {
            data: WireSnapshotData::BookDetail(Some(detail)),
            ..
        } => assert_eq!(detail.group_id.as_deref(), Some(g1_id_str.as_str())),
        other => panic!("unexpected BookDetail after dissolve fan-out: {other:?}"),
    }

    // 4. Rule G-9(2): Archive g1 -> effective_archived hides book from Bookshelf & BookDetail.
    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveGroup {
            group_id: g1_id,
            archived: true,
        },
    )
    .await;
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
                ArchivedItemDto::Group(g) if g.id == g1_id_str && g.book_count == 1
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

    // 5. Restore g1 -> book immediately becomes non-archived via live ancestor-chain derivation.
    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveGroup {
            group_id: g1_id,
            archived: false,
        },
    )
    .await;
    let _ = recv_frame_timeout(&mut rx_groups).await;
    let _ = recv_frame_timeout(&mut rx_shelf).await;
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::ArchivedItems(items),
            removed,
            ..
        } => {
            assert!(items.is_empty());
            assert_eq!(removed, &vec![format!("group:{g1_id_str}")]);
        }
        other => panic!("unexpected ArchivedItems after restore_group: {other:?}"),
    }
    let _ = recv_frame_timeout(&mut rx_detail).await;

    // 6. Multi-level ancestor chain (g_outer -> g1 -> book): archiving g_outer derives
    //    effective_archived for book, then deleting g_outer subtree purges it cleanly.
    let g_outer_id = GroupId::from_uuid(Uuid::now_v7());
    let g_outer_id_str = g_outer_id.as_uuid().to_string();
    ctx.execute(
        &scheduler,
        LibraryCommand::CreateGroup {
            group_id: g_outer_id,
            name: GroupName::parse("Outer".into()).unwrap(),
            parent_id: None,
        },
    )
    .await;
    let _ = recv_frame_timeout(&mut rx_groups).await;

    ctx.execute(
        &scheduler,
        LibraryCommand::MoveGroup {
            group_id: g1_id,
            parent_id: Some(g_outer_id),
        },
    )
    .await;
    let _ = recv_frame_timeout(&mut rx_groups).await;

    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveGroup {
            group_id: g_outer_id,
            archived: true,
        },
    )
    .await;
    let _ = recv_frame_timeout(&mut rx_groups).await;
    match &*recv_frame_timeout(&mut rx_shelf).await.0 {
        WireLibraryRegionFrame::KeyedDiff { removed, .. } => {
            assert_eq!(removed, &vec![book_id_str]);
        }
        other => panic!("unexpected Bookshelf after ancestor archive: {other:?}"),
    }
    let _ = recv_frame_timeout(&mut rx_archived).await;
    let _ = recv_frame_timeout(&mut rx_detail).await;

    ctx.execute_fanout(
        &scheduler,
        vec![
            LibraryCommand::DeleteBook { book_id },
            LibraryCommand::DeleteGroup { group_id: g1_id },
            LibraryCommand::DeleteGroup {
                group_id: g_outer_id,
            },
        ],
    )
    .await;
    match &*recv_frame_timeout(&mut rx_archived).await.0 {
        WireLibraryRegionFrame::KeyedDiff {
            upserts: WireDiffUpserts::ArchivedItems(items),
            removed,
            ..
        } => {
            assert!(items.is_empty());
            assert_eq!(removed, &vec![format!("group:{g_outer_id_str}")]);
        }
        other => panic!("unexpected ArchivedItems after deleting archived subtree: {other:?}"),
    }

    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _ = ctx.close_and_checkpoint().await;
}

#[tokio::test]
async fn scheduler_book_eviction_notice_fires_only_on_archive_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = smoke_cover_epub();
    let pdf_bytes = smoke_pattern_pdf();
    let (mut ctx, scheduler) = EngineSchedulerCtx::open(dir.path()).await;

    let mut eviction_rx = scheduler.subscribe_book_evictions().await;
    let mut secondary_eviction_rx = scheduler.subscribe_book_evictions().await;

    let epub_token = ctx.import_bytes(BookType::Epub, &epub_bytes);
    let pdf_token = ctx.import_bytes(BookType::Pdf, &pdf_bytes);
    let book_a = ctx.add_book(&scheduler, "Book A", epub_token, 10).await;
    let book_b = ctx.add_book(&scheduler, "Book B", pdf_token, 6).await;
    let group_id = GroupId::from_uuid(Uuid::now_v7());
    ctx.execute(
        &scheduler,
        LibraryCommand::CreateGroup {
            group_id,
            name: GroupName::parse("Shelf".into()).unwrap(),
            parent_id: None,
        },
    )
    .await;
    ctx.execute(
        &scheduler,
        LibraryCommand::MoveBook {
            book_id: book_b,
            group_id: Some(group_id),
        },
    )
    .await;
    scheduler.sync_pending_invalidations().await;
    assert!(eviction_rx.try_recv().is_err());
    assert!(secondary_eviction_rx.try_recv().is_err());

    // Rule G-9(3): Book archive -> EffectivelyArchived notice; restore -> zero eviction; delete -> Deleted notice.
    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveBook {
            book_id: book_a,
            archived: true,
        },
    )
    .await;
    scheduler.sync_pending_invalidations().await;
    let notice: BookEvictionNotice = eviction_rx.recv().await.expect("archive eviction notice");
    let secondary_notice = secondary_eviction_rx
        .recv()
        .await
        .expect("secondary archive eviction notice");
    assert_eq!(notice.reason, BookEvictionReason::EffectivelyArchived);
    assert_eq!(notice.book_ids.iter().copied().collect::<Vec<_>>(), vec![book_a]);
    assert_eq!(secondary_notice, notice);

    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveBook {
            book_id: book_a,
            archived: false,
        },
    )
    .await;
    scheduler.sync_pending_invalidations().await;
    assert!(
        eviction_rx.try_recv().is_err(),
        "restoring a book must not fire eviction"
    );
    assert!(secondary_eviction_rx.try_recv().is_err());

    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveBook {
            book_id: book_a,
            archived: true,
        },
    )
    .await;
    ctx.execute(&scheduler, LibraryCommand::DeleteBook { book_id: book_a })
        .await;
    scheduler.sync_pending_invalidations().await;
    let archive_notice = eviction_rx.recv().await.expect("re-archive notice");
    let delete_notice = eviction_rx.recv().await.expect("delete notice");
    assert_eq!(archive_notice.reason, BookEvictionReason::EffectivelyArchived);
    assert_eq!(
        archive_notice.book_ids.iter().copied().collect::<Vec<_>>(),
        vec![book_a]
    );
    assert_eq!(delete_notice.reason, BookEvictionReason::UnsentCompacted);
    assert_eq!(
        delete_notice.book_ids.iter().copied().collect::<Vec<_>>(),
        vec![book_a]
    );
    assert_eq!(
        secondary_eviction_rx
            .recv()
            .await
            .expect("secondary re-archive notice"),
        archive_notice
    );
    assert_eq!(
        secondary_eviction_rx
            .recv()
            .await
            .expect("secondary delete notice"),
        delete_notice
    );

    // Group archive & restore & delete subtree.
    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveGroup {
            group_id,
            archived: true,
        },
    )
    .await;
    scheduler.sync_pending_invalidations().await;
    let group_archive_notice = eviction_rx.recv().await.expect("group archive notice");
    assert_eq!(
        group_archive_notice.reason,
        BookEvictionReason::EffectivelyArchived
    );
    assert_eq!(
        group_archive_notice.book_ids.iter().copied().collect::<Vec<_>>(),
        vec![book_b]
    );
    assert_eq!(
        secondary_eviction_rx
            .recv()
            .await
            .expect("secondary group archive notice"),
        group_archive_notice
    );

    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveGroup {
            group_id,
            archived: false,
        },
    )
    .await;
    scheduler.sync_pending_invalidations().await;
    assert!(
        eviction_rx.try_recv().is_err(),
        "restoring a group must not fire eviction"
    );
    assert!(secondary_eviction_rx.try_recv().is_err());

    ctx.execute(
        &scheduler,
        LibraryCommand::ArchiveGroup {
            group_id,
            archived: true,
        },
    )
    .await;
    ctx.execute_fanout(
        &scheduler,
        vec![
            LibraryCommand::DeleteBook { book_id: book_b },
            LibraryCommand::DeleteGroup { group_id },
        ],
    )
    .await;
    scheduler.sync_pending_invalidations().await;
    let group_rearchive_notice = eviction_rx.recv().await.expect("group re-archive notice");
    let group_delete_notice = eviction_rx.recv().await.expect("group delete notice");
    assert_eq!(
        group_rearchive_notice.reason,
        BookEvictionReason::EffectivelyArchived
    );
    assert_eq!(
        group_rearchive_notice.book_ids.iter().copied().collect::<Vec<_>>(),
        vec![book_b]
    );
    assert_eq!(
        group_delete_notice.reason,
        BookEvictionReason::UnsentCompacted
    );
    assert_eq!(
        group_delete_notice.book_ids.iter().copied().collect::<Vec<_>>(),
        vec![book_b]
    );
    assert_eq!(
        secondary_eviction_rx
            .recv()
            .await
            .expect("secondary group re-archive notice"),
        group_rearchive_notice
    );
    assert_eq!(
        secondary_eviction_rx
            .recv()
            .await
            .expect("secondary group delete notice"),
        group_delete_notice
    );

    scheduler.detach_engine_pool().await;
    scheduler.shutdown().await;
    let _ = ctx.close_and_checkpoint().await;
}
