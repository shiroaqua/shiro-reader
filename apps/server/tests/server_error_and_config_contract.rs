#![cfg(test)]

mod common;

use std::fs;
use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};
use common::{default_raw_cfg, user_id};
use book_container::ContainerIoError;
use crypto::CryptoError;
use domain::DomainError;
use error_catalog::{CatalogMappedError, ErrorCode};
use protocol::{ConfigError, HttpErrorResponseDto, ProtocolError, ServerWsFrame};
use server::{ServerError, ServerRuntimeConfig, load_server_config};
use sqlite_models::{DbError, MAX_COLS_PER_MODEL};
use telemetry::TelemetryStoreError;
use tempfile::TempDir;

#[test]
fn server_error_all_18_variants_map_to_http_status_non_unknown_error_code_and_ws_frame() {
    // 1) Exact documented HTTP status & ErrorCode contract variants.
    let exact_http_cases: Vec<(ServerError, StatusCode, Option<ErrorCode>)> = vec![
        (ServerError::Unauthorized { detail: "missing bearer" }, StatusCode::UNAUTHORIZED, None),
        (ServerError::BadRequest { detail: "invalid hash".into() }, StatusCode::BAD_REQUEST, None),
        (ServerError::NotFound { resource: "cas_blob" }, StatusCode::NOT_FOUND, None),
        (ServerError::RangeNotSatisfiable, StatusCode::RANGE_NOT_SATISFIABLE, Some(ErrorCode::BookFileRangeNotSatisfiable)),
        (ServerError::CasPolicyRejected { detail: "zip bomb".into() }, StatusCode::FORBIDDEN, Some(ErrorCode::CasPolicyRejected)),
        (ServerError::CasCorruptBook { detail: "crc-32 failed".into() }, StatusCode::UNPROCESSABLE_ENTITY, Some(ErrorCode::CasCorruptBook)),
        (ServerError::SandboxTimeout, StatusCode::GATEWAY_TIMEOUT, Some(ErrorCode::SandboxTimeout)),
    ];
    for (err, expected_status, expected_code) in exact_http_cases {
        assert_eq!(err.http_status(), expected_status, "wrong HTTP status for {err:?}");
        let code = err.error_code();
        assert_ne!(code, ErrorCode::Unknown, "variant {err:?} must not map to ErrorCode::Unknown");
        if let Some(exp) = expected_code {
            assert_eq!(code, exp, "wrong ErrorCode for {err:?}");
        }
        for fatal in [false, true] {
            match err.to_ws_protocol_error(fatal) {
                ServerWsFrame::ProtocolError { code: ws_code, fatal: ws_fatal } => {
                    assert_eq!(ws_code, code);
                    assert_eq!(ws_fatal, fatal);
                }
                ServerWsFrame::AuthError { code: ws_code } if matches!(err, ServerError::Unauthorized { .. }) => {
                    assert_eq!(ws_code, code);
                }
                other => panic!("unexpected WS error frame for {err:?}: {other:?}"),
            }
        }
    }

    // 2) ProtocolRejection exact pass-through across core v21 protocol codes.
    for code in [
        ErrorCode::ClockDriftPaused,
        ErrorCode::TimelineDiverged,
        ErrorCode::SubscribeBudgetExceeded,
        ErrorCode::DeviceFenced,
        ErrorCode::AssetNotInCas,
    ] {
        let err = ServerError::ProtocolRejection { code };
        assert_eq!(err.error_code(), code);
        assert!(err.http_status().is_client_error(), "ProtocolRejection({code:?}) must be 4xx");
        assert_eq!(
            err.to_ws_protocol_error(true),
            ServerWsFrame::ProtocolError { code, fatal: true }
        );
        assert_eq!(
            err.to_ws_protocol_error(false),
            ServerWsFrame::ProtocolError { code, fatal: false }
        );
    }

    // 3) Remaining wrapped & internal ServerError variants (completing all 18 variants!).
    let wrapped_cases: Vec<ServerError> = vec![
        ServerError::Domain(DomainError::InvalidBookTitle),
        ServerError::Domain(DomainError::ReservedNamePrefix),
        ServerError::Crypto(CryptoError::JwtExpired),
        ServerError::Crypto(CryptoError::JwtInvalid),
        ServerError::Crypto(CryptoError::PasswordVerificationFailed),
        ServerError::Container(ContainerIoError::HashMismatch),
        ServerError::Container(ContainerIoError::LengthMismatch { declared: 100, actual: 99 }),
        ServerError::Config(ConfigError::ZeroBatchChunkSize),
        ServerError::Protocol(ProtocolError::InvalidTzOffset(999)),
        ServerError::Db(DbError::WalCheckpointBusy { busy: 1, log_frames: 2, checkpointed_frames: 1 }),
        ServerError::Db(DbError::DriverChannelClosed),
        ServerError::Telemetry(TelemetryStoreError::CorruptedEntry { keyspace: "ks_event_log", reason: "bad".into() }),
        ServerError::Telemetry(TelemetryStoreError::InvalidProjectedWatermark),
        ServerError::SandboxFailure { detail: "worker crashed".into() },
        ServerError::ActorChannelClosed { actor: "user_library" },
        ServerError::Io { stage: "cas_open", source: std::io::Error::other("disk unavailable") },
    ];
    for err in wrapped_cases {
        let code = err.error_code();
        assert_ne!(code, ErrorCode::Unknown, "wrapped ServerError {err:?} must not map to ErrorCode::Unknown");
        let status = err.http_status();
        assert!(
            status.is_client_error() || status.is_server_error(),
            "ServerError {err:?} must map to 4xx/5xx HTTP status, got {status}"
        );
        match err.to_ws_protocol_error(true) {
            ServerWsFrame::ProtocolError { code: ws_code, fatal: true } => assert_eq!(ws_code, code),
            ServerWsFrame::AuthError { code: ws_code } if matches!(err, ServerError::Crypto(_)) => {
                assert_eq!(ws_code, code);
            }
            other => panic!("unexpected to_ws_protocol_error(true) frame for {err:?}: {other:?}"),
        }
    }

    // Specific code assertions on critical wrapped variants.
    assert_eq!(
        ServerError::Domain(DomainError::ReservedNamePrefix).error_code(),
        ErrorCode::ReservedNamePrefix
    );
    assert!(matches!(
        ServerError::Domain(DomainError::InvalidBookTitle).error_code(),
        ErrorCode::BookInvalidTitleFormat | ErrorCode::BookMissingTitle
    ));
    assert_eq!(
        ServerError::Db(DbError::WalCheckpointBusy { busy: 1, log_frames: 1, checkpointed_frames: 0 }).error_code(),
        ErrorCode::WalCheckpointBusy
    );
    assert_eq!(
        ServerError::Telemetry(TelemetryStoreError::CorruptedEntry { keyspace: "ks_event_log", reason: "corrupt".into() }).error_code(),
        ErrorCode::PersistedDataCorrupted
    );
    assert!(ServerError::SandboxFailure { detail: "crash".into() }.http_status().is_server_error());
    assert!(ServerError::ActorChannelClosed { actor: "identity_auth" }.http_status().is_server_error());
    assert!(ServerError::Io { stage: "wal", source: std::io::Error::other("io") }.http_status().is_server_error());
}

#[tokio::test]
async fn server_error_into_response_encodes_status_and_http_error_response_dto() {
    let err = ServerError::CasPolicyRejected { detail: "entry exceeds limit".into() };
    let expected_status = err.http_status();
    let expected_code = err.error_code();
    let resp = err.into_response();
    assert_eq!(resp.status(), expected_status);
    let body = to_bytes(resp.into_body(), 16 * 1024).await.unwrap();
    let dto: HttpErrorResponseDto = serde_json::from_slice(&body).unwrap();
    assert_eq!(dto.code, expected_code);
    assert!(!dto.message.is_empty());
}

#[test]
fn load_server_config_default_and_error_boundaries_plus_tier_p1_validation() {
    struct CwdGuard(std::path::PathBuf);
    impl Drop for CwdGuard {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }

    let tmp = TempDir::new().unwrap();
    let _cwd = CwdGuard(std::env::current_dir().unwrap());
    std::env::set_current_dir(tmp.path()).unwrap();

    // 1) Default config (config_path = None) MUST succeed and satisfy all Tier P-1 & path-isolation invariants.
    let cfg = load_server_config(None).expect("default load_server_config(None) must succeed");
    let rt = &cfg.runtime;
    assert!(
        rt.ws_inbound_idle_timeout().get()
            > rt.idle_keepalive_interval().max().get().max(rt.active_reading_pulse_interval().max().get()),
        "WS_INBOUND_IDLE_TIMEOUT must strictly exceed both keepalive upper bounds"
    );
    assert!(
        rt.relational_batch_chunk_size().get().saturating_mul(MAX_COLS_PER_MODEL.get())
            <= rt.db_max_bind_params().get(),
        "batch chunk size * MAX_COLS_PER_MODEL must fit within db_max_bind_params"
    );
    assert!(cfg.epub_limits.max_entry_bytes.get() <= cfg.epub_limits.max_total_bytes.get());
    assert_eq!(cfg.logs_dir(), cfg.data_root().join("logs"));
    let cas_store = server::ServerCasStore::open_and_scan_formal_pool(cfg.data_root())
        .expect("fixed {books,staging,covers} initialization must succeed");
    assert!(!cfg.data_root().join("cas").exists());
    assert_eq!(cas_store.books_dir(), cfg.data_root().join("books"));
    assert_eq!(cas_store.staging_dir(), cfg.data_root().join("staging"));
    assert_eq!(cas_store.covers_dir(), cfg.data_root().join("covers"));
    assert!(
        !cas_store.staging_dir().starts_with(cas_store.books_dir())
            && !cas_store.books_dir().starts_with(cas_store.staging_dir()),
        "staging dir must stay strictly outside <root>/books/ pool hierarchy"
    );
    assert!(
        !cas_store.covers_dir().starts_with(cas_store.books_dir())
            && !cas_store.books_dir().starts_with(cas_store.covers_dir()),
        "covers dir must stay strictly outside <root>/books/ pool hierarchy"
    );
    let uid = user_id(7);
    assert_eq!(
        cfg.user_library_root(uid),
        cfg.data_root().join("libraries").join(uid.as_uuid().to_string())
    );
    assert_eq!(cfg.identity_db_path(), cfg.data_root().join("identity.db"));
    assert_eq!(cfg.user_projection_db_path(uid), cfg.user_library_root(uid).join("library.db"));
    assert_eq!(cfg.user_lsm_dir(uid), cfg.user_library_root(uid).join("fjall"));

    // 2) Explicit missing config file, malformed syntax file, and directory path MUST all fail with non-Unknown ErrorCode!
    let missing_path = tmp.path().join("does-not-exist.conf");
    let err_missing = load_server_config(Some(&missing_path)).unwrap_err();
    assert_ne!(err_missing.error_code(), ErrorCode::Unknown);

    let malformed_path = tmp.path().join("corrupt.conf");
    fs::write(&malformed_path, b"{{{{not-valid-json-or-toml!!!!====").unwrap();
    let err_malformed = load_server_config(Some(&malformed_path)).unwrap_err();
    assert_ne!(err_malformed.error_code(), ErrorCode::Unknown);

    let err_dir = load_server_config(Some(tmp.path())).unwrap_err();
    assert_ne!(err_dir.error_code(), ErrorCode::Unknown);

    // 3) ServerRuntimeConfig::validate_runtime_raw boundary rejections against MAX_COLS_PER_MODEL & Tier P-1 rules.
    let mut bad_bind = default_raw_cfg();
    bad_bind.relational_batch_chunk_size = 10_000;
    bad_bind.db_max_bind_params = 100;
    let err_bind = ServerRuntimeConfig::validate_runtime_raw(bad_bind).unwrap_err();
    assert!(matches!(err_bind, ServerError::Config(_)));
    assert_ne!(err_bind.error_code(), ErrorCode::Unknown);

    let mut bad_ws = default_raw_cfg();
    bad_ws.ws_inbound_idle_timeout_ms = bad_ws.idle_keepalive_max_ms;
    assert!(matches!(ServerRuntimeConfig::validate_runtime_raw(bad_ws), Err(ServerError::Config(_))));

    let mut bad_quota = default_raw_cfg();
    bad_quota.sandbox_rotation_quota = 0;
    assert!(matches!(ServerRuntimeConfig::validate_runtime_raw(bad_quota), Err(ServerError::Config(_))));

    let mut bad_drift = default_raw_cfg();
    bad_drift.max_clock_drift_ms = 0;
    assert!(matches!(ServerRuntimeConfig::validate_runtime_raw(bad_drift), Err(ServerError::Config(_))));

    let mut bad_hib = default_raw_cfg();
    bad_hib.actor_idle_hibernation_timeout_ms = 0;
    assert!(matches!(ServerRuntimeConfig::validate_runtime_raw(bad_hib), Err(ServerError::Config(_))));

    let mut bad_ever_sent = default_raw_cfg();
    bad_ever_sent.max_unacked_ever_sent = 0;
    assert!(matches!(ServerRuntimeConfig::validate_runtime_raw(bad_ever_sent), Err(ServerError::Config(_))));
}
