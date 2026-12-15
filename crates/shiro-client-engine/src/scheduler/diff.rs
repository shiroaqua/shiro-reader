//! Internal 8-region snapshot loader and deterministic diff engine (`§1.4.4` / `Rule G-9(3)`).

use std::collections::BTreeMap;

use crate::{
    ClientEngineError,
    db::{ClientReadPool, projections},
    scheduler::regions::{RegionBatchDiffPayload, RegionKind, RegionSnapshotPayload},
};

/// Loads a single region's full snapshot inside one zero-hydration read transaction.
pub(crate) async fn load_region_snapshot(
    pool: &ClientReadPool,
    region: RegionKind,
) -> Result<RegionSnapshotPayload, ClientEngineError> {
    match region {
        RegionKind::Bookshelf => Ok(RegionSnapshotPayload::Bookshelf(projections::query_bookshelf_cards(pool).await?)),
        RegionKind::ArchivedBooks => Ok(RegionSnapshotPayload::ArchivedBooks(projections::query_archived_books(pool).await?)),
        RegionKind::BookTagIndex => Ok(RegionSnapshotPayload::BookTagIndex(projections::query_book_tag_index(pool).await?)),
        RegionKind::Bookmarks(book_id) => Ok(RegionSnapshotPayload::Bookmarks {
            book_id,
            items: projections::query_book_bookmarks(pool, book_id).await?,
        }),
        RegionKind::BookSpans(book_id) => Ok(RegionSnapshotPayload::BookSpans {
            book_id,
            items: projections::query_book_spans(pool, book_id).await?,
        }),
        RegionKind::GroupTree => Ok(RegionSnapshotPayload::GroupTree(projections::query_group_tree(pool).await?)),
        RegionKind::TagTree => Ok(RegionSnapshotPayload::TagTree(projections::query_tag_tree(pool).await?)),
        RegionKind::BookDetail(book_id) => Ok(RegionSnapshotPayload::BookDetail {
            book_id,
            detail: projections::query_book_detail(pool, book_id).await?.map(Box::new),
        }),
    }
}

/// Computes a deterministic incremental diff between two region snapshots.
/// Returns `None` when there is zero net change to suppress redundant UI frames.
pub(crate) fn compute_region_batch_diff(
    previous: &RegionSnapshotPayload,
    current: &RegionSnapshotPayload,
) -> Option<RegionBatchDiffPayload> {
    let replace = || Some(RegionBatchDiffPayload::ReplaceSnapshot(current.clone()));
    match current {
        RegionSnapshotPayload::Bookshelf(curr) => {
            if let RegionSnapshotPayload::Bookshelf(prev) = previous {
                diff_keyed(prev, curr, |c| c.id, |upserted, removed| RegionBatchDiffPayload::Bookshelf { upserted, removed })
            } else {
                replace()
            }
        }
        RegionSnapshotPayload::ArchivedBooks(curr) => {
            if let RegionSnapshotPayload::ArchivedBooks(prev) = previous {
                diff_keyed(prev, curr, |c| c.id, |upserted, removed| RegionBatchDiffPayload::ArchivedBooks { upserted, removed })
            } else {
                replace()
            }
        }
        RegionSnapshotPayload::BookTagIndex(curr) => {
            if let RegionSnapshotPayload::BookTagIndex(prev) = previous {
                diff_keyed(prev, curr, |b| (b.book_id, b.tag_id), |upserted, removed| RegionBatchDiffPayload::BookTagIndex { upserted, removed })
            } else {
                replace()
            }
        }
        RegionSnapshotPayload::Bookmarks { book_id, items: curr } => {
            if let RegionSnapshotPayload::Bookmarks { book_id: prev_id, items: prev } = previous && prev_id == book_id {
                let book_id = *book_id;
                diff_keyed(prev, curr, |i| i.id, |upserted, removed| RegionBatchDiffPayload::Bookmarks { book_id, upserted, removed })
            } else {
                replace()
            }
        }
        RegionSnapshotPayload::BookSpans { book_id, items: curr } => {
            if let RegionSnapshotPayload::BookSpans { book_id: prev_id, items: prev } = previous && prev_id == book_id {
                let book_id = *book_id;
                diff_keyed(prev, curr, |i| i.id, |upserted, removed| RegionBatchDiffPayload::BookSpans { book_id, upserted, removed })
            } else {
                replace()
            }
        }
        RegionSnapshotPayload::GroupTree(_)
        | RegionSnapshotPayload::TagTree(_)
        | RegionSnapshotPayload::BookDetail { .. } => {
            if previous == current { None } else { replace() }
        }
    }
}

fn diff_keyed<K: Ord + Copy, T: Clone + PartialEq>(
    previous: &[T],
    current: &[T],
    key_of: impl Fn(&T) -> K,
    build: impl FnOnce(Vec<T>, Vec<K>) -> RegionBatchDiffPayload,
) -> Option<RegionBatchDiffPayload> {
    let prev_map: BTreeMap<K, &T> = previous.iter().map(|item| (key_of(item), item)).collect();
    let curr_map: BTreeMap<K, &T> = current.iter().map(|item| (key_of(item), item)).collect();
    let upserted: Vec<T> =
        curr_map.iter().filter(|&(k, v)| prev_map.get(k) != Some(v)).map(|(_, v)| (*v).clone()).collect();
    let removed: Vec<K> = prev_map.keys().copied().filter(|k| !curr_map.contains_key(k)).collect();
    if upserted.is_empty() && removed.is_empty() { None } else { Some(build(upserted, removed)) }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, num::NonZeroUsize, sync::Arc, time::Duration};
    use shiro_domain::{BookId, TagId, Timestamp};
    use shiro_protocol::NonZeroDuration;
    use shiro_sqlite_models::{ConnectionDrainBarrier, SqliteDriverConfig};
    use shiro_sync_kernel::{Footprint, StateSliceId};
    use super::*;
    use crate::{db::{BookTagBindingView, ClientWriteDb}, scheduler::map_footprint_to_regions};

    fn binding(book: u128, tag: u128, value: Option<&str>) -> BookTagBindingView {
        BookTagBindingView {
            book_id: BookId::from_uuid(uuid::Uuid::from_u128(book)),
            tag_id: TagId::from_uuid(uuid::Uuid::from_u128(tag)),
            value: value.map(str::to_owned),
            created_at: Timestamp::from_millis(1), updated_at: Timestamp::from_millis(1),
        }
    }

    #[test]
    fn footprint_mapping_and_diff_engine_are_deterministic() {
        let (b1, b2) = (BookId::from_uuid(uuid::Uuid::from_u128(1)), BookId::from_uuid(uuid::Uuid::from_u128(2)));
        let fp = Footprint { slices: BTreeSet::from([StateSliceId::GroupTree, StateSliceId::TagTree, StateSliceId::BookSlice(b1)]) };
        assert_eq!(map_footprint_to_regions(&fp), vec![
            RegionKind::GroupTree, RegionKind::Bookshelf, RegionKind::ArchivedBooks,
            RegionKind::TagTree, RegionKind::BookTagIndex,
            RegionKind::Bookmarks(b1), RegionKind::BookSpans(b1), RegionKind::BookDetail(b1),
        ]);
        let prev = RegionSnapshotPayload::BookTagIndex(vec![binding(2, 1, Some("a")), binding(1, 1, None)]);
        let same = RegionSnapshotPayload::BookTagIndex(vec![binding(1, 1, None), binding(2, 1, Some("a"))]);
        assert_eq!(compute_region_batch_diff(&prev, &same), None);
        let next = RegionSnapshotPayload::BookTagIndex(vec![binding(3, 1, None), binding(2, 1, Some("b"))]);
        assert_eq!(compute_region_batch_diff(&prev, &next), Some(RegionBatchDiffPayload::BookTagIndex {
            upserted: vec![binding(2, 1, Some("b")), binding(3, 1, None)],
            removed: vec![(b1, TagId::from_uuid(uuid::Uuid::from_u128(1)))],
        }));
        let bm1 = RegionSnapshotPayload::Bookmarks { book_id: b1, items: Vec::new() };
        let bm2 = RegionSnapshotPayload::Bookmarks { book_id: b2, items: Vec::new() };
        let sp1 = RegionSnapshotPayload::BookSpans { book_id: b1, items: Vec::new() };
        let sp2 = RegionSnapshotPayload::BookSpans { book_id: b2, items: Vec::new() };
        let bd1 = RegionSnapshotPayload::BookDetail { book_id: b1, detail: None };
        let bd2 = RegionSnapshotPayload::BookDetail { book_id: b2, detail: None };
        assert_eq!(compute_region_batch_diff(&bm1, &bm2), Some(RegionBatchDiffPayload::ReplaceSnapshot(bm2)));
        assert_eq!(compute_region_batch_diff(&sp1, &sp2), Some(RegionBatchDiffPayload::ReplaceSnapshot(sp2)));
        assert_eq!(compute_region_batch_diff(&bm1, &sp1), Some(RegionBatchDiffPayload::ReplaceSnapshot(sp1)));
        assert_eq!(compute_region_batch_diff(&bd1, &bd1), None);
        assert_eq!(compute_region_batch_diff(&bd1, &bd2), Some(RegionBatchDiffPayload::ReplaceSnapshot(bd2)));
    }

    #[tokio::test]
    async fn load_region_snapshot_covers_all_eight_regions() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let cfg = SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_secs(2))?,
            read_pool_max_connections: NonZeroUsize::new(2).ok_or("non-zero")?,
        };
        let db_path = dir.path().join("sched_diff.db");
        let write_db = ClientWriteDb::open(&db_path, &cfg).await?;
        let drain = ConnectionDrainBarrier::new();
        let pool = ClientReadPool::open(&db_path, &cfg, Arc::clone(&drain)).await?;
        let b1 = BookId::from_uuid(uuid::Uuid::from_u128(9));
        for region in [
            RegionKind::Bookshelf, RegionKind::ArchivedBooks, RegionKind::BookTagIndex,
            RegionKind::Bookmarks(b1), RegionKind::BookSpans(b1),
            RegionKind::GroupTree, RegionKind::TagTree, RegionKind::BookDetail(b1),
        ] {
            let snap = load_region_snapshot(&pool, region).await?;
            assert_eq!(compute_region_batch_diff(&snap, &snap), None);
        }
        drop(pool);
        drain.wait_zero().await;
        write_db.into_drain_barrier().1.wait_zero().await;
        Ok(())
    }
}
