//! Shared HTTP identity auth and Content Plane (`/cas/*`) contracts.
//!
//! Aligns with `§1.2.3`, `§1.5.1`, `§1.5.4`, `Rule D-8(4)`, and
//! `workspace_contracts.md §4.4(c)`.

use serde::{Deserialize, Serialize};
use shiro_domain::{
    BookType, ContentHash, DeviceId, DeviceModel, FileSize, PageCount, ServerId, SessionId,
    Timestamp, UserId, UserName,
};
use shiro_error_catalog::ErrorCode;

use crate::{ClientPlatform, ProtocolVersion};

/// Rule G-3(4) / Rule D-8(4): fixed 42-byte `.book` container header length
/// (`1B version + 1B book_type + 32B content_hash + 8B big-endian payload_size`),
/// defined locally to avoid a reverse dependency on `shiro-book-container`.
const CONTAINER_HEADER_LEN_BYTES: u64 = 42;

/// `Rule D-8(4)`: Content Plane instant-dedup and download header for book type.
pub const HEADER_SHIRO_BOOK_TYPE: &str = "x-shiro-book-type";
/// `Rule D-8(4)`: Content Plane instant-dedup and download header for raw payload size.
pub const HEADER_SHIRO_PAYLOAD_SIZE: &str = "x-shiro-payload-size";

/// `GET` unauthenticated server discovery route (`§1.5.1`).
pub const ROUTE_SYSTEM_INFO: &str = "/system/info";
/// `POST` unauthenticated login route issuing access and refresh tokens (`§1.5.1`).
pub const ROUTE_AUTH_LOGIN: &str = "/auth/login";
/// `POST` token refresh route rotating short-lived Bearer JWT.
pub const ROUTE_AUTH_REFRESH: &str = "/auth/refresh";
/// `POST` Bearer JWT authenticated logout route revoking current `AuthSession`.
pub const ROUTE_AUTH_LOGOUT: &str = "/auth/logout";
/// `GET` Bearer JWT authenticated WebSocket upgrade route.
pub const ROUTE_SYNC_WS: &str = "/sync/ws";
/// `HEAD` / `PUT` / `GET` (with `Range`) Bearer JWT authenticated CAS blob route.
pub const ROUTE_CAS_BLOB: &str = "/cas/blobs/{hash}";
/// `GET` Bearer JWT authenticated derived static cover route.
pub const ROUTE_CAS_COVER: &str = "/cas/covers/{hash}";

/// `GET /system/info` unauthenticated public instance discovery payload (`§1.5.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemInfoDto {
    pub server_id: ServerId,
    pub protocol_version: ProtocolVersion,
}

/// `POST /auth/login` request payload (`§1.5.1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginRequestDto {
    pub username: UserName,
    pub password: String,
    pub device_id: DeviceId,
    pub device_model: DeviceModel,
    pub platform: ClientPlatform,
}

/// Unified token pair response payload for `POST /auth/login` and `POST /auth/refresh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthTokenPairDto {
    pub server_id: ServerId,
    pub user_id: UserId,
    pub session_id: SessionId,
    pub access_token: String,
    pub access_expires_at: Timestamp,
    pub refresh_token: String,
    pub refresh_expires_at: Timestamp,
}

/// `POST /auth/refresh` request payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshTokenRequestDto {
    pub refresh_token: String,
    pub device_id: DeviceId,
}

/// `POST /auth/logout` request payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogoutRequestDto {
    pub session_id: SessionId,
}

/// Unified HTTP error response payload bound to L0 [`ErrorCode`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpErrorResponseDto {
    pub code: ErrorCode,
    pub message: String,
}

/// `Rule D-8(4)`: mandatory triple-header verification metadata parsed from
/// `HEAD /cas/blobs/{hash}` `200 OK` responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CasHeadMetadata {
    /// RFC 9110 `Content-Length`: full `.book` container length, must equal `payload_size + 42`.
    pub content_length: u64,
    /// `X-Shiro-Book-Type`: `"PDF"` or `"EPUB"`.
    pub book_type: BookType,
    /// `X-Shiro-Payload-Size`: raw book payload byte length excluding the 42-byte header.
    pub payload_size: FileSize,
}

impl CasHeadMetadata {
    /// Verifies before instant-dedup unlock that `(content_length, book_type, payload_size)`
    /// matches local `AddBook`'s `(file_size + 42, book_type, file_size)` using `checked_add`.
    pub fn matches_expected(&self, expected_type: BookType, expected_size: FileSize) -> bool {
        let Some(expected_total_len) =
            expected_size.as_u64().checked_add(CONTAINER_HEADER_LEN_BYTES)
        else {
            return false;
        };
        self.content_length == expected_total_len
            && self.book_type == expected_type
            && self.payload_size == expected_size
    }
}

/// `PUT /cas/blobs/{hash}` ingestion success (`201 Created` / `200 OK`) response payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasUploadResponseDto {
    pub file_hash: ContentHash,
    pub book_type: BookType,
    pub payload_size: FileSize,
    pub page_count: PageCount,
}
