//! Per-user `Server Projection DB` write handle, read pool, and Rule D-8(2) Gate ② pinned
//! snapshot typestate (`libraries/<user_id>/library.db`).
//!
//! Raw `toasty::Db` and `toasty::Transaction` values remain strictly private to this module:
//! - [`ProjectionWriteDb`] is single-owner (`max_pool_size = 1`), uniquely held by one
//!   `UserLibraryActor`, and begins `TransactionMode::Immediate` write transactions via `&mut self`.
//! - [`ProjectionReadPool`] opens OS-level read-only connections and enforces Gate ② ordering at
//!   compile time via [`ProjectionReadTx::pin_watermark_first`] -> [`PinnedProjectionTx`].

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use shiro_domain::{self as dom, BookId, ChainHash};
use shiro_protocol::{
    AttrKey, Hlc, NonZeroServerSeq, ServerSeq, SnapshotChunkPayload, Tombstone,
    ValidatedRuntimeConfig,
};
use shiro_sqlite_models::{
    ConnectionDrainBarrier, DbError, PersistedScalarError, SchemaKind, ShiroSqliteDriver,
    SqliteDriverConfig, apply_tier2_migrations, proj_models as pm, scalars as sc,
    server_proj_meta_models::ProjectionMetaRecord,
};
use shiro_sync_kernel::{
    AttrHlcMap, DomainSliceSnapshot, Footprint, RichGroupTombstone, StateTransitionEffect,
    TagTombstone, TombstoneSet,
};
use shiro_telemetry::{BookCatalogSnapshotRecord, ProjectedWatermark};

use crate::db::{
    projection_clear::ServerTopologyView, projection_writeback::ServerFourPhasePlan,
};

/// Validated projection metadata row loaded from `ProjectionMetaRecord`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectionMetaState {
    pub watermark: ProjectedWatermark,
    pub max_hlc: Hlc,
}

/// Watermark anchor pinned by the first `ProjectionMetaRecord` `SELECT` inside a read-only
/// transaction (`Rule D-8(2)` Gate ②).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PinnedWatermarkAnchor {
    pub watermark: ProjectedWatermark,
    pub max_hlc: Hlc,
}

/// Single-owner per-user projection write DB (`libraries/<user_id>/library.db`, `max_pool_size = 1`).
/// Intentionally omits any duplication trait so only one actor can hold the write connection.
pub(crate) struct ProjectionWriteDb {
    db: toasty::Db,
    drain: Arc<ConnectionDrainBarrier>,
    db_path: PathBuf,
}

/// Exclusive `TransactionMode::Immediate` write transaction bound to [`ProjectionWriteDb`].
pub(crate) struct ProjectionWriteTx<'db> {
    tx: toasty::Transaction<'db>,
}

/// Privately encapsulated multi-connection read-only pool over `libraries/<user_id>/library.db`.
#[derive(Clone)]
pub(crate) struct ProjectionReadPool {
    db: toasty::Db,
    drain: Arc<ConnectionDrainBarrier>,
}

/// Short-lived owned read handle checked out from [`ProjectionReadPool`].
pub(crate) struct ProjectionReadHandle {
    db: toasty::Db,
}

/// Unpinned `read_only(true)` transaction; must consume `self` via [`Self::pin_watermark_first`]
/// before any snapshot export or LSM snapshot capture is permitted.
pub(crate) struct ProjectionReadTx<'db> {
    tx: toasty::Transaction<'db>,
}

/// Rule D-8(2) Gate ② Typestate: only constructible AFTER executing the pinning
/// `ProjectionMetaRecord` `SELECT` to freeze SQLite WAL snapshot `S_K`.
pub(crate) struct PinnedProjectionTx<'db> {
    tx: toasty::Transaction<'db>,
}

impl ProjectionWriteDb {
    /// Opens the per-user projection write database with `max_pool_size(1)`.
    pub(crate) async fn open(db_path: &Path, cfg: &SqliteDriverConfig) -> Result<Self, DbError> {
        apply_tier2_migrations(db_path, SchemaKind::ServerProjection, *cfg).await?;
        let drain = ConnectionDrainBarrier::new();
        let driver = ShiroSqliteDriver::open_read_write(db_path, *cfg, Arc::clone(&drain))?;
        let db = toasty::Db::builder()
            .models(toasty::models!(
                pm::BookRecord, pm::BookMetadataRecord, pm::BookGroupRecord,
                pm::TagDefinitionRecord, pm::BookTagRecord, pm::BookBookmarkRecord,
                pm::BookSpanRecord, pm::BookSpanSectionRecord, pm::AttrHlcRecord,
                pm::TombstoneRecord, ProjectionMetaRecord,
            ))
            .max_pool_size(1)
            .pool_pre_ping(true)
            .build(driver)
            .await?;
        Ok(Self { db, drain, db_path: db_path.to_path_buf() })
    }

    /// Begins an exclusive `TransactionMode::Immediate` write transaction.
    pub(crate) async fn begin_projection_tx(&mut self) -> Result<ProjectionWriteTx<'_>, DbError> {
        let tx = self
            .db
            .transaction_builder()
            .mode(toasty_core::driver::operation::TransactionMode::Immediate)
            .begin()
            .await?;
        Ok(ProjectionWriteTx { tx })
    }

    /// Returns a shared clone of the connection drain barrier for [`ProjectionReadPool::open`].
    pub(crate) fn drain_barrier(&self) -> Arc<ConnectionDrainBarrier> {
        Arc::clone(&self.drain)
    }

    /// Drops the underlying write handle and returns the database path with its drain barrier for
    /// safe WAL checkpointing during actor hibernation.
    pub(crate) fn into_drain_barrier(self) -> (PathBuf, Arc<ConnectionDrainBarrier>) {
        let Self { db, drain, db_path } = self;
        drop(db);
        (db_path, drain)
    }
}

impl<'db> ProjectionWriteTx<'db> {
    /// Loads the current `(ProjectedWatermark, Hlc)` state from `ProjectionMetaRecord`.
    pub(crate) async fn load_projection_meta(&mut self) -> Result<ProjectionMetaState, DbError> {
        let (watermark, max_hlc) = load_meta_watermark(&mut self.tx).await?;
        Ok(ProjectionMetaState { watermark, max_hlc })
    }

    /// Loads the chunked adjudication slice (`DomainSliceSnapshot` with 3-column `book_directory`,
    /// `AttrHlcMap`, and `TombstoneSet`) covered by `footprint`.
    pub(crate) async fn load_adjudication_slice(
        &mut self,
        footprint: &Footprint,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<(DomainSliceSnapshot, AttrHlcMap, TombstoneSet), DbError> {
        crate::db::projection_write_exec::load_adjudication_slice_impl(
            &mut self.tx,
            footprint,
            cfg,
        )
        .await
    }

    /// Applies an authoritative [`StateTransitionEffect`] using four-phase sentinel writeback
    /// chunked by [`ValidatedRuntimeConfig::relational_batch_chunk_size`].
    pub(crate) async fn apply_transition_four_phase(
        &mut self,
        before: &DomainSliceSnapshot,
        effect: &StateTransitionEffect,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<(), DbError> {
        crate::db::projection_write_exec::apply_transition_four_phase_impl(
            &mut self.tx,
            before,
            effect,
            cfg,
        )
        .await
    }

    /// Clears all `proj_models::*` tables in strict child-before-parent and leaf-to-root order
    /// and resets `ProjectionMetaRecord` to `(ServerSeq::ZERO, None, Hlc::ZERO)` (`Rule D-9(2)`).
    pub(crate) async fn clear_all_proj_tables_leaf_to_root(
        &mut self,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<(), DbError> {
        crate::db::projection_clear::clear_all_proj_tables_leaf_to_root_impl(&mut self.tx, cfg)
            .await
    }

    /// Advances `ProjectionMetaRecord` to `(seq, chain_hash, max_hlc)` within the active write tx.
    pub(crate) async fn update_projection_meta(
        &mut self,
        seq: NonZeroServerSeq,
        chain_hash: ChainHash,
        max_hlc: Hlc,
    ) -> Result<(), DbError> {
        let existing = ProjectionMetaRecord::filter_by_singleton_id(1)
            .exec(&mut self.tx).await?.into_iter().next();
        let (next_seq, next_hash) = (sc::DbServerSeq::from(ServerSeq::from(seq)), Some(sc::DbChainHash::from(chain_hash)));
        if let Some(row) = existing {
            let next_hlc = Hlc::try_from(row.projected_max_hlc)?.max(max_hlc);
            ProjectionMetaRecord::filter_by_singleton_id(1).update()
                .projected_seq(next_seq).projected_chain_hash(next_hash)
                .projected_max_hlc(sc::DbHlc::from(next_hlc)).exec(&mut self.tx).await?;
        } else {
            ProjectionMetaRecord::create().singleton_id(1)
                .projected_seq(next_seq).projected_chain_hash(next_hash)
                .projected_max_hlc(sc::DbHlc::from(max_hlc)).exec(&mut self.tx).await?;
        }
        Ok(())
    }

    /// Loads narrow-column server projection topology for command footprint computation.
    pub(crate) async fn load_projection_topology(&mut self) -> Result<ServerTopologyView, DbError> {
        crate::db::projection_clear::load_projection_topology_impl(&mut self.tx).await
    }

    /// Extracts authoritative 6-field catalog snapshots for live books in `book_ids`.
    pub(crate) async fn extract_live_catalog_snapshots(
        &mut self,
        book_ids: &[BookId],
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<Vec<BookCatalogSnapshotRecord>, DbError> {
        crate::db::projection_clear::extract_live_catalog_snapshots_impl(
            &mut self.tx,
            book_ids,
            cfg,
        )
        .await
    }

    /// Commits the write transaction.
    pub(crate) async fn commit(self) -> Result<(), DbError> {
        self.tx.commit().await.map_err(DbError::from)
    }

    /// Rolls back the write transaction.
    pub(crate) async fn rollback(self) -> Result<(), DbError> {
        self.tx.rollback().await.map_err(DbError::from)
    }
}

impl ProjectionReadPool {
    /// Opens a read-only connection pool sharing the per-user [`ConnectionDrainBarrier`].
    pub(crate) async fn open(
        db_path: &Path,
        cfg: &SqliteDriverConfig,
        drain: Arc<ConnectionDrainBarrier>,
    ) -> Result<Self, DbError> {
        let driver = ShiroSqliteDriver::open_read_only(db_path, *cfg, Arc::clone(&drain))?;
        let db = toasty::Db::builder()
            .models(toasty::models!(
                pm::BookRecord, pm::BookMetadataRecord, pm::BookGroupRecord,
                pm::TagDefinitionRecord, pm::BookTagRecord, pm::BookBookmarkRecord,
                pm::BookSpanRecord, pm::BookSpanSectionRecord, pm::AttrHlcRecord,
                pm::TombstoneRecord, ProjectionMetaRecord,
            ))
            .max_pool_size(cfg.read_pool_max_connections.get())
            .pool_pre_ping(true)
            .build(driver)
            .await?;
        Ok(Self { db, drain })
    }

    /// Checks out a short-lived owned read handle via cheap internal handle cloning.
    pub(crate) fn checkout(&self) -> ProjectionReadHandle {
        let _ = &self.drain;
        ProjectionReadHandle {
            db: self.db.clone(),
        }
    }
}

impl ProjectionReadHandle {
    /// Begins a `read_only(true)` transaction on this checked-out handle.
    pub(crate) async fn begin_read_tx(&mut self) -> Result<ProjectionReadTx<'_>, DbError> {
        let tx = self
            .db
            .transaction_builder()
            .mode(toasty_core::driver::operation::TransactionMode::Deferred)
            .read_only(true)
            .begin()
            .await?;
        Ok(ProjectionReadTx { tx })
    }
}

impl<'db> ProjectionReadTx<'db> {
    /// Rule D-8(2) Gate ②: MUST execute single-row `ProjectionMetaRecord` `SELECT` FIRST to pin
    /// WAL snapshot `S_K` before calling `ServerLsmStore::snapshot()` or streaming chunks.
    pub(crate) async fn pin_watermark_first(
        self,
    ) -> Result<(PinnedWatermarkAnchor, PinnedProjectionTx<'db>), DbError> {
        let mut tx = self.tx;
        let (watermark, max_hlc) = load_meta_watermark(&mut tx).await?;
        Ok((PinnedWatermarkAnchor { watermark, max_hlc }, PinnedProjectionTx { tx }))
    }
}

impl<'db> PinnedProjectionTx<'db> {
    /// Loads narrow-column server projection topology inside the pinned read-only snapshot.
    pub(crate) async fn load_projection_topology(&mut self) -> Result<ServerTopologyView, DbError> {
        crate::db::projection_clear::load_projection_topology_impl(&mut self.tx).await
    }

    /// Loads the chunked adjudication slice inside the pinned read-only snapshot.
    pub(crate) async fn load_adjudication_slice(
        &mut self,
        footprint: &Footprint,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<(DomainSliceSnapshot, AttrHlcMap, TombstoneSet), DbError> {
        crate::db::projection_write_exec::load_adjudication_slice_impl(
            &mut self.tx,
            footprint,
            cfg,
        )
        .await
    }

    /// Extracts authoritative 6-field catalog snapshots for live books in `book_ids` inside the
    /// pinned read-only snapshot.
    pub(crate) async fn extract_live_catalog_snapshots(
        &mut self,
        book_ids: &[BookId],
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<Vec<BookCatalogSnapshotRecord>, DbError> {
        crate::db::projection_clear::extract_live_catalog_snapshots_impl(
            &mut self.tx,
            book_ids,
            cfg,
        )
        .await
    }

    /// Collects tombstoned book IDs (`{ B in T_K | kind == Book }`) inside the pinned WAL snapshot
    /// for intersection with `ks_book_catalog_snapshots`.
    pub(crate) async fn collect_tombstoned_book_ids(&mut self) -> Result<Vec<BookId>, DbError> {
        let tf = pm::TombstoneRecord::fields();
        let rows = pm::TombstoneRecord::all()
            .select((tf.kind(), tf.entity_id()))
            .exec(&mut self.tx)
            .await?;
        let mut ids = BTreeSet::new();
        for (kind, entity_id) in rows {
            match kind.parse_kind()? {
                "book" => {
                    ids.insert(parse_dom(BookId::parse(&entity_id), "entity_id")?);
                }
                "rich_group" | "tag" | "annotation" => {}
                found => {
                    return Err(PersistedScalarError::InvalidTombstoneKind {
                        found: found.to_owned(),
                    }
                    .into());
                }
            }
        }
        Ok(ids.into_iter().collect())
    }

    /// Streams snapshot chunks bounded by [`ValidatedRuntimeConfig::relational_batch_chunk_size`]
    /// from the pinned WAL snapshot `S_K`.
    pub(crate) async fn export_snapshot_chunks(
        &mut self,
        cfg: &ValidatedRuntimeConfig,
    ) -> Result<Vec<SnapshotChunkPayload>, DbError> {
        let chunk_sz = cfg.relational_batch_chunk_size().get().max(1);
        let mut chunks = Vec::new();

        // 1. Groups (root-to-leaf depth ascending, then GroupId ascending)
        let mut groups = Vec::new();
        for r in pm::BookGroupRecord::all().exec(&mut self.tx).await? {
            groups.push(dom::GroupSnapshot {
                id: dom::GroupId::from(r.id),
                parent_id: r.parent_id.map(dom::GroupId::from),
                name: parse_dom(dom::GroupName::parse(r.name), "name")?,
                archive_state: dec_archive(r.archived, r.archived_at)?,
                created_at: r.created_at.into(),
                updated_at: r.updated_at.into(),
            });
        }
        sort_by_tree_depth(&mut groups, |g| g.id, |g| g.parent_id);
        push_chunks(&mut chunks, groups, chunk_sz, SnapshotChunkPayload::Groups);

        // 2. Tags (root-to-leaf depth ascending, then TagId ascending)
        let mut tags = Vec::new();
        for r in pm::TagDefinitionRecord::all().exec(&mut self.tx).await? {
            tags.push(dom::TagSnapshot {
                id: dom::TagId::from(r.id),
                parent_id: r.parent_id.map(dom::TagId::from),
                name: parse_dom(dom::TagName::parse(r.name), "name")?,
                color: parse_dom(dom::TagColor::parse(r.color), "color")?,
                value_rule: dom::TagValueRule::try_from(r.value_rule)?,
                created_at: r.created_at.into(),
                updated_at: r.updated_at.into(),
            });
        }
        sort_by_tree_depth(&mut tags, |t| t.id, |t| t.parent_id);
        push_chunks(&mut chunks, tags, chunk_sz, SnapshotChunkPayload::Tags);

        // 3. Books (BookId ascending)
        let mut books = Vec::new();
        for r in pm::BookRecord::all().exec(&mut self.tx).await? {
            books.push(dom::BookSnapshot {
                id: BookId::from(r.id),
                group_id: r.group_id.map(dom::GroupId::from),
                file_hash: dom::ContentHash::try_from(r.file_hash)?,
                book_type: dom::BookType::try_from(r.book_type)?,
                file_size: dom::FileSize::from(r.file_size),
                page_count: dom::PageCount::from(r.page_count),
                title: parse_dom(dom::BookTitle::parse(r.title), "title")?,
                archive_state: dec_archive(r.archived, r.archived_at)?,
                created_at: r.created_at.into(),
                updated_at: r.updated_at.into(),
            });
        }
        books.sort_by_key(|b| b.id);
        push_chunks(&mut chunks, books, chunk_sz, SnapshotChunkPayload::Books);

        // 4. BookMetadata (BookId ascending)
        let mut metadata = Vec::new();
        for r in pm::BookMetadataRecord::all().exec(&mut self.tx).await? {
            metadata.push((
                BookId::from(r.book_id),
                dom::BookMetadataSnapshot {
                    subtitle: opt_dom(r.subtitle, "subtitle", dom::BookSubtitle::parse)?,
                    authors: Vec::<dom::BookAuthor>::try_from(r.authors)?,
                    publisher: opt_dom(r.publisher, "publisher", dom::BookPublisher::parse)?,
                    published_date: opt_dom(r.published_date, "published_date", |s| {
                        dom::BookPublishedDate::parse(&s)
                    })?,
                    language: opt_dom(r.language, "language", dom::BookLanguage::parse)?,
                    description: opt_dom(r.description, "description", dom::BookDescription::parse)?,
                    identifier: opt_dom(r.identifier, "identifier", dom::BookIdentifier::parse)?,
                },
            ));
        }
        metadata.sort_by_key(|(book_id, _)| *book_id);
        push_chunks(&mut chunks, metadata, chunk_sz, SnapshotChunkPayload::BookMetadata);

        // 5. BookTags ((BookId, TagId) ascending)
        let mut book_tags = Vec::new();
        for r in pm::BookTagRecord::all().exec(&mut self.tx).await? {
            book_tags.push(dom::BookTagSnapshot {
                book_id: BookId::from(r.book_id),
                tag_id: dom::TagId::from(r.tag_id),
                value: opt_dom(r.value, "value", dom::TagValue::parse)?,
                created_at: r.created_at.into(),
                updated_at: r.updated_at.into(),
            });
        }
        book_tags.sort_by_key(|bt| (bt.book_id, bt.tag_id));
        push_chunks(&mut chunks, book_tags, chunk_sz, SnapshotChunkPayload::BookTags);

        // 6. Bookmarks (BookmarkId ascending)
        let mut bookmarks = Vec::new();
        for r in pm::BookBookmarkRecord::all().exec(&mut self.tx).await? {
            bookmarks.push(dom::BookmarkSnapshot {
                id: dom::BookmarkId::from(r.id),
                book_id: BookId::from(r.book_id),
                locator: dom::BookmarkLocator::try_from(r.locator)?,
                progression: opt_dom(r.progression, "progression", dom::BookProgression::try_new)?,
                label: opt_dom(r.label, "label", dom::BookmarkLabel::parse)?,
                created_at: r.created_at.into(),
                updated_at: r.updated_at.into(),
            });
        }
        bookmarks.sort_by_key(|bm| bm.id);
        push_chunks(&mut chunks, bookmarks, chunk_sz, SnapshotChunkPayload::Bookmarks);

        // 7. BookSpans joined with BookSpanSectionRecord (SpanId ascending, section_keys sorted/deduped)
        let sf = pm::BookSpanSectionRecord::fields();
        let mut sections_by_span: BTreeMap<dom::SpanId, Vec<dom::SectionKey>> = BTreeMap::new();
        for (span_id, section_key) in pm::BookSpanSectionRecord::all()
            .select((sf.span_id(), sf.section_key()))
            .exec(&mut self.tx)
            .await?
        {
            sections_by_span
                .entry(dom::SpanId::from(span_id))
                .or_default()
                .push(dec_json(&section_key, "section_key")?);
        }
        let mut spans = Vec::new();
        for r in pm::BookSpanRecord::all().exec(&mut self.tx).await? {
            let id = dom::SpanId::from(r.id);
            let section_keys = match sections_by_span.remove(&id) {
                Some(mut keys) => {
                    keys.sort();
                    keys.dedup();
                    keys
                }
                None => Vec::new(),
            };
            spans.push(dom::BookSpanSnapshot {
                id,
                book_id: BookId::from(r.book_id),
                locator: dom::HighlightLocator::try_from(r.locator)?,
                progression: opt_dom(r.progression, "progression", dom::BookProgression::try_new)?,
                quote: parse_dom(dom::SpanQuote::parse(r.quote), "quote")?,
                appearance: dom::HighlightAppearance::try_from(r.appearance)?,
                section_keys,
                created_at: r.created_at.into(),
                updated_at: r.updated_at.into(),
            });
        }
        spans.sort_by_key(|sp| sp.id);
        push_chunks(&mut chunks, spans, chunk_sz, SnapshotChunkPayload::BookSpans);

        // 8. AttrHlcs (deterministic AttrKey ascending)
        let af = pm::AttrHlcRecord::fields();
        let mut hlcs: BTreeMap<AttrKey, Hlc> = BTreeMap::new();
        for (raw_key, raw_hlc) in pm::AttrHlcRecord::all()
            .select((af.attr_key(), af.hlc()))
            .exec(&mut self.tx)
            .await?
        {
            hlcs.insert(dec_json(&raw_key, "attr_key")?, Hlc::try_from(raw_hlc)?);
        }
        push_chunks(
            &mut chunks,
            hlcs.into_iter().collect(),
            chunk_sz,
            SnapshotChunkPayload::AttrHlcs,
        );

        // 9. Tombstones (deterministic tombstone_key ascending)
        let mut tombs: BTreeMap<String, Tombstone> = BTreeMap::new();
        for r in pm::TombstoneRecord::all().exec(&mut self.tx).await? {
            let (key, tomb) = decode_tombstone(r)?;
            tombs.insert(key, tomb);
        }
        push_chunks(
            &mut chunks,
            tombs.into_values().collect(),
            chunk_sz,
            SnapshotChunkPayload::Tombstones,
        );

        Ok(chunks)
    }

    /// Finishes the pinned read-only transaction and releases its SQLite WAL read-mark.
    pub(crate) async fn finish(self) -> Result<(), DbError> {
        self.tx.rollback().await.map_err(DbError::from)
    }
}

async fn load_meta_watermark(
    tx: &mut toasty::Transaction<'_>,
) -> Result<(ProjectedWatermark, Hlc), DbError> {
    let Some(row) = ProjectionMetaRecord::filter_by_singleton_id(1)
        .exec(tx)
        .await?
        .into_iter()
        .next()
    else {
        return Ok((ProjectedWatermark::Genesis, Hlc::ZERO));
    };
    let seq = ServerSeq::from(row.projected_seq);
    let chain_hash = row.projected_chain_hash.map(ChainHash::try_from).transpose()?;
    let max_hlc = Hlc::try_from(row.projected_max_hlc)?;
    let watermark = ProjectedWatermark::try_from_meta(seq, chain_hash).map_err(|err| {
        DbError::PersistedScalar(PersistedScalarError::InvalidDomainValue {
            column: "projection_meta",
            reason: err.to_string(),
        })
    })?;
    Ok((watermark, max_hlc))
}

fn parse_dom<T, E: std::fmt::Display>(
    res: Result<T, E>,
    column: &'static str,
) -> Result<T, DbError> {
    res.map_err(|err| {
        PersistedScalarError::InvalidDomainValue {
            column,
            reason: err.to_string(),
        }
        .into()
    })
}

fn opt_dom<S, T, E: std::fmt::Display>(
    val: Option<S>,
    column: &'static str,
    f: impl FnOnce(S) -> Result<T, E>,
) -> Result<Option<T>, DbError> {
    val.map(|v| parse_dom(f(v), column)).transpose()
}

fn dec_json<T: serde::de::DeserializeOwned>(
    raw: &str,
    column: &'static str,
) -> Result<T, DbError> {
    serde_json::from_str(raw)
        .map_err(|source| PersistedScalarError::InvalidJsonPayload { column, source }.into())
}

fn req_col<T>(opt: Option<T>, column: &'static str) -> Result<T, DbError> {
    opt.ok_or_else(|| {
        PersistedScalarError::InvalidDomainValue {
            column,
            reason: "missing required column".to_owned(),
        }
        .into()
    })
}

fn dec_archive(
    archived: bool,
    at: Option<sc::DbTimestamp>,
) -> Result<dom::ArchiveState, DbError> {
    match (archived, at) {
        (false, None) => Ok(dom::ArchiveState::Active),
        (true, Some(ts)) => Ok(dom::ArchiveState::Archived {
            archived_at: ts.into(),
        }),
        _ => Err(PersistedScalarError::InvalidDomainValue {
            column: "archived_at",
            reason: "inconsistent archive state".to_owned(),
        }
        .into()),
    }
}

fn sort_by_tree_depth<T, Id: Copy + Ord>(
    items: &mut [T],
    id_of: impl Fn(&T) -> Id,
    parent_of: impl Fn(&T) -> Option<Id>,
) {
    let edges: Vec<(Id, Option<Id>)> = items.iter().map(|x| (id_of(x), parent_of(x))).collect();
    let depths = compute_tree_depths(&edges);
    items.sort_by_key(|x| {
        let id = id_of(x);
        (depths.get(&id).copied(), id)
    });
}

fn compute_tree_depths<Id: Copy + Ord>(entries: &[(Id, Option<Id>)]) -> BTreeMap<Id, usize> {
    let parents: BTreeMap<Id, Option<Id>> = entries.iter().copied().collect();
    let mut depths: BTreeMap<Id, usize> = BTreeMap::new();
    for &(id, _) in entries {
        if depths.contains_key(&id) {
            continue;
        }
        let mut chain = Vec::new();
        let mut cur = id;
        let mut visiting = BTreeSet::new();
        let base_depth = loop {
            if let Some(&d) = depths.get(&cur) {
                break d.saturating_add(1);
            }
            if !visiting.insert(cur) {
                break 0;
            }
            chain.push(cur);
            match parents.get(&cur).copied().flatten() {
                Some(parent) if parents.contains_key(&parent) => cur = parent,
                _ => break 0,
            }
        };
        for (offset, node) in chain.into_iter().rev().enumerate() {
            depths.insert(node, base_depth.saturating_add(offset));
        }
    }
    depths
}

fn push_chunks<T>(
    out: &mut Vec<SnapshotChunkPayload>,
    items: Vec<T>,
    chunk_sz: usize,
    wrap: fn(Vec<T>) -> SnapshotChunkPayload,
) {
    if items.is_empty() {
        return;
    }
    let mut iter = items.into_iter();
    loop {
        let chunk: Vec<T> = iter.by_ref().take(chunk_sz).collect();
        if chunk.is_empty() {
            break;
        }
        out.push(wrap(chunk));
    }
}

fn decode_tombstone(r: pm::TombstoneRecord) -> Result<(String, Tombstone), DbError> {
    let deleted_hlc = Hlc::try_from(r.deleted_hlc)?;
    let tomb = match r.kind.parse_kind()? {
        "book" => Tombstone::Book {
            book_id: parse_dom(BookId::parse(&r.entity_id), "entity_id")?,
            deleted_hlc,
        },
        "rich_group" => {
            let group_id = parse_dom(dom::GroupId::parse(&r.entity_id), "entity_id")?;
            Tombstone::RichGroup(RichGroupTombstone {
                group_id,
                deleted_hlc,
                last_name: parse_dom(
                    dom::GroupName::parse(req_col(r.last_name, "last_name")?),
                    "last_name",
                )?,
                last_parent_id: opt_dom(r.last_parent_id, "last_parent_id", |s| {
                    dom::GroupId::parse(&s)
                })?,
                last_created_at: req_col(r.last_created_at, "last_created_at")?.into(),
                last_updated_at: req_col(r.last_updated_at, "last_updated_at")?.into(),
                last_archive_state: dec_archive(
                    req_col(r.last_archived, "last_archived")?,
                    r.last_archived_at,
                )?,
            })
        }
        "tag" => {
            let tag_id = parse_dom(dom::TagId::parse(&r.entity_id), "entity_id")?;
            Tombstone::Tag(TagTombstone {
                tag_id,
                deleted_hlc,
                last_parent_id: opt_dom(r.last_parent_id, "last_parent_id", |s| {
                    dom::TagId::parse(&s)
                })?,
            })
        }
        "annotation" => Tombstone::Annotation {
            book_id: BookId::from(req_col(r.parent_book_id, "parent_book_id")?),
            annotation_id: dec_json(&r.entity_id, "entity_id")?,
            deleted_hlc,
        },
        found => {
            return Err(PersistedScalarError::InvalidTombstoneKind {
                found: found.to_owned(),
            }
            .into());
        }
    };
    Ok((r.tombstone_key, tomb))
}

/// Touches `pub(crate)` projection skeleton items prior to `UserLibraryActor` wiring
/// (zero `#[allow(dead_code)]`).
pub(crate) fn verify_projection_skeleton_refs() {
    let _ = (
        ProjectionWriteDb::open,
        ProjectionWriteDb::begin_projection_tx,
        ProjectionWriteDb::drain_barrier,
        ProjectionWriteDb::into_drain_barrier,
        ProjectionWriteTx::<'static>::load_projection_meta,
        ProjectionWriteTx::<'static>::load_adjudication_slice,
        ProjectionWriteTx::<'static>::apply_transition_four_phase,
        ProjectionWriteTx::<'static>::clear_all_proj_tables_leaf_to_root,
        ProjectionWriteTx::<'static>::update_projection_meta,
        ProjectionWriteTx::<'static>::load_projection_topology,
        ProjectionWriteTx::<'static>::extract_live_catalog_snapshots,
        ProjectionWriteTx::<'static>::commit,
        ProjectionWriteTx::<'static>::rollback,
        ProjectionReadPool::open,
        ProjectionReadPool::checkout,
        ProjectionReadHandle::begin_read_tx,
        ProjectionReadTx::<'static>::pin_watermark_first,
        PinnedProjectionTx::<'static>::collect_tombstoned_book_ids,
        PinnedProjectionTx::<'static>::export_snapshot_chunks,
        PinnedProjectionTx::<'static>::finish,
        |state: ProjectionMetaState| (state.watermark, state.max_hlc),
        |anchor: PinnedWatermarkAnchor| (anchor.watermark, anchor.max_hlc),
        |plan: ServerFourPhasePlan| {
            (
                plan.sentinel_renames,
                plan.leaf_to_root_group_deletes,
                plan.leaf_to_root_tag_deletes,
                plan.root_to_leaf_group_inserts,
                plan.root_to_leaf_tag_inserts,
                plan.affected_live_catalog_book_ids,
            )
        },
    );
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, num::NonZeroUsize, sync::Arc, time::Duration};

    use shiro_domain as dom;
    use shiro_protocol::{
        AttrKey, CommandEnvelope, Hlc, LibraryCommand, NonZeroDuration, NonZeroServerSeq,
        RawRuntimeConfig, ServerSeq, SnapshotChunkPayload, Tombstone, ValidatedRuntimeConfig,
    };
    use shiro_sqlite_models::SqliteDriverConfig;
    use shiro_sync_kernel::{
        AdjudicationOutcome, AttrHlcMap, DomainSliceSnapshot, RichGroupTombstone,
        StateTransitionEffect, TagTombstone, TombstoneSet, apply_command,
    };
    use shiro_telemetry::ProjectedWatermark;
    use tempfile::TempDir;
    use uuid::Uuid;

    use crate::{
        CasRegistry, ServerRuntimeConfig,
        db::projection_db::{ProjectionReadPool, ProjectionWriteDb},
    };

    fn uid(n: u128) -> Uuid {
        Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0000u128 | n)
    }

    fn runtime_cfg(chunk_size: usize) -> ValidatedRuntimeConfig {
        ServerRuntimeConfig::validate_runtime_raw(RawRuntimeConfig {
            ui_diff_coalesce_window_ms: 80,
            idle_keepalive_min_ms: 25_000,
            idle_keepalive_max_ms: 30_000,
            active_reading_pulse_min_ms: 10_000,
            active_reading_pulse_max_ms: 15_000,
            ws_inbound_idle_timeout_ms: 60_000,
            cross_device_progress_query_timeout_ms: 1_500,
            progress_sample_debounce_min_ms: 1_500,
            progress_sample_debounce_max_ms: 2_000,
            sensor_aggregation_window_min_ms: 3_000,
            sensor_aggregation_window_max_ms: 5_000,
            relational_batch_chunk_size: chunk_size,
            db_max_bind_params: 32_766,
            max_unacked_ever_sent: 500,
            checkpoint_lag_threshold: 100,
            max_clock_drift_ms: 300_000,
            actor_idle_hibernation_timeout_ms: 60_000,
            sandbox_task_timeout_ms: 10_000,
            sandbox_rotation_quota: 50,
        })
        .expect("valid runtime config")
    }

    fn run_cmd(
        state: &DomainSliceSnapshot,
        cas: &CasRegistry,
        n: u128,
        hlc: Hlc,
        ts: dom::Timestamp,
        command: LibraryCommand,
    ) -> StateTransitionEffect {
        let env = CommandEnvelope {
            command_id: dom::CommandId::from_uuid(uid(0x900 + n)),
            precondition_cmd_ids: vec![],
            occurred_at: ts,
            hlc,
            command,
        };
        match apply_command(
            state,
            &AttrHlcMap::default(),
            &TombstoneSet::default(),
            cas,
            &env,
        ) {
            AdjudicationOutcome::OrthogonalMerge(eff) => eff,
            AdjudicationOutcome::SemanticReconciliation {
                effect: Some(eff), ..
            } => eff,
            other => panic!("unexpected adjudication outcome: {other:?}"),
        }
    }

    #[tokio::test]
    async fn read_pool_pins_wal_snapshot_lock_free_and_exports_all_nine_chunk_kinds() {
        let tmp = TempDir::new().expect("tempdir");
        let db_path = tmp.path().join("library.db");
        let driver_cfg = SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000))
                .expect("busy_timeout"),
            read_pool_max_connections: NonZeroUsize::new(2).expect("pool size"),
        };
        let cfg = runtime_cfg(2);
        let mut pw = ProjectionWriteDb::open(&db_path, &driver_cfg)
            .await
            .expect("open write db");
        let shared_drain = pw.drain_barrier();
        let rpool = ProjectionReadPool::open(&db_path, &driver_cfg, Arc::clone(&shared_drain))
            .await
            .expect("open read pool");

        // 1. Genesis read sees ProjectedWatermark::Genesis and 0 chunks.
        {
            let mut rh0 = rpool.checkout();
            let (anc0, mut ptx0) = rh0
                .begin_read_tx()
                .await
                .expect("begin genesis tx")
                .pin_watermark_first()
                .await
                .expect("pin genesis");
            assert_eq!(anc0.watermark, ProjectedWatermark::Genesis);
            assert_eq!(anc0.max_hlc, Hlc::ZERO);
            assert!(
                ptx0.collect_tombstoned_book_ids()
                    .await
                    .expect("genesis tombstones")
                    .is_empty()
            );
            assert!(
                ptx0.export_snapshot_chunks(&cfg)
                    .await
                    .expect("genesis chunks")
                    .is_empty()
            );
            ptx0.finish().await.expect("finish genesis tx");
        }

        // 2. Commit S_1 populating all 9 tables, with child UUIDs < parent UUIDs to test depth sort.
        let cas = CasRegistry::new();
        let ts = dom::Timestamp::from_millis(1_700_000_001_000);
        let dev = dom::DeviceId::from_uuid(uid(1));
        let hlc1 = Hlc::new(1_700_000_001_000, 1, dev);
        let hlc2 = Hlc::new(1_700_000_002_000, 1, dev);

        let g_root = dom::GroupId::from_uuid(uid(0x203));
        let g_mid = dom::GroupId::from_uuid(uid(0x202));
        let g_leaf = dom::GroupId::from_uuid(uid(0x201));

        let t_root = dom::TagId::from_uuid(uid(0x302));
        let t_leaf = dom::TagId::from_uuid(uid(0x301));

        let b1 = dom::BookId::from_uuid(uid(0x101));
        let b2 = dom::BookId::from_uuid(uid(0x102));
        let b_tomb1 = dom::BookId::from_uuid(uid(0x191));
        let b_tomb2 = dom::BookId::from_uuid(uid(0x190));
        let g_tomb = dom::GroupId::from_uuid(uid(0x299));
        let t_tomb = dom::TagId::from_uuid(uid(0x399));
        let bm1 = dom::BookmarkId::from_uuid(uid(0x401));
        let sp1 = dom::SpanId::from_uuid(uid(0x501));
        let sp_tomb = dom::SpanId::from_uuid(uid(0x599));

        let mut before1 = DomainSliceSnapshot::default();

        // Seed base StateTransitionEffect from a real CreateGroup command and enrich all 9 tables.
        let mut eff1 = run_cmd(
            &before1,
            &cas,
            1,
            hlc1,
            ts,
            LibraryCommand::CreateGroup {
                group_id: g_root,
                name: dom::GroupName::parse("Root".into()).expect("name"),
                parent_id: None,
            },
        );
        let book1 = dom::BookSnapshot {
            id: b1,
            group_id: Some(g_leaf),
            file_hash: dom::ContentHash::from_bytes([0x11; 32]),
            book_type: dom::BookType::Pdf,
            file_size: dom::FileSize::try_new(1024).expect("size"),
            page_count: dom::PageCount::new(10),
            title: dom::BookTitle::parse("Book One".into()).expect("title"),
            archive_state: dom::ArchiveState::Active,
            created_at: ts,
            updated_at: ts,
        };
        // Derive genuine multi-section BookSpanSnapshot via apply_command!
        let mut span_ctx = DomainSliceSnapshot::default();
        span_ctx.books.insert(b1, book1.clone());
        let rect = dom::NormalizedRect::try_new(0.1, 0.2, 0.3, 0.4).expect("rect");
        let span_eff = run_cmd(
            &span_ctx,
            &cas,
            2,
            hlc1,
            ts,
            LibraryCommand::AddBookSpan {
                span_id: sp1,
                book_id: b1,
                locator: dom::HighlightLocator::Pdf {
                    selection: dom::PdfSelectionTarget {
                        pages: vec![
                            dom::PdfPageRects {
                                page_index: 2,
                                rects: vec![rect],
                            },
                            dom::PdfPageRects {
                                page_index: 1,
                                rects: vec![rect],
                            },
                        ],
                    },
                },
                progression: Some(dom::BookProgression::try_new(0.5).expect("prog")),
                quote: dom::SpanQuote::parse("Quoted".into()).expect("quote"),
                appearance: dom::HighlightAppearance::Highlight {
                    color: dom::HighlightColor::parse("#FFEE0080".into()).expect("color"),
                },
            },
        );
        let mut span1 = span_eff
            .slice_delta
            .expect("span delta")
            .upsert_spans
            .into_iter()
            .next()
            .expect("span1");
        assert_eq!(span1.section_keys.len(), 2);
        let mut expected_section_keys = span1.section_keys.clone();
        expected_section_keys.sort();
        expected_section_keys.dedup();
        // Reverse and duplicate section_keys to verify export_snapshot_chunks sorts & dedups them!
        span1.section_keys.reverse();
        if let Some(first) = span1.section_keys.first().cloned() {
            span1.section_keys.push(first);
        }

        let m1 = eff1.slice_delta.as_mut().expect("slice_delta");
        m1.upsert_groups.push(dom::GroupSnapshot {
            id: g_leaf,
            parent_id: Some(g_mid),
            name: dom::GroupName::parse("Leaf".into()).expect("name"),
            archive_state: dom::ArchiveState::Active,
            created_at: ts,
            updated_at: ts,
        });
        m1.upsert_groups.push(dom::GroupSnapshot {
            id: g_mid,
            parent_id: Some(g_root),
            name: dom::GroupName::parse("Mid".into()).expect("name"),
            archive_state: dom::ArchiveState::Active,
            created_at: ts,
            updated_at: ts,
        });
        m1.upsert_tags.push(dom::TagSnapshot {
            id: t_leaf,
            parent_id: Some(t_root),
            name: dom::TagName::parse("SubTag".into()).expect("tag"),
            color: dom::TagColor::parse("#112233".into()).expect("color"),
            value_rule: dom::TagValueRule::FlagOnly,
            created_at: ts,
            updated_at: ts,
        });
        m1.upsert_tags.push(dom::TagSnapshot {
            id: t_root,
            parent_id: None,
            name: dom::TagName::parse("RootTag".into()).expect("tag"),
            color: dom::TagColor::parse("#AABBCC".into()).expect("color"),
            value_rule: dom::TagValueRule::FlagOnly,
            created_at: ts,
            updated_at: ts,
        });
        m1.upsert_books.push(book1);
        m1.upsert_book_metadata.push((
            b1,
            dom::BookMetadataSnapshot {
                subtitle: Some(dom::BookSubtitle::parse("Sub".into()).expect("sub")),
                authors: vec![dom::BookAuthor::parse("Alice".into()).expect("author")],
                publisher: Some(dom::BookPublisher::parse("Pub".into()).expect("pub")),
                published_date: Some(dom::BookPublishedDate::parse("2025-01-02").expect("date")),
                language: Some(dom::BookLanguage::parse("en".into()).expect("lang")),
                description: Some(dom::BookDescription::parse("Desc".into()).expect("desc")),
                identifier: Some(dom::BookIdentifier::parse("ISBN-1".into()).expect("id")),
            },
        ));
        m1.upsert_book_tags.push(dom::BookTagSnapshot {
            book_id: b1,
            tag_id: t_leaf,
            value: None,
            created_at: ts,
            updated_at: ts,
        });
        m1.upsert_bookmarks.push(dom::BookmarkSnapshot {
            id: bm1,
            book_id: b1,
            locator: dom::BookmarkLocator::Pdf {
                destination: dom::PdfDestination::PageOnly { page_index: 1 },
            },
            progression: Some(dom::BookProgression::try_new(0.25).expect("prog")),
            label: Some(dom::BookmarkLabel::parse("Ch1".into()).expect("label")),
            created_at: ts,
            updated_at: ts,
        });
        m1.upsert_spans.push(span1);
        eff1.hlc_delta.upserted.push((AttrKey::BookTitle(b1), hlc1));
        eff1.hlc_delta.upserted.push((AttrKey::TagName(t_root), hlc1));
        eff1.tombstone_delta.upserted.extend([
            Tombstone::Book {
                book_id: b_tomb1,
                deleted_hlc: hlc1,
            },
            Tombstone::Book {
                book_id: b_tomb2,
                deleted_hlc: hlc1,
            },
            Tombstone::RichGroup(RichGroupTombstone {
                group_id: g_tomb,
                deleted_hlc: hlc1,
                last_name: dom::GroupName::parse("OldGrp".into()).expect("name"),
                last_parent_id: Some(g_root),
                last_created_at: ts,
                last_updated_at: ts,
                last_archive_state: dom::ArchiveState::Active,
            }),
            Tombstone::Tag(TagTombstone {
                tag_id: t_tomb,
                deleted_hlc: hlc1,
                last_parent_id: Some(t_root),
            }),
            Tombstone::Annotation {
                book_id: b1,
                annotation_id: dom::AnnotationId::Span(sp_tomb),
                deleted_hlc: hlc1,
            },
        ]);

        let expected_hlc_count = eff1
            .hlc_delta
            .upserted
            .iter()
            .map(|(k, _)| *k)
            .collect::<BTreeSet<_>>()
            .len();

        let hash1 = dom::ChainHash::from_bytes([0xAA; 32]);
        let hash2 = dom::ChainHash::from_bytes([0xBB; 32]);
        {
            let mut wtx = pw.begin_projection_tx().await.expect("begin wtx 1");
            wtx.apply_transition_four_phase(&before1, &eff1, &cfg)
                .await
                .expect("apply eff1");
            wtx.update_projection_meta(
                NonZeroServerSeq::try_new(1).expect("seq1"),
                hash1,
                hlc1,
            )
            .await
            .expect("meta 1");
            wtx.commit().await.expect("commit 1");
        }
        if let Some(m) = &eff1.slice_delta {
            before1.apply_mutation(m);
        }

        // 3. Pin WAL snapshot S_1 via Gate 2.
        let mut rh1 = rpool.checkout();
        let (anc1, mut ptx1) = rh1
            .begin_read_tx()
            .await
            .expect("begin read tx 1")
            .pin_watermark_first()
            .await
            .expect("pin S_1");
        assert_eq!(
            anc1.watermark,
            ProjectedWatermark::try_from_meta(ServerSeq::new(1), Some(hash1)).expect("wm1")
        );
        assert_eq!(anc1.max_hlc, hlc1);

        // 4. WHILE ptx1 is still open and pinned at S_1, commit S_2 concurrently (lock-free!).
        let b_tomb3 = dom::BookId::from_uuid(uid(0x192));
        let mut eff2 = run_cmd(
            &before1,
            &cas,
            3,
            hlc2,
            ts,
            LibraryCommand::CreateGroup {
                group_id: dom::GroupId::from_uuid(uid(0x204)),
                name: dom::GroupName::parse("S2Grp".into()).expect("name"),
                parent_id: None,
            },
        );
        eff2.slice_delta
            .as_mut()
            .expect("delta2")
            .upsert_books
            .push(dom::BookSnapshot {
                id: b2,
                group_id: Some(g_root),
                file_hash: dom::ContentHash::from_bytes([0x22; 32]),
                book_type: dom::BookType::Epub,
                file_size: dom::FileSize::try_new(2048).expect("size"),
                page_count: dom::PageCount::new(20),
                title: dom::BookTitle::parse("Book Two".into()).expect("title"),
                archive_state: dom::ArchiveState::Active,
                created_at: ts,
                updated_at: ts,
            });
        eff2.tombstone_delta.upserted.push(Tombstone::Book {
            book_id: b_tomb3,
            deleted_hlc: hlc2,
        });
        {
            let mut wtx = pw.begin_projection_tx().await.expect("begin wtx 2");
            wtx.apply_transition_four_phase(&before1, &eff2, &cfg)
                .await
                .expect("apply eff2");
            wtx.update_projection_meta(
                NonZeroServerSeq::try_new(2).expect("seq2"),
                hash2,
                hlc2,
            )
            .await
            .expect("meta 2");
            wtx.commit().await.expect("commit 2");
        }

        // 5. Verify ptx1 STILL sees S_1 (not S_2) and exports all 9 chunk kinds cleanly.
        let tombs_s1 = ptx1
            .collect_tombstoned_book_ids()
            .await
            .expect("tombstones S_1");
        assert_eq!(tombs_s1, vec![b_tomb2, b_tomb1]);

        let chunks = ptx1
            .export_snapshot_chunks(&cfg)
            .await
            .expect("export S_1 chunks");
        let mut kind_order = Vec::new();
        let mut groups_out = Vec::new();
        let mut tags_out = Vec::new();
        let mut books_out = Vec::new();
        let mut meta_out = Vec::new();
        let mut spans_out = Vec::new();
        let mut hlcs_out = Vec::new();
        let mut tombs_out = Vec::new();
        for ch in chunks {
            let (tag, len) = match ch {
                SnapshotChunkPayload::Groups(xs) => {
                    let l = xs.len();
                    groups_out.extend(xs);
                    ("groups", l)
                }
                SnapshotChunkPayload::Tags(xs) => {
                    let l = xs.len();
                    tags_out.extend(xs);
                    ("tags", l)
                }
                SnapshotChunkPayload::Books(xs) => {
                    let l = xs.len();
                    books_out.extend(xs);
                    ("books", l)
                }
                SnapshotChunkPayload::BookMetadata(xs) => {
                    let l = xs.len();
                    meta_out.extend(xs);
                    ("book_metadata", l)
                }
                SnapshotChunkPayload::BookTags(xs) => ("book_tags", xs.len()),
                SnapshotChunkPayload::Bookmarks(xs) => ("bookmarks", xs.len()),
                SnapshotChunkPayload::BookSpans(xs) => {
                    let l = xs.len();
                    spans_out.extend(xs);
                    ("book_spans", l)
                }
                SnapshotChunkPayload::AttrHlcs(xs) => {
                    let l = xs.len();
                    hlcs_out.extend(xs);
                    ("attr_hlcs", l)
                }
                SnapshotChunkPayload::Tombstones(xs) => {
                    let l = xs.len();
                    tombs_out.extend(xs);
                    ("tombstones", l)
                }
            };
            assert!((1..=2).contains(&len), "chunk len out of bounds: {len}");
            if kind_order.last().copied() != Some(tag) {
                kind_order.push(tag);
            }
        }
        assert_eq!(
            kind_order,
            vec![
                "groups",
                "tags",
                "books",
                "book_metadata",
                "book_tags",
                "bookmarks",
                "book_spans",
                "attr_hlcs",
                "tombstones",
            ]
        );
        assert_eq!(
            groups_out.iter().map(|g| g.id).collect::<Vec<_>>(),
            vec![g_root, g_mid, g_leaf]
        );
        assert_eq!(
            tags_out.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![t_root, t_leaf]
        );
        assert_eq!(books_out.iter().map(|b| b.id).collect::<Vec<_>>(), vec![b1]);
        assert_eq!(meta_out.len(), 1);
        assert_eq!(meta_out.first().map(|(id, _)| *id), Some(b1));
        assert_eq!(spans_out.len(), 1);
        assert_eq!(
            spans_out.first().map(|sp| sp.section_keys.clone()),
            Some(expected_section_keys)
        );
        assert_eq!(hlcs_out.len(), expected_hlc_count);
        assert_eq!(tombs_out.len(), 5);
        ptx1.finish().await.expect("finish S_1");

        // 6. Fresh read tx now sees S_2 (including b_tomb3).
        let mut rh2 = rpool.checkout();
        let (anc2, mut ptx2) = rh2
            .begin_read_tx()
            .await
            .expect("begin read tx 2")
            .pin_watermark_first()
            .await
            .expect("pin S_2");
        assert_eq!(
            anc2.watermark,
            ProjectedWatermark::try_from_meta(ServerSeq::new(2), Some(hash2)).expect("wm2")
        );
        let tombs_s2: BTreeSet<_> = ptx2
            .collect_tombstoned_book_ids()
            .await
            .expect("tombstones S_2")
            .into_iter()
            .collect();
        assert_eq!(tombs_s2, BTreeSet::from([b_tomb2, b_tomb1, b_tomb3]));
        ptx2.finish().await.expect("finish S_2");

        // 7. Dropping all handles + pool + write db drains barrier cleanly to zero.
        drop((rh1, rh2, rpool));
        let (_, drain) = pw.into_drain_barrier();
        drain.wait_zero().await;
    }

    #[tokio::test]
    async fn read_pool_allows_concurrent_pinned_transactions()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db_path = tmp.path().join("concurrent_read_pool.db");
        let driver_cfg = SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000))
                .map_err(|err| format!("invalid busy_timeout: {err:?}"))?,
            read_pool_max_connections: NonZeroUsize::new(2)
                .ok_or_else(|| "pool size must be non-zero".to_owned())?,
        };
        let pw = ProjectionWriteDb::open(&db_path, &driver_cfg).await?;
        let shared_drain = pw.drain_barrier();
        let rpool = ProjectionReadPool::open(&db_path, &driver_cfg, Arc::clone(&shared_drain))
            .await?;

        let mut h1 = rpool.checkout();
        let (anc1, mut tx1) = tokio::time::timeout(Duration::from_secs(2), async {
            h1.begin_read_tx().await?.pin_watermark_first().await
        })
        .await??;

        let mut h2 = rpool.checkout();
        let (anc2, mut tx2) = tokio::time::timeout(Duration::from_secs(2), async {
            h2.begin_read_tx().await?.pin_watermark_first().await
        })
        .await??;

        assert_eq!(anc1.watermark, ProjectedWatermark::Genesis);
        assert_eq!(anc2.watermark, ProjectedWatermark::Genesis);
        assert!(tx1.collect_tombstoned_book_ids().await?.is_empty());
        assert!(tx2.collect_tombstoned_book_ids().await?.is_empty());

        tx1.finish().await?;
        tx2.finish().await?;
        drop((h1, h2, rpool));
        let (_, drain) = pw.into_drain_barrier();
        drain.wait_zero().await;
        Ok(())
    }
}
