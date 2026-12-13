//! Content Plane CAS streaming HTTP handlers for `.book` blobs (`HEAD`/`PUT`/`GET`) and covers.

use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use shiro_protocol::{CasUploadResponseDto, HEADER_SHIRO_BOOK_TYPE, HEADER_SHIRO_PAYLOAD_SIZE};

use crate::{ServerAppState, ServerError, http::auth_routes::extract_bearer_claims};

/// Handles `HEAD` asset existence checks against the in-memory `CasRegistry`, returning RFC 9110
/// `Content-Length` together with `HEADER_SHIRO_BOOK_TYPE` and `HEADER_SHIRO_PAYLOAD_SIZE`
/// (`Rule D-8(4)`).
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`], [`ServerError::BadRequest`], or [`ServerError::NotFound`].
pub async fn handle_cas_head(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Path(hash_hex): Path<String>,
) -> Result<Response, ServerError> {
    let _ = (
        state,
        headers,
        hash_hex,
        extract_bearer_claims,
        HEADER_SHIRO_BOOK_TYPE,
        HEADER_SHIRO_PAYLOAD_SIZE,
    );
    todo!()
}

/// Streams a `.book` upload into the isolated CAS staging directory, validates it through
/// `CasIngestionGate`, and commits it into the CAS pool.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`], [`ServerError::BadRequest`],
/// [`ServerError::CasPolicyRejected`] (`403`), or [`ServerError::CasCorruptBook`] (`422`).
pub async fn handle_cas_put(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Path(hash_hex): Path<String>,
    body: Body,
) -> Result<(StatusCode, Json<CasUploadResponseDto>), ServerError> {
    let _ = (state, headers, hash_hex, body);
    todo!()
}

/// Streams a committed `.book` container blob with HTTP `Range` (`200` / `206` / `416`),
/// `Accept-Ranges: bytes`, `ETag`, and `Cache-Control: immutable` support.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`], [`ServerError::BadRequest`], [`ServerError::NotFound`],
/// or [`ServerError::RangeNotSatisfiable`] (`416`).
pub async fn handle_cas_get(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Path(hash_hex): Path<String>,
) -> Result<Response, ServerError> {
    let _ = (state, headers, hash_hex);
    todo!()
}

/// Serves a derived immutable static book cover image for the given CAS content hash.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`], [`ServerError::BadRequest`], or [`ServerError::NotFound`].
pub async fn handle_cas_cover_get(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Path(hash_hex): Path<String>,
) -> Result<Response, ServerError> {
    let _ = (state, headers, hash_hex);
    todo!()
}
