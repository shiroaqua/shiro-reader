use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use domain::{DeviceId, ServerId, SessionId, UserId};
use error_catalog::AppLocale;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike};
use uuid::Uuid;

pub const CONFIG_SCHEMA_VERSION: u32 = 1;
pub const SETTINGS_FILE_NAME: &str = "settings.toml";
pub const DEFAULT_IMPORT_CONCURRENCY: usize = 4;
pub const MAX_IMPORT_CONCURRENCY: usize = 16;

pub const fn default_import_concurrency() -> usize {
    DEFAULT_IMPORT_CONCURRENCY
}

pub fn default_device_id() -> DeviceId {
    DeviceId::from_uuid(Uuid::now_v7())
}

pub fn clamp_import_concurrency(value: usize) -> usize {
    value.clamp(1, MAX_IMPORT_CONCURRENCY)
}

/// UI color theme persisted in client settings and applied via `data-theme` in the UI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum AppTheme {
    #[default]
    Default,
    Pink,
    Green,
    Blue,
    Yellow,
}

impl AppTheme {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Pink => "pink",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Yellow => "yellow",
        }
    }

    fn parse_str(raw: &str) -> Result<Self> {
        match raw {
            "default" => Ok(Self::Default),
            "pink" => Ok(Self::Pink),
            "green" => Ok(Self::Green),
            "blue" => Ok(Self::Blue),
            "yellow" => Ok(Self::Yellow),
            _ => bail!("invalid app.theme '{raw}'"),
        }
    }
}

/// Configurable log level for desktop clients (`settings.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientLogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl ClientLogLevel {
    /// Compile-time default log level: `debug` in debug builds, `info` in release builds.
    pub const fn compile_default() -> Self {
        if cfg!(debug_assertions) {
            Self::Debug
        } else {
            Self::Info
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }

    fn parse_str(raw: &str) -> Result<Self> {
        match raw {
            "error" => Ok(Self::Error),
            "warn" => Ok(Self::Warn),
            "info" => Ok(Self::Info),
            "debug" => Ok(Self::Debug),
            "trace" => Ok(Self::Trace),
            _ => bail!("invalid log.level '{raw}'"),
        }
    }
}

/// Platform-specific capabilities supplied by the host (Windows/Linux desktop vs Android).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformCapabilities {
    pub can_pick_library_dir: bool,
    pub can_configure_log_level: bool,
    pub can_import_books: bool,
    pub retain_completed_imports: bool,
    pub default_library_root: PathBuf,
    pub cover_url_base: String,
    pub font_url_base: String,
    pub can_enumerate_system_fonts: bool,
}

impl PlatformCapabilities {
    pub fn current_host(default_library_root: PathBuf) -> Self {
        #[cfg(target_os = "android")]
        let (
            can_pick_library_dir,
            can_configure_log_level,
            can_import_books,
            retain_completed_imports,
            cover_url_base,
            font_url_base,
            can_enumerate_system_fonts,
        ) = (
            false,
            false,
            true,
            true,
            "http://shiro-cover.localhost/book/".to_owned(),
            "http://shiro-font.localhost/font/".to_owned(),
            false,
        );

        #[cfg(target_os = "windows")]
        let (
            can_pick_library_dir,
            can_configure_log_level,
            can_import_books,
            retain_completed_imports,
            cover_url_base,
            font_url_base,
            can_enumerate_system_fonts,
        ) = (
            true,
            true,
            true,
            false,
            "http://shiro-cover.localhost/book/".to_owned(),
            "http://shiro-font.localhost/font/".to_owned(),
            true,
        );

        #[cfg(not(any(target_os = "android", target_os = "windows")))]
        let (
            can_pick_library_dir,
            can_configure_log_level,
            can_import_books,
            retain_completed_imports,
            cover_url_base,
            font_url_base,
            can_enumerate_system_fonts,
        ) = (
            true,
            true,
            true,
            false,
            "shiro-cover://localhost/book/".to_owned(),
            "shiro-font://localhost/font/".to_owned(),
            true,
        );

        Self {
            can_pick_library_dir,
            can_configure_log_level,
            can_import_books,
            retain_completed_imports,
            default_library_root,
            cover_url_base,
            font_url_base,
            can_enumerate_system_fonts,
        }
    }
}

/// Host-local active workspace binding anchored strictly by `(server_id, user_id)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PersistedWorkspaceSelection {
    #[default]
    UnboundLocal,
    BoundRemote {
        #[specta(type = String)]
        server_id: ServerId,
        #[specta(type = String)]
        user_id: UserId,
    },
}

/// Host-local server profile mapping a stable `(server_id, user_id)` anchor to a mutable endpoint URL and session credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostServerProfile {
    pub server_id: ServerId,
    pub user_id: UserId,
    pub session_id: SessionId,
    pub server_url: String,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
}

/// Persistent local client configuration kept strictly separate from library data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    pub schema_version: u32,
    pub locale: AppLocale,
    pub theme: AppTheme,
    pub local_library_root: Option<PathBuf>,
    pub log_level: Option<ClientLogLevel>,
    pub log_to_file: bool,
    pub import_concurrency: usize,
    pub device_id: DeviceId,
    pub active_workspace: PersistedWorkspaceSelection,
    pub server_profiles: Vec<HostServerProfile>,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            locale: AppLocale::En,
            theme: AppTheme::default(),
            local_library_root: None,
            log_level: None,
            log_to_file: false,
            import_concurrency: DEFAULT_IMPORT_CONCURRENCY,
            device_id: default_device_id(),
            active_workspace: PersistedWorkspaceSelection::UnboundLocal,
            server_profiles: Vec::new(),
        }
    }
}

impl ClientConfig {
    pub fn initial(detected_locale: AppLocale) -> Self {
        Self {
            locale: detected_locale,
            ..Self::default()
        }
    }

    pub fn find_server_profile(
        &self,
        server_id: ServerId,
        user_id: UserId,
    ) -> Option<&HostServerProfile> {
        self.server_profiles
            .iter()
            .find(|profile| profile.server_id == server_id && profile.user_id == user_id)
    }

    pub fn upsert_server_profile(&mut self, profile: HostServerProfile) {
        if let Some(existing) = self.server_profiles.iter_mut().find(|existing| {
            existing.server_id == profile.server_id && existing.user_id == profile.user_id
        }) {
            *existing = profile;
        } else {
            self.server_profiles.push(profile);
        }
    }

    /// Resolves the effective local library root respecting platform rules:
    /// Android ALWAYS uses the fixed private app directory.
    pub fn effective_local_root(&self, capabilities: &PlatformCapabilities) -> PathBuf {
        if !capabilities.can_pick_library_dir {
            return capabilities.default_library_root.clone();
        }
        self.local_library_root
            .as_ref()
            .filter(|path| !path.as_os_str().is_empty())
            .cloned()
            .unwrap_or_else(|| capabilities.default_library_root.clone())
    }

    /// Resolves the effective log level respecting platform rules:
    /// mobile targets ALWAYS use the compile-time default log level.
    pub fn effective_log_level(&self, capabilities: &PlatformCapabilities) -> ClientLogLevel {
        if !capabilities.can_configure_log_level {
            return ClientLogLevel::compile_default();
        }
        self.log_level
            .unwrap_or_else(ClientLogLevel::compile_default)
    }

    /// Resolves whether daily file logging is enabled respecting platform rules:
    /// mobile targets ALWAYS disable file logging.
    pub fn effective_log_to_file(&self, capabilities: &PlatformCapabilities) -> bool {
        capabilities.can_configure_log_level && self.log_to_file
    }
}

/// Atomic file-backed persistence for [`ClientConfig`].
#[derive(Debug, Clone)]
pub struct ConfigStore {
    config_dir: PathBuf,
    settings_path: PathBuf,
}

impl ConfigStore {
    pub fn new(config_dir: impl Into<PathBuf>) -> Self {
        let config_dir = config_dir.into();
        let settings_path = config_dir.join(SETTINGS_FILE_NAME);
        Self {
            config_dir,
            settings_path,
        }
    }

    pub fn settings_path(&self) -> &Path {
        &self.settings_path
    }

    pub fn exists(&self) -> bool {
        self.settings_path.exists()
    }

    /// Loads existing settings if present; returns `Ok(None)` on first launch.
    pub fn load(&self) -> Result<Option<ClientConfig>> {
        let raw = match fs::read_to_string(&self.settings_path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("failed to read client config at {}", self.settings_path.display())
                });
            }
        };
        let doc = raw.parse::<DocumentMut>().with_context(|| {
            format!("invalid client config TOML at {}", self.settings_path.display())
        })?;
        parse_client_config(doc.as_table())
            .with_context(|| {
                format!("invalid client config schema at {}", self.settings_path.display())
            })
            .map(Some)
    }

    /// Loads `settings.toml` if present, or atomically auto-generates defaults when absent.
    pub fn load_or_create(&self, detected_locale: AppLocale) -> Result<ClientConfig> {
        if let Some(existing) = self.load()? {
            return Ok(existing);
        }
        let initial = ClientConfig::initial(detected_locale);
        if self.write_config_atomic(&initial, true)? {
            return Ok(initial);
        }
        self.load()?.ok_or_else(|| {
            anyhow!(
                "client config missing after creation at {}",
                self.settings_path.display()
            )
        })
    }

    /// Atomically writes settings via a temporary file in the same directory + rename.
    pub fn save(&self, config: &ClientConfig) -> Result<()> {
        let _ = self.write_config_atomic(config, false)?;
        Ok(())
    }

    fn write_config_atomic(&self, config: &ClientConfig, noclobber: bool) -> Result<bool> {
        fs::create_dir_all(&self.config_dir).with_context(|| {
            format!(
                "failed to create client config directory {}",
                self.config_dir.display()
            )
        })?;

        let serialized = client_config_to_toml_doc(config)?.to_string();
        let mut temp = NamedTempFile::new_in(&self.config_dir).with_context(|| {
            format!(
                "failed to create temp file in {}",
                self.config_dir.display()
            )
        })?;
        temp.write_all(serialized.as_bytes()).with_context(|| {
            format!("failed to write temp file {}", temp.path().display())
        })?;
        temp.as_file().sync_all().with_context(|| {
            format!("failed to sync temp file {}", temp.path().display())
        })?;
        if noclobber {
            match temp.persist_noclobber(&self.settings_path) {
                Ok(_) => Ok(true),
                Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                Err(err) => Err(err.error).with_context(|| {
                    format!("failed to persist {}", self.settings_path.display())
                }),
            }
        } else {
            temp.persist(&self.settings_path).map_err(|err| err.error).with_context(|| {
                format!("failed to persist {}", self.settings_path.display())
            })?;
            Ok(true)
        }
    }
}

fn parse_client_config(root: &dyn TableLike) -> Result<ClientConfig> {
    let schema_version = root
        .get("schema_version")
        .filter(|item| !item.is_none())
        .and_then(Item::as_integer)
        .ok_or_else(|| anyhow!("missing or invalid integer schema_version"))?;
    ensure!(
        schema_version == i64::from(CONFIG_SCHEMA_VERSION),
        "unsupported schema version {schema_version}"
    );

    let device_id = match opt_str(root, "device_id")? {
        Some(raw) => DeviceId::from_uuid(parse_uuid(&raw, "device_id")?),
        None => default_device_id(),
    };

    let app = req_table(root, "app")?;
    let locale_raw = req_str(app, "locale", "app.locale")?;
    let locale = parse_locale(&locale_raw)?;
    let theme = match opt_str(app, "theme")? {
        Some(raw) => AppTheme::parse_str(&raw)?,
        None => AppTheme::default(),
    };

    let local_library_root = match opt_table(root, "library")? {
        Some(lib) => opt_str(lib, "local_root")?.map(PathBuf::from),
        None => None,
    };

    let import_concurrency = match opt_table(root, "import")? {
        Some(import) => match import.get("concurrency").filter(|item| !item.is_none()) {
            Some(val) => {
                let raw = val
                    .as_integer()
                    .ok_or_else(|| anyhow!("invalid import.concurrency: expected integer"))?;
                let parsed = usize::try_from(raw)
                    .map_err(|_| anyhow!("invalid import.concurrency: must be >= 0"))?;
                clamp_import_concurrency(parsed)
            }
            None => DEFAULT_IMPORT_CONCURRENCY,
        },
        None => DEFAULT_IMPORT_CONCURRENCY,
    };

    let (log_level, log_to_file) = match opt_table(root, "log")? {
        Some(log) => {
            let level = match opt_str(log, "level")? {
                Some(raw) => Some(ClientLogLevel::parse_str(&raw)?),
                None => None,
            };
            let file = opt_bool(log, "file", "log.file")?.unwrap_or(false);
            (level, file)
        }
        None => (None, false),
    };

    let active_workspace = match opt_table(root, "workspace")? {
        Some(ws) => match opt_str(ws, "mode")?.as_deref() {
            None | Some("unbound_local") => PersistedWorkspaceSelection::UnboundLocal,
            Some("bound_remote") => {
                let sid = parse_uuid(
                    &req_str(ws, "server_id", "workspace.server_id")?,
                    "workspace.server_id",
                )?;
                let uid = parse_uuid(
                    &req_str(ws, "user_id", "workspace.user_id")?,
                    "workspace.user_id",
                )?;
                PersistedWorkspaceSelection::BoundRemote {
                    server_id: ServerId::from_uuid(sid),
                    user_id: UserId::from_uuid(uid),
                }
            }
            Some(other) => bail!("invalid workspace.mode '{other}'"),
        },
        None => PersistedWorkspaceSelection::UnboundLocal,
    };

    let mut server_profiles = Vec::new();
    for tbl in opt_table_array(root, "server_profiles")? {
        server_profiles.push(HostServerProfile {
            server_id: ServerId::from_uuid(parse_uuid(
                &req_str(tbl, "server_id", "server_profiles.server_id")?,
                "server_profiles.server_id",
            )?),
            user_id: UserId::from_uuid(parse_uuid(
                &req_str(tbl, "user_id", "server_profiles.user_id")?,
                "server_profiles.user_id",
            )?),
            session_id: SessionId::from_uuid(parse_uuid(
                &req_str(tbl, "session_id", "server_profiles.session_id")?,
                "server_profiles.session_id",
            )?),
            server_url: req_str(tbl, "server_url", "server_profiles.server_url")?,
            access_token: opt_str(tbl, "access_token")?,
            refresh_token: opt_str(tbl, "refresh_token")?,
        });
    }

    Ok(ClientConfig {
        schema_version: CONFIG_SCHEMA_VERSION,
        locale,
        theme,
        local_library_root,
        log_level,
        log_to_file,
        import_concurrency,
        device_id,
        active_workspace,
        server_profiles,
    })
}

fn client_config_to_toml_doc(config: &ClientConfig) -> Result<DocumentMut> {
    let mut doc = DocumentMut::new();
    doc.insert(
        "schema_version",
        toml_edit::value(i64::from(config.schema_version)),
    );
    doc.insert(
        "device_id",
        toml_edit::value(config.device_id.as_uuid().to_string()),
    );

    let mut app = Table::new();
    app.insert("locale", toml_edit::value(locale_as_str(config.locale)));
    app.insert("theme", toml_edit::value(config.theme.as_str()));
    doc.insert("app", Item::Table(app));

    if let Some(local_root) = &config.local_library_root {
        let mut library = Table::new();
        library.insert(
            "local_root",
            toml_edit::value(local_root.to_string_lossy().as_ref()),
        );
        doc.insert("library", Item::Table(library));
    }

    let mut import = Table::new();
    let concurrency = i64::try_from(clamp_import_concurrency(config.import_concurrency))
        .context("import.concurrency overflows TOML integer")?;
    import.insert("concurrency", toml_edit::value(concurrency));
    doc.insert("import", Item::Table(import));

    let mut log = Table::new();
    if let Some(level) = config.log_level {
        log.insert("level", toml_edit::value(level.as_str()));
    }
    log.insert("file", toml_edit::value(config.log_to_file));
    doc.insert("log", Item::Table(log));

    let mut workspace = Table::new();
    match config.active_workspace {
        PersistedWorkspaceSelection::UnboundLocal => {
            workspace.insert("mode", toml_edit::value("unbound_local"));
        }
        PersistedWorkspaceSelection::BoundRemote { server_id, user_id } => {
            workspace.insert("mode", toml_edit::value("bound_remote"));
            workspace.insert(
                "server_id",
                toml_edit::value(server_id.as_uuid().to_string()),
            );
            workspace.insert("user_id", toml_edit::value(user_id.as_uuid().to_string()));
        }
    }
    doc.insert("workspace", Item::Table(workspace));

    if !config.server_profiles.is_empty() {
        let mut profiles = ArrayOfTables::new();
        for profile in &config.server_profiles {
            let mut tbl = Table::new();
            tbl.insert(
                "server_id",
                toml_edit::value(profile.server_id.as_uuid().to_string()),
            );
            tbl.insert(
                "user_id",
                toml_edit::value(profile.user_id.as_uuid().to_string()),
            );
            tbl.insert(
                "session_id",
                toml_edit::value(profile.session_id.as_uuid().to_string()),
            );
            tbl.insert("server_url", toml_edit::value(profile.server_url.as_str()));
            if let Some(token) = &profile.access_token {
                tbl.insert("access_token", toml_edit::value(token.as_str()));
            }
            if let Some(token) = &profile.refresh_token {
                tbl.insert("refresh_token", toml_edit::value(token.as_str()));
            }
            profiles.push(tbl);
        }
        doc.insert("server_profiles", Item::ArrayOfTables(profiles));
    }

    Ok(doc)
}

fn locale_as_str(locale: AppLocale) -> &'static str {
    match locale {
        AppLocale::Zh => "zh",
        AppLocale::En => "en",
    }
}

fn parse_locale(raw: &str) -> Result<AppLocale> {
    match raw {
        "zh" => Ok(AppLocale::Zh),
        "en" => Ok(AppLocale::En),
        _ => bail!("invalid app.locale '{raw}'"),
    }
}

fn parse_uuid(raw: &str, field: &str) -> Result<Uuid> {
    Uuid::parse_str(raw).with_context(|| format!("invalid UUID in {field}"))
}

fn req_table<'a>(table: &'a dyn TableLike, key: &str) -> Result<&'a dyn TableLike> {
    table
        .get(key)
        .filter(|item| !item.is_none())
        .and_then(Item::as_table_like)
        .ok_or_else(|| anyhow!("missing or invalid [{key}] table"))
}

fn opt_table<'a>(table: &'a dyn TableLike, key: &str) -> Result<Option<&'a dyn TableLike>> {
    match table.get(key).filter(|item| !item.is_none()) {
        Some(item) => item
            .as_table_like()
            .ok_or_else(|| anyhow!("invalid [{key}]: expected TOML table"))
            .map(Some),
        None => Ok(None),
    }
}

fn opt_table_array<'a>(
    table: &'a dyn TableLike,
    key: &str,
) -> Result<Vec<&'a dyn TableLike>> {
    let Some(item) = table.get(key).filter(|item| !item.is_none()) else {
        return Ok(Vec::new());
    };
    if let Some(aot) = item.as_array_of_tables() {
        return Ok(aot.iter().map(|t| t as &dyn TableLike).collect());
    }
    if let Some(arr) = item.as_array() {
        return arr
            .iter()
            .enumerate()
            .map(|(idx, v)| {
                v.as_inline_table()
                    .map(|t| t as &dyn TableLike)
                    .ok_or_else(|| anyhow!("{key}[{idx}] must be a TOML table"))
            })
            .collect();
    }
    bail!("{key} must be a TOML array of tables")
}

fn req_str(table: &dyn TableLike, key: &str, path: &str) -> Result<String> {
    opt_str(table, key)?.ok_or_else(|| anyhow!("missing required field {path}"))
}

fn opt_str(table: &dyn TableLike, key: &str) -> Result<Option<String>> {
    match table.get(key).filter(|item| !item.is_none()) {
        Some(item) => item
            .as_str()
            .ok_or_else(|| anyhow!("invalid {key}: expected string"))
            .map(|s| Some(s.to_owned())),
        None => Ok(None),
    }
}

fn opt_bool(table: &dyn TableLike, key: &str, path: &str) -> Result<Option<bool>> {
    match table.get(key).filter(|item| !item.is_none()) {
        Some(item) => item
            .as_bool()
            .ok_or_else(|| anyhow!("invalid {path}: expected boolean"))
            .map(Some),
        None => Ok(None),
    }
}
