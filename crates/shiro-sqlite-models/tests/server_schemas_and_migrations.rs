#![cfg(test)]
mod common;

use std::sync::Arc;
use common::{book_id, bookmark_id, chain_b, device_id, driver_cfg, epub_bookmark_locator, group_id, hash_b, hlc, tag_id, ts, uuid_n};
use shiro_domain::{BookType, FileSize, PageCount, ServerId, SessionId, TagValueRule, UserId};
use shiro_protocol::ServerSeq;
use shiro_sqlite_models::{
    ConnectionDrainBarrier, SchemaKind, ShiroSqliteDriver, Tier2MigrationSpec,
    apply_tier2_migrations, initial_migration_for,
    migrations::{
        MIGRATION_CLIENT_0001_SQL, MIGRATION_SERVER_IDENTITY_0001_SQL,
        MIGRATION_SERVER_PROJ_0001_SQL,
    },
    proj_models,
    scalars::{
        DbBookId, DbBookType, DbBookmarkId, DbBookmarkLocator, DbChainHash, DbContentHash,
        DbDeviceId, DbFileSize, DbGroupId, DbHlc, DbPageCount, DbServerId, DbServerSeq,
        DbSessionId, DbTagId, DbTagValueRule, DbTimestamp, DbUserId,
    },
    server_identity_models::{AuthSessionRecord, SystemIdentityRecord, UserRecord},
    server_proj_meta_models::ProjectionMetaRecord,
};
use tempfile::tempdir;

#[test]
fn initial_migration_for_maps_all_three_schema_kinds() {
    let client = initial_migration_for(SchemaKind::Client);
    assert_eq!(
        client,
        Tier2MigrationSpec {
            name: "client_0001_initial",
            sql: MIGRATION_CLIENT_0001_SQL,
        }
    );
    assert!(!client.sql.trim().is_empty());

    let proj = initial_migration_for(SchemaKind::ServerProjection);
    assert_eq!(
        proj,
        Tier2MigrationSpec {
            name: "server_proj_0001_initial",
            sql: MIGRATION_SERVER_PROJ_0001_SQL,
        }
    );
    assert!(!proj.sql.trim().is_empty());

    let ident = initial_migration_for(SchemaKind::ServerIdentity);
    assert_eq!(
        ident,
        Tier2MigrationSpec {
            name: "server_identity_0001_initial",
            sql: MIGRATION_SERVER_IDENTITY_0001_SQL,
        }
    );
    assert!(!ident.sql.trim().is_empty());
}

#[tokio::test]
async fn server_projection_schema_enforces_dual_partial_unique_and_projection_meta_roundtrip() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("library.db");
    let cfg = driver_cfg();
    apply_tier2_migrations(&db_path, SchemaKind::ServerProjection, cfg).await.unwrap();

    let barrier = ConnectionDrainBarrier::new();
    let driver = ShiroSqliteDriver::open_read_write(&db_path, cfg, Arc::clone(&barrier)).unwrap();
    let mut db = toasty::Db::builder()
        .models(toasty::models!(
            proj_models::BookRecord, proj_models::BookMetadataRecord, proj_models::BookGroupRecord,
            proj_models::TagDefinitionRecord, proj_models::BookTagRecord,
            proj_models::BookBookmarkRecord, proj_models::BookSpanRecord,
            proj_models::BookSpanSectionRecord, proj_models::AttrHlcRecord,
            proj_models::TombstoneRecord, ProjectionMetaRecord,
        ))
        .max_pool_size(1)
        .build(driver)
        .await
        .unwrap();

    // 1) proj_models::BookGroupRecord root & child partial unique (including archived == true)
    let g_root = group_id(1);
    let g_other = group_id(2);
    let mk_group = |id, parent: Option<shiro_domain::GroupId>, name: &str, archived: bool| {
        proj_models::BookGroupRecord::create()
            .id(DbGroupId::from(id)).parent_id(parent.map(DbGroupId::from)).name(name.to_owned())
            .archived(archived).archived_at(archived.then_some(DbTimestamp::from(ts(1_000))))
            .created_at(DbTimestamp::from(ts(1_000))).updated_at(DbTimestamp::from(ts(1_000)))
    };
    mk_group(g_root, None, "ProjRoot", true).exec(&mut db).await.unwrap();
    assert!(mk_group(group_id(3), None, "ProjRoot", false).exec(&mut db).await.is_err());
    mk_group(g_other, None, "ProjOther", false).exec(&mut db).await.unwrap();
    mk_group(group_id(4), Some(g_root), "Sub", true).exec(&mut db).await.unwrap();
    assert!(mk_group(group_id(5), Some(g_root), "Sub", false).exec(&mut db).await.is_err());
    mk_group(group_id(6), Some(g_other), "Sub", false).exec(&mut db).await.unwrap();

    // 2) proj_models::BookRecord root & grouped partial unique (including archived == true)
    let b_root = book_id(1);
    let mk_book = |id, group: Option<shiro_domain::GroupId>, seed: u8, title: &str, archived: bool| {
        proj_models::BookRecord::create()
            .id(DbBookId::from(id)).group_id(group.map(DbGroupId::from))
            .file_hash(DbContentHash::from(hash_b(seed))).book_type(DbBookType::from(BookType::Pdf))
            .file_size(DbFileSize::from(FileSize::try_new(2048).unwrap()))
            .page_count(DbPageCount::from(PageCount::new(40))).title(title.to_owned())
            .archived(archived).archived_at(archived.then_some(DbTimestamp::from(ts(2_000))))
            .created_at(DbTimestamp::from(ts(2_000))).updated_at(DbTimestamp::from(ts(2_000)))
    };
    mk_book(b_root, None, 1, "Foundation", true).exec(&mut db).await.unwrap();
    assert!(mk_book(book_id(2), None, 2, "Foundation", false).exec(&mut db).await.is_err());
    mk_book(book_id(3), Some(g_root), 3, "Foundation", true).exec(&mut db).await.unwrap();
    assert!(mk_book(book_id(4), Some(g_root), 4, "Foundation", false).exec(&mut db).await.is_err());
    mk_book(book_id(5), Some(g_other), 5, "Foundation", false).exec(&mut db).await.unwrap();

    // 3) proj_models::TagDefinitionRecord root & child partial unique
    let t_root = tag_id(1);
    let t_other = tag_id(2);
    let rule = DbTagValueRule::from(&TagValueRule::FlagOnly);
    let mk_tag = |id, parent: Option<shiro_domain::TagId>, name: &str| {
        proj_models::TagDefinitionRecord::create()
            .id(DbTagId::from(id)).parent_id(parent.map(DbTagId::from)).name(name.to_owned())
            .color("#223344".to_owned()).value_rule(rule.clone())
            .created_at(DbTimestamp::from(ts(3_000))).updated_at(DbTimestamp::from(ts(3_000)))
    };
    mk_tag(t_root, None, "Genre").exec(&mut db).await.unwrap();
    assert!(mk_tag(tag_id(3), None, "Genre").exec(&mut db).await.is_err());
    mk_tag(t_other, None, "Status").exec(&mut db).await.unwrap();
    mk_tag(tag_id(4), Some(t_root), "Epic").exec(&mut db).await.unwrap();
    assert!(mk_tag(tag_id(5), Some(t_root), "Epic").exec(&mut db).await.is_err());
    mk_tag(tag_id(6), Some(t_other), "Epic").exec(&mut db).await.unwrap();

    // Co-located distinct bookmarks allowed on proj_models::BookBookmarkRecord too.
    let loc = DbBookmarkLocator::from(&epub_bookmark_locator("ch1.xhtml", "epubcfi(/6/2!/4/2:0)"));
    for idx in 1u128..=2 {
        proj_models::BookBookmarkRecord::create()
            .id(DbBookmarkId::from(bookmark_id(idx))).book_id(DbBookId::from(b_root))
            .locator(loc.clone()).progression(Some(0.5)).label(None)
            .created_at(DbTimestamp::from(ts(3_500))).updated_at(DbTimestamp::from(ts(3_500)))
            .exec(&mut db).await.unwrap();
    }
    assert_eq!(proj_models::BookBookmarkRecord::all().exec(&mut db).await.unwrap().len(), 2);

    // 4) ProjectionMetaRecord create, read, update, and verify round-trip
    let h1 = hlc(10_000, 1, 1);
    ProjectionMetaRecord::create()
        .singleton_id(1)
        .projected_seq(DbServerSeq::from(ServerSeq::ZERO))
        .projected_chain_hash(None)
        .projected_max_hlc(DbHlc::from(h1))
        .exec(&mut db)
        .await
        .unwrap();

    let h2 = hlc(20_000, 2, 1);
    let ch2 = DbChainHash::from(chain_b(0x77));
    ProjectionMetaRecord::filter(ProjectionMetaRecord::fields().singleton_id().eq(1))
        .update()
        .projected_seq(DbServerSeq::from(ServerSeq::new(42)))
        .projected_chain_hash(Some(ch2.clone()))
        .projected_max_hlc(DbHlc::from(h2))
        .exec(&mut db)
        .await
        .unwrap();

    let metas = ProjectionMetaRecord::all().exec(&mut db).await.unwrap();
    assert_eq!(metas.len(), 1);
    assert_eq!(ServerSeq::from(metas[0].projected_seq), ServerSeq::new(42));
    assert_eq!(metas[0].projected_chain_hash, Some(ch2));
    assert_eq!(metas[0].projected_max_hlc, DbHlc::from(h2));
}

#[tokio::test]
async fn server_identity_schema_enforces_username_and_refresh_token_uniqueness() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("identity.db");
    let cfg = driver_cfg();
    apply_tier2_migrations(&db_path, SchemaKind::ServerIdentity, cfg).await.unwrap();

    let barrier = ConnectionDrainBarrier::new();
    let driver = ShiroSqliteDriver::open_read_write(&db_path, cfg, Arc::clone(&barrier)).unwrap();
    let mut db = toasty::Db::builder()
        .models(toasty::models!(SystemIdentityRecord, UserRecord, AuthSessionRecord))
        .max_pool_size(1)
        .build(driver)
        .await
        .unwrap();

    // 1) SystemIdentityRecord singleton write/read
    let sid = ServerId::from_uuid(uuid_n(0x9001));
    SystemIdentityRecord::create()
        .singleton_id(1)
        .server_id(DbServerId::from(sid))
        .created_at(DbTimestamp::from(ts(1_000)))
        .exec(&mut db)
        .await
        .unwrap();
    let sys_rows = SystemIdentityRecord::all().exec(&mut db).await.unwrap();
    assert_eq!(sys_rows.len(), 1);
    assert_eq!(ServerId::from(sys_rows[0].server_id), sid);

    // 2) UserRecord unique username constraint
    let u1 = UserId::from_uuid(uuid_n(0x9101));
    let u2 = UserId::from_uuid(uuid_n(0x9102));
    UserRecord::create()
        .id(DbUserId::from(u1)).username("alice".to_owned())
        .password_hash("$argon2id$stub_hash_1".to_owned())
        .created_at(DbTimestamp::from(ts(1_100))).updated_at(DbTimestamp::from(ts(1_100)))
        .exec(&mut db).await.unwrap();
    assert!(
        UserRecord::create()
            .id(DbUserId::from(u2)).username("alice".to_owned())
            .password_hash("$argon2id$stub_hash_2".to_owned())
            .created_at(DbTimestamp::from(ts(1_200))).updated_at(DbTimestamp::from(ts(1_200)))
            .exec(&mut db).await.is_err(),
        "users.username UNIQUE constraint MUST reject duplicate usernames"
    );
    UserRecord::create()
        .id(DbUserId::from(u2)).username("bob".to_owned())
        .password_hash("$argon2id$stub_hash_2".to_owned())
        .created_at(DbTimestamp::from(ts(1_200))).updated_at(DbTimestamp::from(ts(1_200)))
        .exec(&mut db).await.unwrap();
    assert_eq!(UserRecord::all().exec(&mut db).await.unwrap().len(), 2);

    // 3) AuthSessionRecord unique refresh_token_hash constraint
    let s1 = SessionId::from_uuid(uuid_n(0x9201));
    let s2 = SessionId::from_uuid(uuid_n(0x9202));
    let s3 = SessionId::from_uuid(uuid_n(0x9203));
    let tok1 = DbContentHash::from(hash_b(0xA1));
    let tok2 = DbContentHash::from(hash_b(0xA2));
    AuthSessionRecord::create()
        .id(DbSessionId::from(s1)).user_id(DbUserId::from(u1)).device_id(DbDeviceId::from(device_id(1)))
        .refresh_token_hash(tok1.clone()).expires_at(DbTimestamp::from(ts(99_000)))
        .revoked_at(None).created_at(DbTimestamp::from(ts(1_300)))
        .exec(&mut db).await.unwrap();
    assert!(
        AuthSessionRecord::create()
            .id(DbSessionId::from(s2)).user_id(DbUserId::from(u2)).device_id(DbDeviceId::from(device_id(2)))
            .refresh_token_hash(tok1).expires_at(DbTimestamp::from(ts(99_000)))
            .revoked_at(None).created_at(DbTimestamp::from(ts(1_400)))
            .exec(&mut db).await.is_err(),
        "auth_sessions.refresh_token_hash UNIQUE constraint MUST reject duplicate refresh token hashes"
    );
    AuthSessionRecord::create()
        .id(DbSessionId::from(s3)).user_id(DbUserId::from(u2)).device_id(DbDeviceId::from(device_id(2)))
        .refresh_token_hash(tok2).expires_at(DbTimestamp::from(ts(99_000)))
        .revoked_at(Some(DbTimestamp::from(ts(5_000)))).created_at(DbTimestamp::from(ts(1_500)))
        .exec(&mut db).await.unwrap();
    assert_eq!(AuthSessionRecord::all().exec(&mut db).await.unwrap().len(), 2);
}
