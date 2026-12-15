//! Public discovery and Identity Auth HTTP handlers plus in-memory Bearer JWT verification.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
};
use shiro_crypto::{AccessTokenClaims, verify_access_jwt};
use shiro_domain::Timestamp;
use shiro_protocol::{
    AuthTokenPairDto, LoginRequestDto, LogoutRequestDto, ProtocolVersion, RefreshTokenRequestDto,
    SystemInfoDto,
};

use crate::{ServerAppState, ServerError, ServerRuntimeConfig};

fn current_timestamp() -> Result<Timestamp, ServerError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| ServerError::Io {
            stage: "auth_clock",
            source: std::io::Error::other(err.to_string()),
        })?;
    let millis = i64::try_from(elapsed.as_millis()).map_err(|_| ServerError::Io {
        stage: "auth_clock",
        source: std::io::Error::other("system clock overflow"),
    })?;
    Ok(Timestamp::from_millis(millis))
}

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
    let Some(header_value) = headers.get(AUTHORIZATION) else {
        return Err(ServerError::Unauthorized {
            detail: "missing or invalid authorization header",
        });
    };
    let raw_header = header_value
        .to_str()
        .map_err(|_| ServerError::Unauthorized {
            detail: "missing or invalid authorization header",
        })?;
    let token = raw_header
        .strip_prefix("Bearer ")
        .filter(|candidate| !candidate.is_empty())
        .ok_or(ServerError::Unauthorized {
            detail: "expected Bearer token",
        })?;
    let now = current_timestamp()?;
    let claims = verify_access_jwt(token, &config.jwt_verifying_key, now)?;
    Ok(claims)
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
    state.identity_auth.login(req).await.map(Json)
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
    state.identity_auth.refresh(req).await.map(Json)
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
    let claims = extract_bearer_claims(&headers, &state.config)?;
    if claims.server_id != state.server_id {
        return Err(ServerError::Unauthorized {
            detail: "server_id mismatch in token",
        });
    }
    state.identity_auth.logout(claims.user_id, req).await?;
    Ok(StatusCode::NO_CONTENT)
}
