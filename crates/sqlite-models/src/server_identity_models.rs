//! Server-only identity and authentication Toasty models.

use crate::scalars::{DbContentHash, DbDeviceId, DbServerId, DbSessionId, DbTimestamp, DbUserId};

/// Singleton server identity (`system_identity`).
#[derive(Debug, toasty::Model)]
#[table = "system_identity"]
pub struct SystemIdentityRecord {
    #[key]
    pub singleton_id: u32,
    pub server_id: DbServerId,
    pub created_at: DbTimestamp,
}

/// Registered server user account (`users`).
#[derive(Debug, toasty::Model)]
#[table = "users"]
pub struct UserRecord {
    #[key]
    pub id: DbUserId,
    #[unique]
    pub username: String,
    pub password_hash: String,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
}

/// Active or revoked authentication session (`auth_sessions`).
/// Stores only the hashed refresh token (`refresh_token_hash`), never plaintext.
#[derive(Debug, toasty::Model)]
#[table = "auth_sessions"]
pub struct AuthSessionRecord {
    #[key]
    pub id: DbSessionId,
    #[index]
    pub user_id: DbUserId,
    #[index]
    pub device_id: DbDeviceId,
    #[unique]
    pub refresh_token_hash: DbContentHash,
    pub expires_at: DbTimestamp,
    pub revoked_at: Option<DbTimestamp>,
    pub created_at: DbTimestamp,
}
