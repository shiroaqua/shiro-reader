use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::Context;
use argon2::Params;
use dashmap::DashMap;
use shiro_core::{
    application::{
        identity::{
            authentication::{
                errors::AuthenticationApplicationError,
                service::{AuthenticationCommandService, AuthenticationQueryService},
            },
            errors::IdentityApplicationError,
            ports::UserLibraryProvisioner,
            user::{
                queries::GetUsersQuery,
                service::{UserCommandService, UserQueryService},
            },
        },
        library::{
            book::file::service::{BookFileService, UploadTimeoutPolicy},
            context::LibraryContext,
        },
    },
    infrastructure::{
        crypto::CryptoService,
        db::pool::{connect_identity, connect_library},
        library_runtime::{SqliteBookFileService, SqliteLibraryContext},
        pdfium::load_server_pdfium,
        repositories::{
            book_repository::SqliteBookRepository,
            session_repository::SqliteSessionRepository,
            tag_repository::SqliteTagRepository,
            user_repository::SqliteUserRepository,
        },
        storage::book_file_storage::LocalBookFileStorage,
    },
};
use toasty::Db;

use crate::{app::DEFAULT_STANDARD_REQUEST_TIMEOUT, config::Config, infrastructure::dependencies};

pub type ServerUserCommandService =
    UserCommandService<SqliteUserRepository, UserDatabaseProvider, CryptoService>;
pub type ServerAuthenticationCommandService =
    AuthenticationCommandService<SqliteUserRepository, SqliteSessionRepository, CryptoService>;
pub type ServerAuthenticationQueryService = AuthenticationQueryService<CryptoService>;

#[derive(Clone)]
pub struct AppState {
    pub user_command_service: Arc<ServerUserCommandService>,
    pub user_query_service: Arc<UserQueryService>,
    pub auth_command_service: Arc<ServerAuthenticationCommandService>,
    pub auth_query_service: Arc<ServerAuthenticationQueryService>,
    pub bookfile_service: Arc<SqliteBookFileService>,
    pub user_database_provider: Arc<UserDatabaseProvider>,
    pub max_upload_size: usize,
    pub standard_request_timeout: Duration,
}

impl AppState {
    pub async fn build(config: &Config) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&config.root_directory)?;
        std::fs::create_dir_all(config.root_directory.join("users"))?;

        let crypto_params = Params::new(
            config.crypto.argon2_memory_cost,
            config.crypto.argon2_time_cost,
            config.crypto.argon2_parallelism,
            Some(config.crypto.argon2_output_length),
        )
        .context("invalid Argon2 configuration")?;
        let crypto_service = Arc::new(CryptoService::new(
            crypto_params,
            config.crypto.jwt_secret.as_bytes(),
            config.crypto.jwt_issuer.clone(),
            config.crypto.jwt_audience.clone(),
            config.crypto.jwt_access_ttl_secs,
            config.crypto.jwt_refresh_ttl_secs,
            config.crypto.jwt_validation_leeway_secs,
        ));
        let pdfium = load_server_pdfium(&dependencies::libs_dir(&config.root_directory))?;

        let identity_db = connect_identity(&config.root_directory.join("user.db")).await?;
        let user_repository = SqliteUserRepository::new(identity_db.clone());
        let session_repository = SqliteSessionRepository::new(identity_db.clone());
        let user_query_service = Arc::new(UserQueryService::new(identity_db.clone()));

        let user_database_provider = Arc::new(UserDatabaseProvider::new(config));
        for user in user_query_service
            .get_users(GetUsersQuery { ids: Vec::new() })
            .await?
        {
            user_database_provider.append(&user.id).await?;
        }

        let mem_gb = physical_memory_gb();
        let metadata_cache = moka::future::Cache::builder()
            .max_capacity(mem_gb.saturating_mul(8))
            .time_to_idle(Duration::from_secs(
                mem_gb.saturating_mul(16).saturating_mul(60),
            ))
            .build();
        let book_file_storage = LocalBookFileStorage::new(
            config.root_directory.join("books"),
            "book",
            Some(pdfium),
            metadata_cache,
        )?
        .scan_async()
        .await?;

        let base_timeout = Duration::from_secs(config.server.upload_base_timeout_secs);
        let timeout_policy = UploadTimeoutPolicy {
            base_timeout,
            min_bytes_per_sec: config.server.upload_min_bytes_per_sec,
            min_timeout: base_timeout,
            ..UploadTimeoutPolicy::default()
        };

        Ok(Self {
            user_command_service: Arc::new(UserCommandService::new(
                user_repository.clone(),
                Arc::clone(&user_database_provider),
                Arc::clone(&crypto_service),
            )),
            user_query_service,
            auth_command_service: Arc::new(AuthenticationCommandService::new(
                user_repository,
                session_repository,
                Arc::clone(&crypto_service),
            )),
            auth_query_service: Arc::new(AuthenticationQueryService::new(
                identity_db,
                crypto_service,
            )),
            bookfile_service: Arc::new(BookFileService::with_timeout_policy(
                book_file_storage,
                timeout_policy,
            )),
            user_database_provider,
            max_upload_size: config.server.max_upload_size,
            standard_request_timeout: DEFAULT_STANDARD_REQUEST_TIMEOUT,
        })
    }
}

pub struct UserDatabaseProvider {
    root_directory: PathBuf,
    map: DashMap<String, Db>,
}

impl UserDatabaseProvider {
    pub fn new(config: &Config) -> Self {
        Self {
            root_directory: config.root_directory.clone(),
            map: DashMap::new(),
        }
    }

    pub fn route_db(&self, user_id: &str) -> Result<Db, IdentityApplicationError> {
        if let Some(entry) = self.map.get(user_id) {
            Ok(entry.value().clone())
        } else {
            Err(IdentityApplicationError::Authentication(
                AuthenticationApplicationError::NotFound,
            ))
        }
    }

    pub fn route_library(
        &self,
        user_id: &str,
        book_files: Arc<SqliteBookFileService>,
    ) -> Result<SqliteLibraryContext, IdentityApplicationError> {
        let db = self.route_db(user_id)?;
        Ok(LibraryContext::new(
            db.clone(),
            SqliteBookRepository::new(db.clone()),
            SqliteTagRepository::new(db),
            book_files,
        ))
    }

    pub async fn append(&self, user_id: &str) -> anyhow::Result<()> {
        let base_path = self.root_directory.join("users").join(user_id);
        std::fs::create_dir_all(&base_path)?;
        let pool = connect_library(&base_path.join("library.db")).await?;
        self.map.insert(user_id.to_owned(), pool);
        Ok(())
    }

    pub async fn remove(&self, user_id: &str) -> anyhow::Result<()> {
        if let Some((_, pool)) = self.map.remove(user_id) {
            drop(pool);
            std::fs::remove_dir_all(self.root_directory.join("users").join(user_id))?;
            Ok(())
        } else {
            anyhow::bail!("user library database pool not found for {user_id}")
        }
    }

    pub fn clear(&self, user_id: &str) -> anyhow::Result<()> {
        let path = self.root_directory.join("users").join(user_id);
        if path.exists() {
            std::fs::remove_dir_all(path)?;
        }
        Ok(())
    }
}

impl UserLibraryProvisioner for UserDatabaseProvider {
    async fn provision_library(&self, user_id: &str) -> anyhow::Result<()> {
        self.append(user_id).await
    }

    async fn remove_library(&self, user_id: &str) -> anyhow::Result<()> {
        self.remove(user_id).await
    }

    fn cleanup_failed_provision(&self, user_id: &str) -> anyhow::Result<()> {
        self.clear(user_id)
    }
}

fn physical_memory_gb() -> u64 {
    const BYTES_PER_GIB: u64 = 1024 * 1024 * 1024;
    (detect_total_physical_memory_bytes().unwrap_or(0) / BYTES_PER_GIB).max(1)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_meminfo_total_bytes(contents: &str) -> Option<u64> {
    for line in contents.lines() {
        let Some(rest) = line.strip_prefix("MemTotal:") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let value: u64 = parts.next()?.parse().ok()?;
        let multiplier = match parts.next() {
            None | Some("kB") | Some("KB") => 1024,
            Some("B") => 1,
            Some("MB") | Some("mB") => 1024 * 1024,
            Some("GB") | Some("gB") => 1024 * 1024 * 1024,
            Some(_) => return None,
        };
        return value.checked_mul(multiplier);
    }
    None
}

#[cfg(target_os = "linux")]
fn detect_total_physical_memory_bytes() -> Option<u64> {
    let contents = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_proc_meminfo_total_bytes(&contents)
}

#[cfg(target_os = "windows")]
fn detect_total_physical_memory_bytes() -> Option<u64> {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    unsafe extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    (ok != 0 && status.ull_total_phys > 0).then_some(status.ull_total_phys)
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn detect_total_physical_memory_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo_parser_and_physical_memory_gb_minimum() {
        let sample = "\
MemTotal:       16311100 kB
MemFree:         4347324 kB
";
        assert_eq!(parse_proc_meminfo_total_bytes(sample), Some(16_311_100 * 1024));
        assert_eq!(parse_proc_meminfo_total_bytes("MemFree: 100 kB\n"), None);
        assert_eq!(parse_proc_meminfo_total_bytes("MemTotal: invalid kB\n"), None);
        assert_eq!(parse_proc_meminfo_total_bytes("MemTotal: 100 TiB\n"), None);
        assert!(physical_memory_gb() >= 1);
    }
}
