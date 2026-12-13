//! Public discovery and Identity Auth HTTP handlers plus in-memory Bearer JWT verification.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use shiro_crypto::{AccessTokenClaims, verify_access_jwt};
use shiro_protocol::{
    AuthTokenPairDto, LoginRequestDto, LogoutRequestDto, ProtocolVersion, RefreshTokenRequestDto,
    SystemInfoDto,
};

use crate::{ServerAppState, ServerError, ServerRuntimeConfig};

/// Extracts and verifies a short-lived `Bearer` access JWT purely in memory (zero DB I/O).
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`] when the `Authorization` header is missing or malformed,
/// or propagates [`ServerError::Crypto`] when JWT signature/expiration verification fails.
pub fn extract_bearer_claims(
    headers: &HeaderMap,
    config: &ServerRuntimeConfig,
) -> Result<AccessTokenClaims, ServerError> {
    let _ = (headers, &config.jwt_verifying_key, verify_access_jwt);
    todo!()
}

/// Handles unauthenticated instance discovery with zero disk I/O.
pub async fn handle_system_info(State(state): State<ServerAppState>) -> Json<SystemInfoDto> {
    Json(SystemInfoDto {
        server_id: state.server_id,
        protocol_version: ProtocolVersion::CURRENT,
    })
}

/// Authenticates user credentials via `IdentityAuthHandle` and issues a token pair.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`] for invalid credentials or propagates identity DB errors.
pub async fn handle_auth_login(
    State(state): State<ServerAppState>,
    Json(req): Json<LoginRequestDto>,
) -> Result<Json<AuthTokenPairDto>, ServerError> {
    let _ = (state, req);
    todo!()
}

/// Rotates an active refresh token via `IdentityAuthHandle` and issues a fresh token pair.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`] when the session is expired or revoked.
pub async fn handle_auth_refresh(
    State(state): State<ServerAppState>,
    Json(req): Json<RefreshTokenRequestDto>,
) -> Result<Json<AuthTokenPairDto>, ServerError> {
    let _ = (state, req);
    todo!()
}

/// Revokes the active `AuthSession` after verifying the caller's Bearer JWT.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`] when authentication fails or propagates identity DB
/// errors.
pub async fn handle_auth_logout(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Json(req): Json<LogoutRequestDto>,
) -> Result<StatusCode, ServerError> {
    let _ = (state, headers, req);
    todo!()
}
