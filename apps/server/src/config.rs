//! Boundary-validated server runtime configuration and resource limits for `shiro-server`.
//!
//! `Tier P-1` parameters are validated once at startup via [`ValidatedRuntimeConfig::try_from_raw`]
//! against [`MAX_COLS_PER_MODEL`]. `Tier P-3` bit-width constants (`Hlc::LOGICAL_MAX`) are never
//! exposed as tunable configuration items.

use std::{
    net::SocketAddr,
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

use shiro_crypto::{Argon2Params, JwtSigningKey, JwtVerifyingKey};
use shiro_domain::UserId;
use shiro_protocol::{NonZeroDuration, RawRuntimeConfig, ValidatedRuntimeConfig};
use shiro_sqlite_models::{MAX_COLS_PER_MODEL, SqliteDriverConfig};

use crate::ServerError;

/// Bounded EPUB ingestion limits for `BoundedSink` dual-limit ZIP-bomb defense and concurrency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpubIngestionLimits {
    pub max_entry_bytes: NonZeroUsize,
    pub max_total_bytes: NonZeroUsize,
    pub max_concurrent_parses: NonZeroUsize,
}

/// Process-isolated PDFium sandbox worker pool sizing and scale-down limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfSandboxLimits {
    pub max_workers: NonZeroUsize,
    pub idle_scale_down: NonZeroDuration,
}

/// Boundary-validated logging configuration for `shiro-server` (`Env > Config File > Default`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerLoggingConfig {
    pub log_to_file: bool,
    pub filter: String,
}

impl Default for ServerLoggingConfig {
    fn default() -> Self {
        Self {
            log_to_file: false,
            filter: "info".to_owned(),
        }
    }
}

/// Complete, boundary-validated runtime configuration for a `shiro-server` instance.
#[derive(Debug, Clone)]
pub struct ServerRuntimeConfig {
    pub bind_addr: SocketAddr,
    pub data_root: PathBuf,
    pub runtime: ValidatedRuntimeConfig,
    pub sqlite_driver: SqliteDriverConfig,
    pub argon2: Argon2Params,
    pub jwt_signing_key: JwtSigningKey,
    pub jwt_verifying_key: JwtVerifyingKey,
    pub access_token_ttl: NonZeroDuration,
    pub refresh_token_ttl: NonZeroDuration,
    pub epub_limits: EpubIngestionLimits,
    pub pdf_limits: PdfSandboxLimits,
    pub actor_mailbox_capacity: NonZeroUsize,
    pub logging: ServerLoggingConfig,
}

impl ServerRuntimeConfig {
    /// Validates raw `Tier P-1` runtime parameters once against [`MAX_COLS_PER_MODEL`].
    pub fn validate_runtime_raw(
        raw: RawRuntimeConfig,
    ) -> Result<ValidatedRuntimeConfig, ServerError> {
        ValidatedRuntimeConfig::try_from_raw(raw, MAX_COLS_PER_MODEL).map_err(ServerError::from)
    }

    #[must_use]
    pub fn identity_db_path(&self) -> PathBuf {
        self.data_root.join("identity.db")
    }

    #[must_use]
    pub fn cas_root_dir(&self) -> PathBuf {
        self.data_root.join("cas")
    }

    #[must_use]
    pub fn cas_staging_dir(&self) -> PathBuf {
        self.data_root.join("cas_staging")
    }

    #[must_use]
    pub fn cas_covers_dir(&self) -> PathBuf {
        self.data_root.join("cas_covers")
    }

    #[must_use]
    pub fn user_library_root(&self, user_id: UserId) -> PathBuf {
        self.data_root
            .join("libraries")
            .join(user_id.as_uuid().to_string())
    }

    #[must_use]
    pub fn user_projection_db_path(&self, user_id: UserId) -> PathBuf {
        self.user_library_root(user_id).join("library.db")
    }

    #[must_use]
    pub fn user_lsm_dir(&self, user_id: UserId) -> PathBuf {
        self.user_library_root(user_id).join("fjall")
    }

    #[must_use]
    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.data_root.join("logs")
    }
}
