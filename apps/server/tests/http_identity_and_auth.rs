#![cfg(test)]

mod common;

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use common::{
    TestServerHandle, default_raw_cfg, dev_model, device_id, seed_identity_user, server_id,
    session_id, test_server_config, ts, uname, user_id,
};
use shiro_crypto::{AccessTokenClaims, sign_access_jwt, verify_access_jwt};
use shiro_domain::{ContentHash, Timestamp};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    AuthTokenPairDto, ClientPlatform, HttpErrorResponseDto, LoginRequestDto, LogoutRequestDto,
    NonZeroDuration, ProtocolVersion, ROUTE_AUTH_LOGIN, ROUTE_AUTH_LOGOUT, ROUTE_AUTH_REFRESH,
    ROUTE_SYSTEM_INFO, RefreshTokenRequestDto, SystemInfoDto,
};
use tempfile::TempDir;

fn now_wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1_700_000_000_000, |d| i64::try_from(d.as_millis()).unwrap_or(1_700_000_000_000))
}

#[tokio::test]
async fn http_system_info_unauth_server_id_anchor_and_argon2_jwt_refresh_logout_lifecycle() {
    let tmp = TempDir::new().unwrap();
    let cfg = test_server_config(tmp.path().to_path_buf(), default_raw_cfg());
    let uid_a = user_id(1);
    let uid_b = user_id(2);
    let did_a = device_id(1);
    let did_b = device_id(2);
    seed_identity_user(&cfg, uid_a, "reader_alice", "ShiroStrongPass!2026").await;
    seed_identity_user(&cfg, uid_b, "reader_bob", "BobStrongPass!2026").await;

    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;
    let http = reqwest::Client::new();

    // 1) Unauthenticated GET /system/info returns anchored ServerId + ProtocolVersion::CURRENT.
    let info_resp = http.get(format!("{}{ROUTE_SYSTEM_INFO}", srv.base_url)).send().await.unwrap();
    assert_eq!(info_resp.status(), reqwest::StatusCode::OK);
    let info: SystemInfoDto = info_resp.json().await.unwrap();
    assert_eq!(info.server_id, srv.server_id);
    assert_eq!(info.protocol_version, ProtocolVersion::CURRENT);

    // 2) Wrong password AND unknown username login MUST fail with 401 + non-Unknown ErrorCode.
    let bad_pw = http
        .post(format!("{}{ROUTE_AUTH_LOGIN}", srv.base_url))
        .json(&LoginRequestDto {
            username: uname("reader_alice"),
            password: "wrong-password".to_owned(),
            device_id: did_a,
            device_model: dev_model("Desktop Linux"),
            platform: ClientPlatform::Linux,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_pw.status(), reqwest::StatusCode::UNAUTHORIZED);
    let bad_pw_err: HttpErrorResponseDto = bad_pw.json().await.unwrap();
    assert_ne!(bad_pw_err.code, ErrorCode::Unknown);

    let unknown_user = http
        .post(format!("{}{ROUTE_AUTH_LOGIN}", srv.base_url))
        .json(&LoginRequestDto {
            username: uname("no_such_reader"),
            password: "ShiroStrongPass!2026".to_owned(),
            device_id: did_a,
            device_model: dev_model("Desktop Linux"),
            platform: ClientPlatform::Linux,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(unknown_user.status(), reqwest::StatusCode::UNAUTHORIZED);
    let unknown_err: HttpErrorResponseDto = unknown_user.json().await.unwrap();
    assert_ne!(unknown_err.code, ErrorCode::Unknown);

    // 3) Valid Argon2id login for Alice & Bob returns verifiable Bearer JWT + refresh token.
    let pair1: AuthTokenPairDto = http
        .post(format!("{}{ROUTE_AUTH_LOGIN}", srv.base_url))
        .json(&LoginRequestDto {
            username: uname("reader_alice"),
            password: "ShiroStrongPass!2026".to_owned(),
            device_id: did_a,
            device_model: dev_model("Desktop Linux"),
            platform: ClientPlatform::Linux,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pair1.server_id, srv.server_id);
    assert_eq!(pair1.user_id, uid_a);
    let claims1 = verify_access_jwt(
        &pair1.access_token,
        &cfg.jwt_verifying_key,
        Timestamp::from_millis(pair1.access_expires_at.as_millis() - 1_000),
    )
    .unwrap();
    assert_eq!(claims1.user_id, uid_a);
    assert_eq!(claims1.device_id, did_a);
    assert_eq!(claims1.session_id, pair1.session_id);

    let bob_pair: AuthTokenPairDto = http
        .post(format!("{}{ROUTE_AUTH_LOGIN}", srv.base_url))
        .json(&LoginRequestDto {
            username: uname("reader_bob"),
            password: "BobStrongPass!2026".to_owned(),
            device_id: did_b,
            device_model: dev_model("Desktop Linux"),
            platform: ClientPlatform::Linux,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // 4) POST /auth/refresh rejects mismatched device_id (401), rotates on valid device_id, and rejects old replay (401).
    let wrong_dev_ref = http
        .post(format!("{}{ROUTE_AUTH_REFRESH}", srv.base_url))
        .json(&RefreshTokenRequestDto { refresh_token: pair1.refresh_token.clone(), device_id: device_id(99) })
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_dev_ref.status(), reqwest::StatusCode::UNAUTHORIZED);
    let wrong_dev_err: HttpErrorResponseDto = wrong_dev_ref.json().await.unwrap();
    assert_ne!(wrong_dev_err.code, ErrorCode::Unknown);

    let ref_ok = http
        .post(format!("{}{ROUTE_AUTH_REFRESH}", srv.base_url))
        .json(&RefreshTokenRequestDto { refresh_token: pair1.refresh_token.clone(), device_id: did_a })
        .send()
        .await
        .unwrap();
    assert_eq!(ref_ok.status(), reqwest::StatusCode::OK);
    let pair2: AuthTokenPairDto = ref_ok.json().await.unwrap();
    assert_ne!(pair2.refresh_token, pair1.refresh_token);

    let replay_old = http
        .post(format!("{}{ROUTE_AUTH_REFRESH}", srv.base_url))
        .json(&RefreshTokenRequestDto { refresh_token: pair1.refresh_token, device_id: did_a })
        .send()
        .await
        .unwrap();
    assert_eq!(replay_old.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 5) Protected routes MUST reject missing auth, malformed Authorization, expired JWT, and wrong server_id JWT.
    let unauth_logout = http
        .post(format!("{}{ROUTE_AUTH_LOGOUT}", srv.base_url))
        .json(&LogoutRequestDto { session_id: pair2.session_id })
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_logout.status(), reqwest::StatusCode::UNAUTHORIZED);

    let probe_cas_url = format!("{}/cas/blobs/{}", srv.base_url, ContentHash::from_bytes([0x55; 32]).to_hex());
    let malformed_auth = http
        .head(&probe_cas_url)
        .header(reqwest::header::AUTHORIZATION, "Basic dXNlcjpwYXNz")
        .send()
        .await
        .unwrap();
    assert_eq!(malformed_auth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let wall_now = now_wall_ms();
    let expired_jwt = sign_access_jwt(
        &AccessTokenClaims {
            server_id: srv.server_id,
            user_id: uid_a,
            device_id: did_a,
            session_id: session_id(77),
            issued_at: ts(wall_now - 120_000),
            expires_at: ts(wall_now - 60_000),
        },
        &cfg.jwt_signing_key,
    )
    .unwrap();
    let expired_resp = http.head(&probe_cas_url).bearer_auth(&expired_jwt).send().await.unwrap();
    assert_eq!(expired_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    let wrong_srv_jwt = sign_access_jwt(
        &AccessTokenClaims {
            server_id: server_id(999),
            user_id: uid_a,
            device_id: did_a,
            session_id: session_id(78),
            issued_at: ts(wall_now),
            expires_at: ts(wall_now + 600_000),
        },
        &cfg.jwt_signing_key,
    )
    .unwrap();
    let wrong_srv_resp = http.head(&probe_cas_url).bearer_auth(&wrong_srv_jwt).send().await.unwrap();
    assert_eq!(wrong_srv_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 6) Cross-tenant logout isolation: User B MUST NOT revoke User A's session!
    let cross_logout = http
        .post(format!("{}{ROUTE_AUTH_LOGOUT}", srv.base_url))
        .bearer_auth(&bob_pair.access_token)
        .json(&LogoutRequestDto { session_id: pair2.session_id })
        .send()
        .await
        .unwrap();
    assert!(!cross_logout.status().is_server_error());
    // Prove Alice's session was NOT revoked by Bob: Alice can still refresh normally!
    let alice_still_valid = http
        .post(format!("{}{ROUTE_AUTH_REFRESH}", srv.base_url))
        .json(&RefreshTokenRequestDto { refresh_token: pair2.refresh_token, device_id: did_a })
        .send()
        .await
        .unwrap();
    assert_eq!(alice_still_valid.status(), reqwest::StatusCode::OK);
    let pair3: AuthTokenPairDto = alice_still_valid.json().await.unwrap();

    // 7) Alice's own POST /auth/logout revokes session; subsequent refresh with pair3 fails with 401.
    let logout_ok = http
        .post(format!("{}{ROUTE_AUTH_LOGOUT}", srv.base_url))
        .bearer_auth(&pair3.access_token)
        .json(&LogoutRequestDto { session_id: pair3.session_id })
        .send()
        .await
        .unwrap();
    assert!(logout_ok.status().is_success());

    let post_logout = http
        .post(format!("{}{ROUTE_AUTH_REFRESH}", srv.base_url))
        .json(&RefreshTokenRequestDto { refresh_token: pair3.refresh_token, device_id: did_a })
        .send()
        .await
        .unwrap();
    assert_eq!(post_logout.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Explicitly verify IdentityAuthHandle::shutdown() drains and checkpoints WAL with busy == 0.
    let first_server_id = srv.server_id;
    let wal_report = srv.state.identity_auth.shutdown().await.unwrap();
    assert_eq!(wal_report.busy, 0, "identity.db WAL checkpoint must complete with busy == 0");
    srv.shutdown().await;

    // 8) Restart server on identical data_root -> GET /system/info MUST retain exact ServerId!
    let srv2 = TestServerHandle::spawn(cfg).await;
    let info2: SystemInfoDto = http
        .get(format!("{}{ROUTE_SYSTEM_INFO}", srv2.base_url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info2.server_id, first_server_id);
    let wal_report2 = srv2.state.identity_auth.shutdown().await.unwrap();
    assert_eq!(wal_report2.busy, 0);
    srv2.shutdown().await;
}

#[tokio::test]
async fn http_auth_refresh_rejects_expired_refresh_token_with_401() {
    let tmp = TempDir::new().unwrap();
    let mut cfg = (*test_server_config(tmp.path().to_path_buf(), default_raw_cfg())).clone();
    cfg.refresh_token_ttl = NonZeroDuration::try_new(Duration::from_millis(80)).unwrap();
    let cfg = Arc::new(cfg);

    let uid = user_id(11);
    let did = device_id(11);
    seed_identity_user(&cfg, uid, "ephemeral_reader", "ShortLivedPass!2026").await;

    let srv = TestServerHandle::spawn(Arc::clone(&cfg)).await;
    let http = reqwest::Client::new();

    let pair: AuthTokenPairDto = http
        .post(format!("{}{ROUTE_AUTH_LOGIN}", srv.base_url))
        .json(&LoginRequestDto {
            username: uname("ephemeral_reader"),
            password: "ShortLivedPass!2026".to_owned(),
            device_id: did,
            device_model: dev_model("Desktop Linux"),
            platform: ClientPlatform::Linux,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    tokio::time::sleep(Duration::from_millis(160)).await;

    let expired_ref = http
        .post(format!("{}{ROUTE_AUTH_REFRESH}", srv.base_url))
        .json(&RefreshTokenRequestDto { refresh_token: pair.refresh_token, device_id: did })
        .send()
        .await
        .unwrap();
    assert_eq!(expired_ref.status(), reqwest::StatusCode::UNAUTHORIZED);
    let err_dto: HttpErrorResponseDto = expired_ref.json().await.unwrap();
    assert_ne!(err_dto.code, ErrorCode::Unknown);

    let wal_report = srv.state.identity_auth.shutdown().await.unwrap();
    assert_eq!(wal_report.busy, 0);
    srv.shutdown().await;
}
