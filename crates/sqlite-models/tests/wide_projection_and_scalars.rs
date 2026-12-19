#![cfg(test)]
mod common;

use std::{collections::BTreeSet, num::NonZeroUsize};
use common::{
    book_id, bookmark_id, cmd_id, epub_bookmark_locator, epub_highlight_locator, group_id, hash_b,
    hlc, insert_work_book, insert_work_group, open_migrated_client_dbs, span_id, tag_id, ts,
    uuid_n, yellow_appearance,
};
use domain::{
    AnnotationId, ArchiveState, BookAuthor, BookId, BookTitle, BookType, BookmarkLocator,
    ContentHash, FileSize, GroupId, GroupName, HighlightAppearance, HighlightLocator, PageCount,
    TagValueRule, Timestamp,
};
use protocol::{ChainHash, NonEmptyVec};
use protocol::{
    CommandEnvelope, DepKind, Hlc, LibraryCommand, OutboxStatus, PushBatchId, RichGroupTombstone,
    TagTombstone,
};
use sqlite_models::{
    MAX_COLS_PER_MODEL, PersistedScalarError,
    scalars::{
        DbBookAuthors, DbBookId, DbBookType, DbBookmarkLocator, DbCanonicalEnvelope, DbChainHash,
        DbContentHash, DbDepKind, DbFileSize, DbGroupId, DbHighlightAppearance, DbHighlightLocator,
        DbHlc, DbOutboxStatusTag, DbPageCount, DbTagValueRule, DbTimestamp, DbTombstoneKind,
    },
    work_models,
};
use sync_kernel::Tombstone;
use tempfile::tempdir;
use toasty::schema::Load;
use toasty_core::{driver::operation::TransactionMode, stmt::{Value, ValueRecord}};

/// Rule G-10(1): Named 10-column flat tuple projection alias (toasty 0.12.0 supports up to 16 flat columns).
type BookTenColumnProjection = (
    DbBookId, Option<DbGroupId>, String, DbContentHash, DbBookType,
    DbFileSize, DbPageCount, bool, DbTimestamp, DbTimestamp,
);

/// Rule G-10(1) & Appendix B.2: Widest table in ShiroReader (`TombstoneRecord`, 12 == `MAX_COLS_PER_MODEL`).
type TombstoneTwelveColumnProjection = (
    String, DbTombstoneKind, String, String, Option<DbBookId>, DbHlc,
    Option<String>, Option<String>, Option<DbTimestamp>, Option<DbTimestamp>,
    Option<bool>, Option<DbTimestamp>,
);

fn load_embed_bytes<T: Load<Output = T>>(bytes: Vec<u8>) -> T {
    T::load(Value::Record(ValueRecord::from_vec(vec![Value::Bytes(bytes)]))).unwrap()
}

fn load_embed_str<T: Load<Output = T>>(raw: &str) -> T {
    T::load(Value::Record(ValueRecord::from_vec(vec![Value::String(raw.to_owned())]))).unwrap()
}

#[tokio::test]
async fn toasty_ten_column_flat_tuple_projection_round_trips_into_pure_domain_fields() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, mut ro_db, _barrier) = open_migrated_client_dbs(&db_path).await;
    let (g1, b1) = (group_id(1), book_id(1));
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        insert_work_group(&mut tx, g1, None, "Shelf", false, 1_000).await.unwrap();
        insert_work_book(&mut tx, b1, Some(g1), 0xAB, "Hyperion", false, 2_000).await.unwrap();
        tx.commit().await.unwrap();
    }

    let mut rtx = ro_db.transaction_builder().read_only(true).begin().await.unwrap();
    let f = work_models::BookRecord::fields();
    let rows: Vec<BookTenColumnProjection> = work_models::BookRecord::all()
        .select((
            f.id(), f.group_id(), f.title(), f.file_hash(), f.book_type(),
            f.file_size(), f.page_count(), f.archived(), f.created_at(), f.updated_at(),
        ))
        .exec(&mut rtx).await.unwrap();
    rtx.commit().await.unwrap();

    assert_eq!(rows.len(), 1);
    let (raw_id, raw_gid, title, raw_hash, raw_type, raw_size, raw_pages, archived, raw_created, raw_updated) =
        rows.into_iter().next().unwrap();
    assert_eq!((BookId::from(raw_id), raw_gid.map(GroupId::from), title.as_str()), (b1, Some(g1), "Hyperion"));
    assert_eq!(ContentHash::try_from(raw_hash).unwrap(), hash_b(0xAB));
    assert_eq!(BookType::try_from(raw_type).unwrap(), BookType::Epub);
    assert_eq!((FileSize::from(raw_size).as_u64(), PageCount::from(raw_pages).as_u32(), archived), (4096, 120, false));
    assert_eq!((Timestamp::from(raw_created), Timestamp::from(raw_updated)), (ts(2_000), ts(2_000)));
}

#[tokio::test]
async fn toasty_twelve_column_max_width_tombstone_flat_tuple_projection_round_trips() {
    assert_eq!(MAX_COLS_PER_MODEL.get(), 12);
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, mut ro_db, _barrier) = open_migrated_client_dbs(&db_path).await;

    let (g_del, g_parent, b_ann) = (group_id(50), group_id(51), book_id(50));
    let (del_hlc_group, del_hlc_ann) = (hlc(9_000, 3, 1), hlc(9_500, 1, 2));
    let rich_tomb = Tombstone::RichGroup(RichGroupTombstone {
        group_id: g_del, deleted_hlc: del_hlc_group,
        last_name: GroupName::parse("ArchivedShelf".into()).unwrap(), last_parent_id: Some(g_parent),
        last_created_at: ts(1_000), last_updated_at: ts(2_000),
        last_archive_state: ArchiveState::Archived { archived_at: ts(2_500) },
    });
    let ann_tomb = Tombstone::Annotation {
        book_id: b_ann, annotation_id: AnnotationId::Bookmark(bookmark_id(50)), deleted_hlc: del_hlc_ann,
    };
    let (rich_kind, ann_kind) = (DbTombstoneKind::from(&rich_tomb), DbTombstoneKind::from(&ann_tomb));

    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        work_models::TombstoneRecord::create()
            .tombstone_key(format!("group:{}", g_del.into_inner())).kind(rich_kind.clone())
            .slice_scope("group_tree".to_owned()).entity_id(g_del.into_inner().to_string()).parent_book_id(None)
            .deleted_hlc(DbHlc::from(del_hlc_group)).last_name(Some("ArchivedShelf".to_owned()))
            .last_parent_id(Some(g_parent.into_inner().to_string())).last_created_at(Some(DbTimestamp::from(ts(1_000))))
            .last_updated_at(Some(DbTimestamp::from(ts(2_000)))).last_archived(Some(true))
            .last_archived_at(Some(DbTimestamp::from(ts(2_500))))
            .exec(&mut tx).await.unwrap();
        work_models::TombstoneRecord::create()
            .tombstone_key(format!("ann:{}:{}", b_ann.into_inner(), bookmark_id(50).into_inner())).kind(ann_kind.clone())
            .slice_scope(format!("book:{}", b_ann.into_inner())).entity_id(bookmark_id(50).into_inner().to_string())
            .parent_book_id(Some(DbBookId::from(b_ann))).deleted_hlc(DbHlc::from(del_hlc_ann))
            .last_name(None).last_parent_id(None).last_created_at(None)
            .last_updated_at(None).last_archived(None).last_archived_at(None)
            .exec(&mut tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    let mut rtx = ro_db.transaction_builder().read_only(true).begin().await.unwrap();
    let f = work_models::TombstoneRecord::fields();
    let rows: Vec<TombstoneTwelveColumnProjection> = work_models::TombstoneRecord::all()
        .select((
            f.tombstone_key(), f.kind(), f.slice_scope(), f.entity_id(), f.parent_book_id(),
            f.deleted_hlc(), f.last_name(), f.last_parent_id(), f.last_created_at(),
            f.last_updated_at(), f.last_archived(), f.last_archived_at(),
        ))
        .exec(&mut rtx).await.unwrap();
    rtx.commit().await.unwrap();

    assert_eq!(rows.len(), 2);
    let rich_row = rows.iter().find(|r| r.0 == format!("group:{}", g_del.into_inner())).unwrap();
    assert_eq!((&rich_row.1, rich_row.2.as_str(), rich_row.3.as_str()), (&rich_kind, "group_tree", g_del.into_inner().to_string().as_str()));
    assert_eq!((rich_row.4, Hlc::try_from(rich_row.5.clone()).unwrap()), (None, del_hlc_group));
    assert_eq!((rich_row.6.as_deref(), rich_row.7.as_deref()), (Some("ArchivedShelf"), Some(g_parent.into_inner().to_string().as_str())));
    assert_eq!((rich_row.8.map(Timestamp::from), rich_row.9.map(Timestamp::from)), (Some(ts(1_000)), Some(ts(2_000))));
    assert_eq!((rich_row.10, rich_row.11.map(Timestamp::from)), (Some(true), Some(ts(2_500))));

    let ann_row = rows.iter().find(|r| r.0.starts_with("ann:")).unwrap();
    assert_eq!((&ann_row.1, ann_row.4.map(BookId::from), Hlc::try_from(ann_row.5.clone()).unwrap()), (&ann_kind, Some(b_ann), del_hlc_ann));
}

#[test]
fn db_hlc_big_endian_encoding_matches_hlc_total_order_and_round_trips() {
    let ordered = [hlc(1_000, 0, 1), hlc(1_000, 1, 1), hlc(1_000, 1, 2), hlc(1_001, 0, 1)];
    for pair in ordered.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        assert!(a < b && a.to_be_bytes() < b.to_be_bytes());
        let (db_a, db_b) = (DbHlc::from(a), DbHlc::from(b));
        assert_eq!(db_a, load_embed_bytes::<DbHlc>(a.to_be_bytes().to_vec()));
        assert_eq!(db_b, load_embed_bytes::<DbHlc>(b.to_be_bytes().to_vec()));
        assert_eq!((Hlc::try_from(db_a).unwrap(), Hlc::try_from(db_b).unwrap()), (a, b));
    }
}

#[tokio::test]
async fn toasty_sqlite_blob_range_filter_matches_hlc_total_order() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("client.db");
    let (mut rw_db, mut ro_db, _barrier) = open_migrated_client_dbs(&db_path).await;
    let (h1, h2, h3, h4) = (hlc(1_000, 0, 1), hlc(1_000, 1, 1), hlc(1_000, 1, 2), hlc(1_001, 0, 1));
    {
        let mut tx = rw_db.transaction_builder().mode(TransactionMode::Immediate).begin().await.unwrap();
        for (key, h) in [("k3", h3), ("k1", h1), ("k4", h4), ("k2", h2)] {
            work_models::AttrHlcRecord::create()
                .attr_key(key.to_owned()).slice_scope("group_tree".to_owned())
                .entity_scope("group:1".to_owned()).hlc(DbHlc::from(h))
                .exec(&mut tx).await.unwrap();
        }
        tx.commit().await.unwrap();
    }
    let mut rtx = ro_db.transaction_builder().read_only(true).begin().await.unwrap();
    let rows = work_models::AttrHlcRecord::filter(work_models::AttrHlcRecord::fields().hlc().gt(DbHlc::from(h2)))
        .exec(&mut rtx).await.unwrap();
    rtx.commit().await.unwrap();
    let mut hit: Vec<Hlc> = rows.into_iter().map(|r| Hlc::try_from(r.hlc).unwrap()).collect();
    hit.sort();
    assert_eq!(hit, vec![h3, h4], "SQLite BLOB gt filter on DbHlc MUST match exact Hlc order");
}

#[test]
fn valid_and_corrupted_persisted_scalars_enforce_tryfrom_error_boundaries() {
    // 1) Lossless positive round-trips across all Db* value scalars, enum tags, and tombstone kinds
    let env = CommandEnvelope {
        command_id: cmd_id(1), precondition_cmd_ids: Vec::new(), occurred_at: ts(500), hlc: hlc(500, 0, 1),
        command: LibraryCommand::SetBookTitle { book_id: book_id(1), title: BookTitle::parse("Valid".into()).unwrap() },
    };
    assert_eq!(CommandEnvelope::try_from(DbCanonicalEnvelope::from(&env)).unwrap(), env);
    assert_eq!(BookType::try_from(DbBookType::from(BookType::Epub)).unwrap(), BookType::Epub);
    assert_eq!(BookType::try_from(DbBookType::from(BookType::Pdf)).unwrap(), BookType::Pdf);
    assert_eq!(DepKind::try_from(DbDepKind::from(DepKind::HardPrecondition)).unwrap(), DepKind::HardPrecondition);
    assert_eq!(DepKind::try_from(DbDepKind::from(DepKind::OrderingBarrier)).unwrap(), DepKind::OrderingBarrier);
    assert_eq!(TagValueRule::try_from(DbTagValueRule::from(&TagValueRule::FlagOnly)).unwrap(), TagValueRule::FlagOnly);

    let bm = epub_bookmark_locator("ch1.xhtml", "epubcfi(/6/2!/4/2:0)");
    assert_eq!(BookmarkLocator::try_from(DbBookmarkLocator::from(&bm)).unwrap(), bm);
    let hl = epub_highlight_locator("ch1.xhtml", "epubcfi(/6/2,/1:0,/1:8)");
    assert_eq!(HighlightLocator::try_from(DbHighlightLocator::from(&hl)).unwrap(), hl);
    let app = yellow_appearance();
    assert_eq!(HighlightAppearance::try_from(DbHighlightAppearance::from(&app)).unwrap(), app);

    let authors = vec![BookAuthor::parse("Frank Herbert".into()).unwrap(), BookAuthor::parse("Brian Herbert".into()).unwrap()];
    let db_authors = DbBookAuthors::from(authors.as_slice());
    assert_eq!(Vec::<BookAuthor>::try_from(db_authors.clone()).unwrap(), authors);
    assert_eq!(db_authors.try_into_view().unwrap().as_slice(), &["Frank Herbert".to_owned(), "Brian Herbert".to_owned()]);

    // All 4 OutboxStatus states -> DbOutboxStatusTag::parse_tag()
    let status_samples = [
        OutboxStatus::BlockedOnAsset { pending_blobs: NonEmptyVec::singleton(hash_b(1)) },
        OutboxStatus::BlockedOnCausal { unmet_parent_count: NonZeroUsize::new(2).unwrap() },
        OutboxStatus::Queued { ever_sent: false },
        OutboxStatus::InFlight { push_batch_id: PushBatchId::from_uuid(uuid_n(0x9001)) },
    ];
    let mut status_tags = BTreeSet::new();
    for st in &status_samples {
        let tag = DbOutboxStatusTag::from(st);
        let parsed = tag.parse_tag().unwrap();
        assert_eq!((parsed, load_embed_str::<DbOutboxStatusTag>(parsed).parse_tag().unwrap()), (tag.as_str(), parsed));
        assert!(status_tags.insert(parsed));
    }
    assert_eq!(status_tags.len(), 4);
    assert_eq!(
        DbOutboxStatusTag::from(&OutboxStatus::Queued { ever_sent: true }).parse_tag().unwrap(),
        DbOutboxStatusTag::from(&OutboxStatus::Queued { ever_sent: false }).parse_tag().unwrap()
    );

    // All 4 Tombstone kinds -> DbTombstoneKind::parse_kind()
    let tomb_samples = [
        Tombstone::Book { book_id: book_id(1), deleted_hlc: hlc(100, 0, 1) },
        Tombstone::RichGroup(RichGroupTombstone {
            group_id: group_id(1), deleted_hlc: hlc(101, 0, 1), last_name: GroupName::parse("G".into()).unwrap(),
            last_parent_id: None, last_created_at: ts(10), last_updated_at: ts(20), last_archive_state: ArchiveState::Active,
        }),
        Tombstone::Tag(TagTombstone { tag_id: tag_id(1), deleted_hlc: hlc(102, 0, 1), last_parent_id: None }),
        Tombstone::Annotation { book_id: book_id(1), annotation_id: AnnotationId::Bookmark(bookmark_id(1)), deleted_hlc: hlc(103, 0, 1) },
    ];
    let mut tomb_kinds = BTreeSet::new();
    for tomb in &tomb_samples {
        let kind = DbTombstoneKind::from(tomb);
        let parsed = kind.parse_kind().unwrap();
        assert_eq!((parsed, load_embed_str::<DbTombstoneKind>(parsed).parse_kind().unwrap()), (kind.as_str(), parsed));
        assert!(tomb_kinds.insert(parsed));
    }
    assert_eq!(tomb_kinds.len(), 4);
    assert_eq!(
        DbTombstoneKind::from(&Tombstone::Annotation {
            book_id: book_id(1), annotation_id: AnnotationId::Span(span_id(1)), deleted_hlc: hlc(104, 0, 1),
        }).parse_kind().unwrap(),
        DbTombstoneKind::from(&tomb_samples[3]).parse_kind().unwrap()
    );

    // 2) Structured PersistedScalarError variants for invalid lengths, enums, JSON, domain invariants, & envelope
    assert!(matches!(ContentHash::try_from(load_embed_bytes::<DbContentHash>(vec![0xAA; 31])), Err(PersistedScalarError::InvalidContentHashLen { expected: 32, actual: 31 })));
    assert!(matches!(ChainHash::try_from(load_embed_bytes::<DbChainHash>(vec![0xBB; 16])), Err(PersistedScalarError::InvalidChainHashLen { expected: 32, actual: 16 })));
    assert!(matches!(Hlc::try_from(load_embed_bytes::<DbHlc>(vec![0xCC; 25])), Err(PersistedScalarError::InvalidHlcLen { expected: 26, actual: 25 })));
    assert!(matches!(BookType::try_from(load_embed_str::<DbBookType>("MOBI")), Err(PersistedScalarError::InvalidBookType { .. })));
    assert!(matches!(DepKind::try_from(load_embed_str::<DbDepKind>("soft_hint")), Err(PersistedScalarError::InvalidDepKind { .. })));
    assert!(matches!(load_embed_str::<DbOutboxStatusTag>("unknown_state").parse_tag(), Err(PersistedScalarError::InvalidOutboxStatusTag { .. })));
    assert!(matches!(load_embed_str::<DbTombstoneKind>("ghost").parse_kind(), Err(PersistedScalarError::InvalidTombstoneKind { .. })));
    assert!(matches!(load_embed_str::<DbBookAuthors>("{not-a-json-array").try_into_view(), Err(PersistedScalarError::InvalidJsonPayload { .. })));
    assert!(matches!(Vec::<BookAuthor>::try_from(load_embed_str::<DbBookAuthors>(r#"[""]"#)), Err(PersistedScalarError::InvalidDomainValue { .. })));
    assert!(matches!(Vec::<BookAuthor>::try_from(load_embed_str::<DbBookAuthors>(r#"["   "]"#)), Err(PersistedScalarError::InvalidDomainValue { .. })));
    assert!(matches!(TagValueRule::try_from(load_embed_str::<DbTagValueRule>("{bad")), Err(PersistedScalarError::InvalidJsonPayload { .. })));
    assert!(matches!(BookmarkLocator::try_from(load_embed_str::<DbBookmarkLocator>("{bad")), Err(PersistedScalarError::InvalidJsonPayload { .. })));
    assert!(matches!(HighlightLocator::try_from(load_embed_str::<DbHighlightLocator>("{bad")), Err(PersistedScalarError::InvalidJsonPayload { .. })));
    assert!(matches!(HighlightAppearance::try_from(load_embed_str::<DbHighlightAppearance>("{bad")), Err(PersistedScalarError::InvalidJsonPayload { .. })));
    assert!(matches!(CommandEnvelope::try_from(load_embed_bytes::<DbCanonicalEnvelope>(b"{bad".to_vec())), Err(PersistedScalarError::InvalidCanonicalEnvelope { .. })));
    assert!(matches!(CommandEnvelope::try_from(load_embed_bytes::<DbCanonicalEnvelope>(b"{}".to_vec())), Err(PersistedScalarError::InvalidCanonicalEnvelope { .. })));
}
