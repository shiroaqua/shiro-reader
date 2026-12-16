#![cfg(test)]
#![allow(dead_code)]

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    num::{NonZeroU32, NonZeroUsize},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use shiro_crypto::{
    AccessTokenClaims, Argon2Params, JwtSigningKey, JwtVerifyingKey, hash_password, sign_access_jwt,
};
use shiro_domain::{
    BookId, BookTitle, CommandId, DeviceId, DeviceModel, FileSize, GroupId, GroupName, RecordId,
    ServerId, SessionId, TagId, Timestamp, UserId, UserName,
};
use shiro_protocol::{Hlc, NonZeroDuration, PushBatchId, QueryId, RawRuntimeConfig};
use shiro_server::{
    ActorManagerActor, CasIngestionGate, EpubIngestionLimits, EpubParserPool, IdentityAuthActor,
    PdfSandboxLimits, PdfiumProcessPool, PdfiumSupervisor, ServerAppState, ServerCasStore,
    ServerLoggingConfig, ServerRuntimeConfig, build_router,
};
use shiro_sqlite_models::{
    ConnectionDrainBarrier, SchemaKind, ShiroSqliteDriver, SqliteDriverConfig,
    apply_tier2_migrations, scalars::{DbTimestamp, DbUserId}, server_identity_models,
};
use tokio::{net::TcpListener, task::JoinHandle};
use uuid::Uuid;

pub fn uuid_n(n: u128) -> Uuid { Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n) }
pub fn book_id(n: u128) -> BookId { BookId::from_uuid(uuid_n(0x0100 + n)) }
pub fn group_id(n: u128) -> GroupId { GroupId::from_uuid(uuid_n(0x0200 + n)) }
pub fn tag_id(n: u128) -> TagId { TagId::from_uuid(uuid_n(0x0300 + n)) }
pub fn cmd_id(n: u128) -> CommandId { CommandId::from_uuid(uuid_n(0x0600 + n)) }
pub fn server_id(n: u128) -> ServerId { ServerId::from_uuid(uuid_n(0x0700 + n)) }
pub fn user_id(n: u128) -> UserId { UserId::from_uuid(uuid_n(0x0800 + n)) }
pub fn device_id(n: u128) -> DeviceId { DeviceId::from_uuid(uuid_n(0x0900 + n)) }
pub fn session_id(n: u128) -> SessionId { SessionId::from_uuid(uuid_n(0x0A00 + n)) }
pub fn record_id(n: u128) -> RecordId { RecordId::from_uuid(uuid_n(0x0B00 + n)) }
pub fn batch_id(n: u128) -> PushBatchId { PushBatchId::from_uuid(uuid_n(0x0C00 + n)) }
pub fn query_id(n: u128) -> QueryId { QueryId::from_uuid(uuid_n(0x0D00 + n)) }
pub fn ts(ms: i64) -> Timestamp { Timestamp::from_millis(ms) }
pub fn hlc(wall_ms: u64, logical: u16, dev: u128) -> Hlc { Hlc::new(wall_ms, logical, device_id(dev)) }
pub fn fsize(n: u64) -> FileSize { FileSize::try_new(n).unwrap() }
pub fn title(s: &str) -> BookTitle { BookTitle::parse(s.to_owned()).unwrap() }
pub fn gname(s: &str) -> GroupName { GroupName::parse(s.to_owned()).unwrap() }
pub fn uname(s: &str) -> UserName { UserName::parse(s.to_owned()).unwrap() }
pub fn dev_model(s: &str) -> DeviceModel { DeviceModel::parse(s.to_owned()).unwrap() }

pub fn default_raw_cfg() -> RawRuntimeConfig {
    RawRuntimeConfig {
        ui_diff_coalesce_window_ms: 80, idle_keepalive_min_ms: 25_000, idle_keepalive_max_ms: 30_000,
        active_reading_pulse_min_ms: 10_000, active_reading_pulse_max_ms: 15_000,
        ws_inbound_idle_timeout_ms: 60_000, cross_device_progress_query_timeout_ms: 1_500,
        progress_sample_debounce_min_ms: 1_500, progress_sample_debounce_max_ms: 2_000,
        sensor_aggregation_window_min_ms: 3_000, sensor_aggregation_window_max_ms: 5_000,
        relational_batch_chunk_size: 200, db_max_bind_params: 32_766, max_unacked_ever_sent: 500,
        checkpoint_lag_threshold: 1_000, max_clock_drift_ms: 300_000, actor_idle_hibernation_timeout_ms: 60_000,
        sandbox_task_timeout_ms: 10_000, sandbox_rotation_quota: 50,
    }
}

pub fn test_server_config(data_root: PathBuf, raw: RawRuntimeConfig) -> Arc<ServerRuntimeConfig> {
    let key = [0x42u8; 32];
    Arc::new(ServerRuntimeConfig {
        bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0), data_root,
        runtime: ServerRuntimeConfig::validate_runtime_raw(raw).unwrap(),
        sqlite_driver: SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000)).unwrap(),
            read_pool_max_connections: NonZeroUsize::new(4).unwrap(),
        },
        argon2: Argon2Params {
            memory_kib: NonZeroU32::new(1024).unwrap(), iterations: NonZeroU32::new(1).unwrap(),
            parallelism: NonZeroU32::new(1).unwrap(),
        },
        jwt_signing_key: JwtSigningKey::try_from_bytes(&key).unwrap(),
        jwt_verifying_key: JwtVerifyingKey::try_from_bytes(&key).unwrap(),
        access_token_ttl: NonZeroDuration::try_new(Duration::from_secs(900)).unwrap(),
        refresh_token_ttl: NonZeroDuration::try_new(Duration::from_secs(86_400)).unwrap(),
        epub_limits: EpubIngestionLimits {
            max_entry_bytes: NonZeroUsize::new(64 * 1024).unwrap(),
            max_total_bytes: NonZeroUsize::new(128 * 1024).unwrap(),
            max_concurrent_parses: NonZeroUsize::new(2).unwrap(),
        },
        pdf_limits: PdfSandboxLimits {
            max_workers: NonZeroUsize::new(1).unwrap(),
            idle_scale_down: NonZeroDuration::try_new(Duration::from_secs(30)).unwrap(),
        },
        actor_mailbox_capacity: NonZeroUsize::new(64).unwrap(),
        logging: ServerLoggingConfig::default(),
    })
}

pub fn sign_user_jwt(cfg: &ServerRuntimeConfig, sid: ServerId, uid: UserId, did: DeviceId, sess: SessionId, now_ms: i64) -> String {
    let wall_ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(now_ms, |d| i64::try_from(d.as_millis()).unwrap_or(now_ms));
    let effective_now = now_ms.max(wall_ms);
    let claims = AccessTokenClaims {
        server_id: sid, user_id: uid, device_id: did, session_id: sess,
        issued_at: ts(effective_now), expires_at: ts(effective_now + 600_000),
    };
    sign_access_jwt(&claims, &cfg.jwt_signing_key).unwrap()
}

pub async fn seed_identity_user(cfg: &ServerRuntimeConfig, uid: UserId, name: &str, plain_pw: &str) {
    let db_path = cfg.identity_db_path();
    apply_tier2_migrations(&db_path, SchemaKind::ServerIdentity, cfg.sqlite_driver).await.unwrap();
    let barrier = ConnectionDrainBarrier::new();
    let driver = ShiroSqliteDriver::open_read_write(&db_path, cfg.sqlite_driver, Arc::clone(&barrier)).unwrap();
    let mut db = toasty::Db::builder()
        .models(toasty::models!(
            server_identity_models::SystemIdentityRecord,
            server_identity_models::UserRecord,
            server_identity_models::AuthSessionRecord,
        ))
        .max_pool_size(1).build(driver).await.unwrap();
    let phc = hash_password(plain_pw, &cfg.argon2).unwrap();
    let now = DbTimestamp::from(ts(1_700_000_000_000));
    server_identity_models::UserRecord::create()
        .id(DbUserId::from(uid)).username(name.to_owned()).password_hash(phc.into_inner())
        .created_at(now).updated_at(now).exec(&mut db).await.unwrap();
    drop(db);
    barrier.wait_zero().await;
}

pub struct TestServerHandle {
    pub base_url: String, pub ws_url: String, pub server_id: ServerId,
    pub state: ServerAppState, pdf_pool: PdfiumProcessPool, tasks: Vec<JoinHandle<()>>,
}

impl TestServerHandle {
    pub async fn spawn(cfg: Arc<ServerRuntimeConfig>) -> Self {
        let (id_actor, id_handle) = IdentityAuthActor::open_and_channel(Arc::clone(&cfg)).await.unwrap();
        let id_task = tokio::spawn(async move { let _ = id_actor.run().await; });
        let sid = id_handle.ensure_server_id().await.unwrap();
        id_handle.ensure_default_user().await.unwrap();
        let cas_store = Arc::new(ServerCasStore::open_and_scan_formal_pool(cfg.cas_root_dir(), cfg.cas_staging_dir(), cfg.cas_covers_dir()).unwrap());
        let epub_pool = EpubParserPool::new(cfg.epub_limits);
        let (pdf_sup, pdf_pool) = PdfiumSupervisor::new(cfg.runtime.clone(), cfg.pdf_limits, PathBuf::from(env!("CARGO_BIN_EXE_shiro-server")), NonZeroUsize::new(16).unwrap());
        let pdf_task = tokio::spawn(pdf_sup.run());
        let gate = Arc::new(CasIngestionGate::new(Arc::clone(&cas_store), epub_pool, pdf_pool.clone()));
        let (mgr_actor, mgr_handle) = ActorManagerActor::new(Arc::clone(&cfg), cas_store.registry_arc());
        let mgr_task = tokio::spawn(mgr_actor.run());
        let state = ServerAppState { server_id: sid, config: Arc::clone(&cfg), identity_auth: id_handle, actor_manager: mgr_handle, cas_store, ingestion_gate: gate };
        let listener = TcpListener::bind(cfg.bind_addr).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = build_router(state.clone());
        let http_task = tokio::spawn(async move { let _ = axum::serve(listener, router).await; });
        Self { base_url: format!("http://{addr}"), ws_url: format!("ws://{addr}/sync/ws"), server_id: sid, state, pdf_pool, tasks: vec![http_task, mgr_task, pdf_task, id_task] }
    }

    pub async fn shutdown(self) {
        let _ = self.state.actor_manager.shutdown_all().await;
        let _ = self.pdf_pool.shutdown().await;
        let _ = self.state.identity_auth.shutdown().await;
        for t in self.tasks { t.abort(); }
    }
}
