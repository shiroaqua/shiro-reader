//! Minimal server runtime configuration and startup TOML/env loader for `shiro-server`.

use std::{
    fs,
    io::Write,
    net::SocketAddr,
    num::{NonZeroU32, NonZeroUsize},
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use crypto::{Argon2Params, JwtSigningKey, JwtVerifyingKey};
use protocol::UserId;
use protocol::NonZeroDuration;
use sqlite_models::SqliteDriverConfig;
use tempfile::NamedTempFile;
use toml_edit::{DocumentMut, Item, Table, TableLike};
use uuid::Uuid;

/// Default server workspace root directory when neither `WORKSPACE` nor `workspace` is set.
pub const DEFAULT_SERVER_ROOT_DIR: &str = "./";
/// Default server configuration filename inside `root_dir` when `--config` and `CONFIG` are unset.
pub const DEFAULT_SERVER_CONFIG_FILE_NAME: &str = "config.toml";

const fn nz_usize_clamped(v: usize) -> NonZeroUsize {
    match NonZeroUsize::new(v) {
        Some(nz) => nz,
        None => NonZeroUsize::MIN,
    }
}

const fn nz_u32_clamped(v: u32) -> NonZeroU32 {
    match NonZeroU32::new(v) {
        Some(nz) => nz,
        None => NonZeroU32::MIN,
    }
}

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

/// Logging configuration for `shiro-server` (`Env > Config File > Default`).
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

/// Complete, flat runtime configuration for a `shiro-server` instance.
#[derive(Debug, Clone)]
pub struct ServerRuntimeConfig {
    pub bind: SocketAddr,
    pub root_dir: PathBuf,
    pub ws_inbound_idle_timeout: NonZeroDuration,
    pub max_unacked_ever_sent: NonZeroUsize,
    pub checkpoint_lag_threshold: u64,
    pub max_clock_drift: NonZeroDuration,
    pub actor_idle_hibernation_timeout: NonZeroDuration,
    pub sandbox_task_timeout: NonZeroDuration,
    pub sandbox_rotation_quota: NonZeroUsize,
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

impl Default for ServerRuntimeConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 8080)),
            root_dir: PathBuf::from(DEFAULT_SERVER_ROOT_DIR),
            ws_inbound_idle_timeout: NonZeroDuration::from_millis_clamped(45_000),
            max_unacked_ever_sent: nz_usize_clamped(512),
            checkpoint_lag_threshold: 1_000,
            max_clock_drift: NonZeroDuration::from_millis_clamped(300_000),
            actor_idle_hibernation_timeout: NonZeroDuration::from_millis_clamped(300_000),
            sandbox_task_timeout: NonZeroDuration::from_millis_clamped(30_000),
            sandbox_rotation_quota: nz_usize_clamped(100),
            sqlite_driver: SqliteDriverConfig {
                busy_timeout: NonZeroDuration::from_millis_clamped(5_000),
                read_pool_max_connections: nz_usize_clamped(8),
            },
            argon2: Argon2Params {
                memory_kib: nz_u32_clamped(65_536),
                iterations: nz_u32_clamped(3),
                parallelism: nz_u32_clamped(1),
            },
            jwt_signing_key: JwtSigningKey::from_bytes_32([0u8; 32]),
            jwt_verifying_key: JwtVerifyingKey::from_bytes_32([0u8; 32]),
            access_token_ttl: NonZeroDuration::from_millis_clamped(900_000),
            refresh_token_ttl: NonZeroDuration::from_millis_clamped(2_592_000_000),
            epub_limits: EpubIngestionLimits {
                max_entry_bytes: nz_usize_clamped(64 * 1024 * 1024),
                max_total_bytes: nz_usize_clamped(512 * 1024 * 1024),
                max_concurrent_parses: nz_usize_clamped(4),
            },
            pdf_limits: PdfSandboxLimits {
                max_workers: nz_usize_clamped(2),
                idle_scale_down: NonZeroDuration::from_millis_clamped(60_000),
            },
            actor_mailbox_capacity: nz_usize_clamped(256),
            logging: ServerLoggingConfig::default(),
        }
    }
}

impl ServerRuntimeConfig {
    /// Atomically saves the server configuration as TOML to `path`.
    pub fn save(&self, path: &Path) -> Result<()> {
        let doc = self.to_toml_document()?;
        let _ = write_server_toml_atomic(path, &doc, false)?;
        Ok(())
    }

    fn to_toml_document(&self) -> Result<DocumentMut> {
        let mut doc = DocumentMut::new();
        let workspace = self.root_dir.to_str().ok_or_else(|| {
            anyhow!(
                "server workspace path is not valid UTF-8: {}",
                self.root_dir.display()
            )
        })?;
        doc.insert("bind", toml_edit::value(self.bind.to_string()));
        doc.insert("workspace", toml_edit::value(workspace));

        let mut log = Table::new();
        log.insert("filter", toml_edit::value(self.logging.filter.as_str()));
        log.insert("file", toml_edit::value(self.logging.log_to_file));
        doc.insert("log", Item::Table(log));

        let mut auth = Table::new();
        auth.insert(
            "access_token_ttl_ms",
            toml_edit::value(duration_ms_i64(
                self.access_token_ttl,
                "auth.access_token_ttl_ms",
            )?),
        );
        auth.insert(
            "refresh_token_ttl_ms",
            toml_edit::value(duration_ms_i64(
                self.refresh_token_ttl,
                "auth.refresh_token_ttl_ms",
            )?),
        );
        doc.insert("auth", Item::Table(auth));

        let mut epub = Table::new();
        epub.insert(
            "max_entry_bytes",
            toml_edit::value(usize_i64(
                self.epub_limits.max_entry_bytes.get(),
                "epub.max_entry_bytes",
            )?),
        );
        epub.insert(
            "max_total_bytes",
            toml_edit::value(usize_i64(
                self.epub_limits.max_total_bytes.get(),
                "epub.max_total_bytes",
            )?),
        );
        epub.insert(
            "max_concurrent_parses",
            toml_edit::value(usize_i64(
                self.epub_limits.max_concurrent_parses.get(),
                "epub.max_concurrent_parses",
            )?),
        );
        doc.insert("epub", Item::Table(epub));

        let mut pdf = Table::new();
        pdf.insert(
            "max_workers",
            toml_edit::value(usize_i64(
                self.pdf_limits.max_workers.get(),
                "pdf.max_workers",
            )?),
        );
        pdf.insert(
            "idle_scale_down_ms",
            toml_edit::value(duration_ms_i64(
                self.pdf_limits.idle_scale_down,
                "pdf.idle_scale_down_ms",
            )?),
        );
        let mut pdf_sandbox = Table::new();
        pdf_sandbox.insert(
            "task_timeout_ms",
            toml_edit::value(duration_ms_i64(
                self.sandbox_task_timeout,
                "pdf.sandbox.task_timeout_ms",
            )?),
        );
        pdf_sandbox.insert(
            "rotation_quota",
            toml_edit::value(usize_i64(
                self.sandbox_rotation_quota.get(),
                "pdf.sandbox.rotation_quota",
            )?),
        );
        pdf.insert("sandbox", Item::Table(pdf_sandbox));
        doc.insert("pdf", Item::Table(pdf));

        let mut actor = Table::new();
        actor.insert(
            "mailbox_capacity",
            toml_edit::value(usize_i64(
                self.actor_mailbox_capacity.get(),
                "actor.mailbox_capacity",
            )?),
        );
        actor.insert(
            "idle_hibernation_timeout_ms",
            toml_edit::value(duration_ms_i64(
                self.actor_idle_hibernation_timeout,
                "actor.idle_hibernation_timeout_ms",
            )?),
        );
        doc.insert("actor", Item::Table(actor));

        let mut sync = Table::new();
        sync.insert(
            "max_unacked_ever_sent",
            toml_edit::value(usize_i64(
                self.max_unacked_ever_sent.get(),
                "sync.max_unacked_ever_sent",
            )?),
        );
        sync.insert(
            "checkpoint_lag_threshold",
            toml_edit::value(u64_i64(
                self.checkpoint_lag_threshold,
                "sync.checkpoint_lag_threshold",
            )?),
        );
        sync.insert(
            "max_clock_drift_ms",
            toml_edit::value(duration_ms_i64(
                self.max_clock_drift,
                "sync.max_clock_drift_ms",
            )?),
        );
        let mut sync_ws = Table::new();
        sync_ws.insert(
            "inbound_idle_timeout_ms",
            toml_edit::value(duration_ms_i64(
                self.ws_inbound_idle_timeout,
                "sync.ws.inbound_idle_timeout_ms",
            )?),
        );
        sync.insert("ws", Item::Table(sync_ws));
        doc.insert("sync", Item::Table(sync));

        Ok(doc)
    }

    /// Loads and validates server configuration from optional `--config` path (or `CONFIG` /
    /// `<workspace>/config.toml`), auto-generating default TOML when absent, then applying
    /// environment overrides (`Env > Config File > Default`).
    pub fn load(config_path: Option<&Path>) -> Result<Self> {
        let defaults = Self::default();
        let resolved_path = match config_path {
            Some(path) => path.to_path_buf(),
            None => match env_path("CONFIG") {
                Some(path) => path,
                None => env_path("WORKSPACE")
                    .unwrap_or_else(|| defaults.root_dir.clone())
                    .join(DEFAULT_SERVER_CONFIG_FILE_NAME),
            },
        };
        let doc = load_or_create_server_toml(&resolved_path, &defaults)?;
        let table: &dyn TableLike = doc.as_table();

        let bind = match env_parse::<SocketAddr>("BIND")? {
            Some(addr) => addr,
            None => match toml_str(table, &["bind"])? {
                Some(raw) => raw
                    .parse::<SocketAddr>()
                    .with_context(|| format!("invalid config field bind '{raw}'"))?,
                None => defaults.bind,
            },
        };
        let root_dir = match env_path("WORKSPACE") {
            Some(path) => path,
            None => match toml_str(table, &["workspace"])? {
                Some(raw) => PathBuf::from(raw),
                None => defaults.root_dir.clone(),
            },
        };

        let log_to_file = match env_string("LOG_FILE")? {
            Some(raw) => parse_bool_strict(&raw, "LOG_FILE")?,
            None => toml_bool(table, &["log", "file"])?.unwrap_or(defaults.logging.log_to_file),
        };
        let filter = if let Some(raw) = env_string("LOG_FILTER")? {
            validate_log_filter(&raw, "LOG_FILTER")?
        } else if let Some(raw) = env_string(tracing_subscriber::EnvFilter::DEFAULT_ENV)? {
            validate_log_filter(&raw, tracing_subscriber::EnvFilter::DEFAULT_ENV)?
        } else if let Some(raw) = toml_str(table, &["log", "filter"])? {
            validate_log_filter(&raw, "log.filter")?
        } else {
            defaults.logging.filter.clone()
        };

        let access_token_ttl = resolve_nz_ms(
            table,
            "AUTH_ACCESS_TOKEN_TTL_MS",
            &["auth", "access_token_ttl_ms"],
            defaults.access_token_ttl,
        )?;
        let refresh_token_ttl = resolve_nz_ms(
            table,
            "AUTH_REFRESH_TOKEN_TTL_MS",
            &["auth", "refresh_token_ttl_ms"],
            defaults.refresh_token_ttl,
        )?;

        let max_entry_bytes = resolve_nz_usize(
            table,
            "EPUB_MAX_ENTRY_BYTES",
            &["epub", "max_entry_bytes"],
            defaults.epub_limits.max_entry_bytes,
        )?;
        let max_total_bytes = resolve_nz_usize(
            table,
            "EPUB_MAX_TOTAL_BYTES",
            &["epub", "max_total_bytes"],
            defaults.epub_limits.max_total_bytes,
        )?;
        ensure!(
            max_entry_bytes <= max_total_bytes,
            "epub.max_entry_bytes ({max_entry_bytes}) must be <= epub.max_total_bytes ({max_total_bytes})"
        );
        let max_concurrent_parses = resolve_nz_usize(
            table,
            "EPUB_MAX_CONCURRENT_PARSES",
            &["epub", "max_concurrent_parses"],
            defaults.epub_limits.max_concurrent_parses,
        )?;

        let pdf_max_workers = resolve_nz_usize(
            table,
            "PDF_MAX_WORKERS",
            &["pdf", "max_workers"],
            defaults.pdf_limits.max_workers,
        )?;
        let pdf_idle_scale_down = resolve_nz_ms(
            table,
            "PDF_IDLE_SCALE_DOWN_MS",
            &["pdf", "idle_scale_down_ms"],
            defaults.pdf_limits.idle_scale_down,
        )?;
        let sandbox_task_timeout = resolve_nz_ms(
            table,
            "PDF_SANDBOX_TASK_TIMEOUT_MS",
            &["pdf", "sandbox", "task_timeout_ms"],
            defaults.sandbox_task_timeout,
        )?;
        let sandbox_rotation_quota = resolve_nz_usize(
            table,
            "PDF_SANDBOX_ROTATION_QUOTA",
            &["pdf", "sandbox", "rotation_quota"],
            defaults.sandbox_rotation_quota,
        )?;

        let actor_mailbox_capacity = resolve_nz_usize(
            table,
            "ACTOR_MAILBOX_CAPACITY",
            &["actor", "mailbox_capacity"],
            defaults.actor_mailbox_capacity,
        )?;
        let actor_idle_hibernation_timeout = resolve_nz_ms(
            table,
            "ACTOR_IDLE_HIBERNATION_TIMEOUT_MS",
            &["actor", "idle_hibernation_timeout_ms"],
            defaults.actor_idle_hibernation_timeout,
        )?;

        let max_unacked_ever_sent = resolve_nz_usize(
            table,
            "SYNC_MAX_UNACKED_EVER_SENT",
            &["sync", "max_unacked_ever_sent"],
            defaults.max_unacked_ever_sent,
        )?;
        let checkpoint_lag_threshold = resolve_u64(
            table,
            "SYNC_CHECKPOINT_LAG_THRESHOLD",
            &["sync", "checkpoint_lag_threshold"],
            defaults.checkpoint_lag_threshold,
        )?;
        let max_clock_drift = resolve_nz_ms(
            table,
            "SYNC_MAX_CLOCK_DRIFT_MS",
            &["sync", "max_clock_drift_ms"],
            defaults.max_clock_drift,
        )?;
        let ws_inbound_idle_timeout = resolve_nz_ms(
            table,
            "SYNC_WS_INBOUND_IDLE_TIMEOUT_MS",
            &["sync", "ws", "inbound_idle_timeout_ms"],
            defaults.ws_inbound_idle_timeout,
        )?;

        let (jwt_signing_key, jwt_verifying_key) = load_or_create_jwt_key(&root_dir)?;

        Ok(Self {
            bind,
            root_dir,
            ws_inbound_idle_timeout,
            max_unacked_ever_sent,
            checkpoint_lag_threshold,
            max_clock_drift,
            actor_idle_hibernation_timeout,
            sandbox_task_timeout,
            sandbox_rotation_quota,
            sqlite_driver: defaults.sqlite_driver,
            argon2: defaults.argon2,
            jwt_signing_key,
            jwt_verifying_key,
            access_token_ttl,
            refresh_token_ttl,
            epub_limits: EpubIngestionLimits {
                max_entry_bytes,
                max_total_bytes,
                max_concurrent_parses,
            },
            pdf_limits: PdfSandboxLimits {
                max_workers: pdf_max_workers,
                idle_scale_down: pdf_idle_scale_down,
            },
            actor_mailbox_capacity,
            logging: ServerLoggingConfig {
                log_to_file,
                filter,
            },
        })
    }

    #[must_use]
    pub fn identity_db_path(&self) -> PathBuf {
        self.root_dir.join("identity.db")
    }

    #[must_use]
    pub fn user_projection_db_path(&self, user_id: UserId) -> PathBuf {
        user_dir(&self.root_dir, user_id).join("library.db")
    }

    #[must_use]
    pub fn user_lsm_dir(&self, user_id: UserId) -> PathBuf {
        user_dir(&self.root_dir, user_id).join("lsm")
    }

    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.root_dir.join("logs")
    }
}

fn user_dir(root_dir: &Path, user_id: UserId) -> PathBuf {
    root_dir.join("users").join(user_id.into_inner().to_string())
}

fn load_or_create_server_toml(path: &Path, defaults: &ServerRuntimeConfig) -> Result<DocumentMut> {
    match fs::read_to_string(path) {
        Ok(raw) => raw
            .parse::<DocumentMut>()
            .with_context(|| format!("invalid server config TOML at {}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let doc = defaults.to_toml_document()?;
            if write_server_toml_atomic(path, &doc, true)? {
                Ok(doc)
            } else {
                let raw = fs::read_to_string(path).with_context(|| {
                    format!("failed to read server config {}", path.display())
                })?;
                raw.parse::<DocumentMut>()
                    .with_context(|| format!("invalid server config TOML at {}", path.display()))
            }
        }
        Err(err) => {
            Err(err).with_context(|| format!("failed to read server config {}", path.display()))
        }
    }
}

fn write_server_toml_atomic(path: &Path, doc: &DocumentMut, noclobber: bool) -> Result<bool> {
    let parent_dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent_dir).with_context(|| {
        format!(
            "failed to create server config directory {}",
            parent_dir.display()
        )
    })?;
    let mut temp = NamedTempFile::new_in(parent_dir)
        .context("failed to create temporary server config file")?;
    let serialized = doc.to_string();
    temp.write_all(serialized.as_bytes())
        .context("failed to write server config")?;
    temp.as_file()
        .sync_all()
        .context("failed to sync server config")?;
    if noclobber {
        match temp.persist_noclobber(path) {
            Ok(_) => Ok(true),
            Err(persist_err)
                if persist_err.error.kind() == std::io::ErrorKind::AlreadyExists =>
            {
                Ok(false)
            }
            Err(persist_err) => Err(persist_err.error).with_context(|| {
                format!("failed to write server config {}", path.display())
            }),
        }
    } else {
        temp.persist(path)
            .map_err(|persist_err| persist_err.error)
            .with_context(|| format!("failed to write server config {}", path.display()))?;
        Ok(true)
    }
}

fn load_or_create_jwt_key(root_dir: &Path) -> Result<(JwtSigningKey, JwtVerifyingKey)> {
    fs::create_dir_all(root_dir)
        .with_context(|| format!("failed to create root directory {}", root_dir.display()))?;
    let key_path = root_dir.join("jwt_hs256.key");
    let raw = match fs::read(&key_path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut key = Vec::with_capacity(32);
            key.extend_from_slice(&Uuid::new_v4().into_bytes());
            key.extend_from_slice(&Uuid::new_v4().into_bytes());
            let tmp = root_dir.join(format!(".jwt_hs256.key.{}.tmp", Uuid::new_v4()));
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let write_res = opts
                .open(&tmp)
                .and_then(|mut f| {
                    f.write_all(&key)?;
                    f.sync_all()
                });
            let link_res = write_res.as_ref().ok().map(|()| fs::hard_link(&tmp, &key_path));
            if let Err(e) = fs::remove_file(&tmp)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(error = %e, "failed to clean temporary JWT key");
            }
            write_res.context("failed to write temporary JWT key")?;
            match link_res.ok_or_else(|| anyhow!("missing JWT key publish result"))? {
                Ok(()) => {
                    #[cfg(unix)]
                    fs::File::open(root_dir)
                        .and_then(|d| d.sync_all())
                        .context("failed to sync root directory after writing JWT key")?;
                    key
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    fs::read(&key_path).context("failed to read JWT key")?
                }
                Err(e) => return Err(e).context("failed to publish JWT key"),
            }
        }
        Err(err) => return Err(err).context("failed to read JWT key"),
    };
    ensure!(
        raw.len() == 32,
        "jwt_hs256.key must be 32 bytes, found {}",
        raw.len()
    );
    Ok((
        JwtSigningKey::try_from_bytes(&raw)?,
        JwtVerifyingKey::try_from_bytes(&raw)?,
    ))
}

fn table_get<'a>(root: &'a dyn TableLike, path: &[&str]) -> Result<Option<&'a Item>> {
    let Some((leaf, parents)) = path.split_last() else {
        return Ok(None);
    };
    let mut current: &dyn TableLike = root;
    for (idx, seg) in parents.iter().enumerate() {
        match current.get(seg).filter(|item| !item.is_none()) {
            Some(item) => {
                let prefix = parents.get(..=idx).map_or((*seg).to_owned(), |s| s.join("."));
                current = item
                    .as_table_like()
                    .ok_or_else(|| anyhow!("invalid config field {prefix}: expected TOML table"))?;
            }
            None => return Ok(None),
        }
    }
    Ok(current.get(leaf).filter(|item| !item.is_none()))
}

fn toml_str(root: &dyn TableLike, path: &[&str]) -> Result<Option<String>> {
    let Some(item) = table_get(root, path)? else {
        return Ok(None);
    };
    let raw = item
        .as_str()
        .ok_or_else(|| anyhow!("invalid config field {}: expected string", path.join(".")))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(trimmed.to_owned()))
}

fn toml_bool(root: &dyn TableLike, path: &[&str]) -> Result<Option<bool>> {
    let Some(item) = table_get(root, path)? else {
        return Ok(None);
    };
    let b = item
        .as_bool()
        .ok_or_else(|| anyhow!("invalid config field {}: expected boolean", path.join(".")))?;
    Ok(Some(b))
}

fn toml_u64(root: &dyn TableLike, path: &[&str]) -> Result<Option<u64>> {
    let Some(item) = table_get(root, path)? else {
        return Ok(None);
    };
    let n = item
        .as_integer()
        .ok_or_else(|| anyhow!("invalid config field {}: expected integer", path.join(".")))?;
    u64::try_from(n).map(Some).map_err(|_| {
        anyhow!(
            "invalid config field {}: expected non-negative integer",
            path.join(".")
        )
    })
}

fn toml_usize(root: &dyn TableLike, path: &[&str]) -> Result<Option<usize>> {
    let Some(n) = toml_u64(root, path)? else {
        return Ok(None);
    };
    usize::try_from(n)
        .map(Some)
        .map_err(|_| anyhow!("invalid config field {}: integer overflow", path.join(".")))
}

fn env_path(key: &str) -> Option<PathBuf> {
    let raw = std::env::var_os(key)?;
    if raw.is_empty() || raw.to_str().is_some_and(|s| s.trim().is_empty()) {
        return None;
    }
    Some(PathBuf::from(raw))
}

fn env_string(key: &str) -> Result<Option<String>> {
    let Some(raw) = std::env::var_os(key) else {
        return Ok(None);
    };
    let s = raw
        .into_string()
        .map_err(|_| anyhow!("{key} is not valid UTF-8"))?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(trimmed.to_owned()))
}

fn env_parse<T>(key: &str) -> Result<Option<T>>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    let Some(raw) = env_string(key)? else {
        return Ok(None);
    };
    raw.parse::<T>()
        .map(Some)
        .map_err(|e| anyhow!("invalid {key} '{raw}': {e}"))
}

fn resolve_u64(
    table: &dyn TableLike,
    env_key: &str,
    path: &[&str],
    default: u64,
) -> Result<u64> {
    if let Some(val) = env_parse::<u64>(env_key)? {
        return Ok(val);
    }
    Ok(toml_u64(table, path)?.unwrap_or(default))
}

fn resolve_usize(
    table: &dyn TableLike,
    env_key: &str,
    path: &[&str],
    default: usize,
) -> Result<usize> {
    if let Some(val) = env_parse::<usize>(env_key)? {
        return Ok(val);
    }
    Ok(toml_usize(table, path)?.unwrap_or(default))
}

fn resolve_nz_usize(
    table: &dyn TableLike,
    env_key: &str,
    path: &[&str],
    default: NonZeroUsize,
) -> Result<NonZeroUsize> {
    let val = resolve_usize(table, env_key, path, default.get())?;
    nz_usize(val, &path.join("."))
}

fn resolve_nz_ms(
    table: &dyn TableLike,
    env_key: &str,
    path: &[&str],
    default: NonZeroDuration,
) -> Result<NonZeroDuration> {
    let default_ms = u64::try_from(default.get().as_millis())
        .with_context(|| format!("default {} overflows u64 milliseconds", path.join(".")))?;
    let ms = resolve_u64(table, env_key, path, default_ms)?;
    NonZeroDuration::try_new(Duration::from_millis(ms))
        .with_context(|| format!("invalid {}: must be > 0ms", path.join(".")))
}

fn parse_bool_strict(raw: &str, name: &str) -> Result<bool> {
    match raw {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => bail!("invalid {name} '{raw}': expected 'true' or 'false'"),
    }
}

fn validate_log_filter(raw: &str, source: &str) -> Result<String> {
    let trimmed = raw.trim();
    tracing_subscriber::EnvFilter::try_new(trimmed)
        .map_err(|e| anyhow!("invalid {source} '{trimmed}': {e}"))?;
    Ok(trimmed.to_owned())
}

fn nz_usize(v: usize, name: &str) -> Result<NonZeroUsize> {
    NonZeroUsize::new(v).ok_or_else(|| anyhow!("{name} must be > 0"))
}

fn usize_i64(v: usize, field: &str) -> Result<i64> {
    i64::try_from(v).with_context(|| format!("{field} overflows TOML integer"))
}

fn u64_i64(v: u64, field: &str) -> Result<i64> {
    i64::try_from(v).with_context(|| format!("{field} overflows TOML integer"))
}

fn duration_ms_i64(d: NonZeroDuration, field: &str) -> Result<i64> {
    i64::try_from(d.get().as_millis()).with_context(|| format!("{field} overflows TOML integer"))
}
