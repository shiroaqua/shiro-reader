#![cfg(test)]

mod common;

use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};
use book_container::ContainerIoError;
use crypto::CryptoError;
use domain::DomainError;
use error_catalog::{CatalogMappedError, ErrorCode};
use protocol::{ConfigError, HttpErrorResponseDto, ProtocolError, ServerWsFrame};
use server::ServerError;
use sqlite_models::DbError;
use telemetry::TelemetryStoreError;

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
        ServerError::Config(ConfigError::ZeroMaxUnacked),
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
