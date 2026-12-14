#![cfg(test)]

mod common;

use std::{num::NonZeroUsize, sync::{Arc, Mutex}, time::Duration};
use common::{dev_model, device_id, hash_b, server_id, session_id, ts, user_id};
use shiro_client_engine::{ContentPlaneClient, ContentPlaneLimits, LocalCasStore};
use shiro_domain::UserName;
use shiro_protocol::{
    AuthTokenPairDto, ClientPlatform, LoginRequestDto, LogoutRequestDto, NonZeroDuration,
    ProtocolVersion, RefreshTokenRequestDto, SystemInfoDto,
};
use tempfile::TempDir;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}};

async fn read_http_req(stream: &mut TcpStream) -> (String, String, Vec<u8>) {
    let (mut buf, mut chunk, mut hdr_end, mut content_len) = (Vec::with_capacity(4096), [0u8; 4096], None, None);
    loop {
        if let Some(end) = hdr_end {
            let cl = content_len.unwrap_or(0);
            if buf.len() >= end + cl {
                let h = String::from_utf8_lossy(&buf[..end]).into_owned();
                return (h.lines().next().unwrap_or("").to_owned(), h.to_ascii_lowercase(), buf[end..end + cl].to_vec());
            }
        }
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 { break; }
        buf.extend_from_slice(&chunk[..n]);
        if hdr_end.is_none() && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            hdr_end = Some(pos + 4);
            for line in String::from_utf8_lossy(&buf[..pos]).lines() {
                if let Some((k, v)) = line.split_once(':') && k.eq_ignore_ascii_case("content-length") {
                    content_len = v.trim().parse::<usize>().ok();
                }
            }
        }
    }
    let end = hdr_end.unwrap_or(buf.len());
    let h = String::from_utf8_lossy(&buf[..end]).into_owned();
    (h.lines().next().unwrap_or("").to_owned(), h.to_ascii_lowercase(), buf[end..].to_vec())
}

#[tokio::test]
async fn content_plane_client_system_info_auth_lifecycle_and_derived_cover() {
    let tmp = TempDir::new().unwrap();
    let cas = Arc::new(LocalCasStore::open_or_create(tmp.path().join("cas"), tmp.path().join("staging"), tmp.path().join("covers")).unwrap());
    let (sid, uid, sess_id) = (server_id(40), user_id(40), session_id(40));
    let (cover_hit, cover_miss) = (hash_b(0x7A), hash_b(0x7B));
    let cover_png = b"\x89PNG\r\n\x1a\nderived-cover-payload".to_vec();

    let sys_dto = SystemInfoDto { server_id: sid, protocol_version: ProtocolVersion::CURRENT };
    let login_pair = AuthTokenPairDto {
        server_id: sid, user_id: uid, session_id: sess_id,
        access_token: "jwt-access-1".into(), access_expires_at: ts(1_700_000_060_000),
        refresh_token: "rt-1".into(), refresh_expires_at: ts(1_700_086_400_000),
    };
    let refresh_pair = AuthTokenPairDto {
        server_id: sid, user_id: uid, session_id: sess_id,
        access_token: "jwt-access-2".into(), access_expires_at: ts(1_700_000_120_000),
        refresh_token: "rt-2".into(), refresh_expires_at: ts(1_700_086_500_000),
    };

    let seen_routes = Arc::new(Mutex::new(Vec::<String>::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (sr, s_sys, s_lp, s_rp, s_png, hit_hex) = (
        Arc::clone(&seen_routes), serde_json::to_string(&sys_dto).unwrap(),
        serde_json::to_string(&login_pair).unwrap(), serde_json::to_string(&refresh_pair).unwrap(),
        cover_png.clone(), cover_hit.to_hex(),
    );
    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let (line, hdrs, body) = read_http_req(&mut sock).await;
            let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
            sr.lock().unwrap().push(line.clone());
            let (status, ctype, resp_body): (&str, &str, Vec<u8>) = if line.starts_with("GET /system/info") {
                ("200 OK", "application/json", s_sys.as_bytes().to_vec())
            } else if line.starts_with("POST /auth/login") {
                let parsed: LoginRequestDto = serde_json::from_slice(&body).unwrap();
                assert_eq!((parsed.username.as_str(), parsed.password.as_str()), ("alice", "secret-pass"));
                ("200 OK", "application/json", s_lp.as_bytes().to_vec())
            } else if line.starts_with("POST /auth/refresh") {
                let parsed: RefreshTokenRequestDto = serde_json::from_slice(&body).unwrap();
                assert_eq!(parsed.refresh_token, "rt-1");
                ("200 OK", "application/json", s_rp.as_bytes().to_vec())
            } else if line.starts_with("POST /auth/logout") {
                assert!(hdrs.contains("authorization: bearer jwt-access-2"));
                let parsed: LogoutRequestDto = serde_json::from_slice(&body).unwrap();
                assert_eq!(parsed.session_id, sess_id);
                ("204 No Content", "application/json", Vec::new())
            } else if path == format!("/cas/covers/{hit_hex}") {
                assert!(hdrs.contains("authorization: bearer jwt-access-2"));
                ("200 OK", "image/png", s_png.clone())
            } else {
                ("404 Not Found", "application/json", Vec::new())
            };
            let head = format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", resp_body.len());
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(&resp_body).await;
            let _ = sock.shutdown().await;
        }
    });

    let limits = ContentPlaneLimits {
        max_concurrent_transfers: NonZeroUsize::new(2).unwrap(),
        request_timeout: NonZeroDuration::try_new(Duration::from_secs(5)).unwrap(),
    };
    let client = ContentPlaneClient::new(format!("http://{addr}"), cas, limits).unwrap();
    assert_eq!(client.fetch_system_info().await.unwrap(), sys_dto);
    let login_req = LoginRequestDto {
        username: UserName::parse("alice".into()).unwrap(), password: "secret-pass".into(),
        device_id: device_id(40), device_model: dev_model("Workstation"), platform: ClientPlatform::Linux,
    };
    assert_eq!(client.login(&login_req).await.unwrap(), login_pair);
    let refresh_req = RefreshTokenRequestDto { refresh_token: "rt-1".into(), device_id: device_id(40) };
    assert_eq!(client.refresh_token(&refresh_req).await.unwrap(), refresh_pair);
    client.logout("jwt-access-2", &LogoutRequestDto { session_id: sess_id }).await.unwrap();

    assert_eq!(client.fetch_derived_cover("jwt-access-2", cover_hit).await.unwrap().as_deref(), Some(cover_png.as_slice()));
    assert_eq!(client.fetch_derived_cover("jwt-access-2", cover_miss).await.unwrap(), None);
    assert_eq!(seen_routes.lock().unwrap().len(), 6);
    srv.abort();
}
