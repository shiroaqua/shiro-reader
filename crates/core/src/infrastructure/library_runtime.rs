use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, bail};
use pdfium_render::prelude::Pdfium;
use crate::{
    application::library::{
        book::{
            file::service::BookFileService,
            service::{BookCommandService, BookQueryService},
        },
        context::LibraryContext,
        group::service::{GroupCommandService, GroupQueryService},
        ports::{InvalidationSink, NoopInvalidationSink},
        tag::service::{TagCommandService, TagQueryService},
    },
    infrastructure::{
        db::pool::connect_library,
        repositories::{
            book_repository::SqliteBookRepository, group_repository::SqliteGroupRepository,
            tag_repository::SqliteTagRepository,
        },
        storage::book_file_storage::LocalBookFileStorage,
    },
};

pub type SqliteBookCommandService<'a, S = NoopInvalidationSink> =
    BookCommandService<'a, SqliteBookRepository, LocalBookFileStorage, S>;
pub type SqliteBookQueryService<S = NoopInvalidationSink> =
    BookQueryService<LocalBookFileStorage, S>;
pub type SqliteGroupCommandService<'a, S = NoopInvalidationSink> =
    GroupCommandService<'a, SqliteGroupRepository, S>;
pub type SqliteGroupQueryService = GroupQueryService;
pub type SqliteTagCommandService<'a, S = NoopInvalidationSink> =
    TagCommandService<'a, SqliteTagRepository, S>;
pub type SqliteTagQueryService = TagQueryService;
pub type SqliteBookFileService<S = NoopInvalidationSink> =
    BookFileService<LocalBookFileStorage, S>;
pub type SqliteLibraryContext<S = NoopInvalidationSink> = LibraryContext<
    SqliteBookRepository,
    SqliteGroupRepository,
    SqliteTagRepository,
    LocalBookFileStorage,
    S,
>;

/// Standalone local-mode library runtime.
///
/// Opens a single SQLite library database (`<root>/library.db`) and book file storage
/// (`<root>/books/`) without creating any identity database, user tables, sessions,
/// or HTTP server.
pub struct LocalLibrary<S = NoopInvalidationSink> {
    root_dir: PathBuf,
    db_path: PathBuf,
    context: SqliteLibraryContext<S>,
}

impl LocalLibrary<NoopInvalidationSink> {
    /// Opens or initializes a local library rooted at `root_dir` with no invalidation sink.
    ///
    /// Fails explicitly if `root_dir` is a regular file, is read-only/unwritable,
    /// or contains a corrupted `library.db` so callers never silently mask a broken library.
    pub async fn open(
        root_dir: impl Into<PathBuf>,
        pdfium: Option<Arc<Mutex<Pdfium>>>,
    ) -> anyhow::Result<Self> {
        Self::open_with_invalidation_sink(root_dir, pdfium, NoopInvalidationSink).await
    }
}

impl<S: InvalidationSink + Clone> LocalLibrary<S> {
    /// Opens or initializes a local library rooted at `root_dir` wired to `invalidation_sink`.
    pub async fn open_with_invalidation_sink(
        root_dir: impl Into<PathBuf>,
        pdfium: Option<Arc<Mutex<Pdfium>>>,
        invalidation_sink: S,
    ) -> anyhow::Result<Self> {
        let root_dir = root_dir.into();
        validate_and_prepare_root(&root_dir)?;

        let db_path = root_dir.join("library.db");
        let db = connect_library(&db_path).await?;

        let mem_gb = physical_memory_gb();
        let (entries_per_gb, minutes_per_gb) = if cfg!(target_os = "android") {
            (1, 1)
        } else {
            (2, 4)
        };
        let metadata_cache = moka::future::Cache::builder()
            .max_capacity(mem_gb.saturating_mul(entries_per_gb))
            .time_to_idle(Duration::from_secs(
                mem_gb.saturating_mul(minutes_per_gb).saturating_mul(60),
            ))
            .build();
        let storage = LocalBookFileStorage::new(
            root_dir.join("books"),
            "book",
            pdfium,
            metadata_cache,
        )
            .with_context(|| {
                format!(
                    "failed to initialize book file storage under {}",
                    root_dir.display()
                )
            })?
            .scan_async()
            .await
            .with_context(|| format!("failed to scan book files under {}", root_dir.display()))?;

        let book_files = Arc::new(BookFileService::with_invalidation_sink(
            storage,
            invalidation_sink.clone(),
        ));
        let context = LibraryContext::with_invalidation_sink(
            db.clone(),
            SqliteBookRepository::new(db.clone()),
            SqliteGroupRepository::new(db.clone()),
            SqliteTagRepository::new(db),
            book_files,
            invalidation_sink,
        );

        Ok(Self {
            root_dir,
            db_path,
            context,
        })
    }
}

impl<S> LocalLibrary<S> {
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn context(&self) -> &SqliteLibraryContext<S> {
        &self.context
    }
}

impl<S: InvalidationSink> LocalLibrary<S> {
    pub fn book_command_service(&self) -> SqliteBookCommandService<'_, S> {
        self.context.book_command_service()
    }

    pub fn book_query_service(&self) -> SqliteBookQueryService<S> {
        self.context.book_query_service()
    }

    pub fn group_command_service(&self) -> SqliteGroupCommandService<'_, S> {
        self.context.group_command_service()
    }

    pub fn group_query_service(&self) -> SqliteGroupQueryService {
        self.context.group_query_service()
    }

    pub fn tag_command_service(&self) -> SqliteTagCommandService<'_, S> {
        self.context.tag_command_service()
    }

    pub fn tag_query_service(&self) -> SqliteTagQueryService {
        self.context.tag_query_service()
    }

    pub fn book_file_service(&self) -> &Arc<SqliteBookFileService<S>> {
        self.context.book_file_service()
    }
}

fn validate_and_prepare_root(root_dir: &Path) -> anyhow::Result<()> {
    if root_dir.as_os_str().is_empty() {
        bail!("library root directory path cannot be empty");
    }

    if root_dir.exists() {
        if !root_dir.is_dir() {
            bail!(
                "library root path exists but is not a directory: {}",
                root_dir.display()
            );
        }
    } else {
        fs::create_dir_all(root_dir).with_context(|| {
            format!(
                "failed to create library root directory {}",
                root_dir.display()
            )
        })?;
    }

    // Verify write permission up front before opening SQLite or mutating directory contents.
    let _write_probe = tempfile::NamedTempFile::new_in(root_dir).with_context(|| {
        format!(
            "library root directory is not writable: {}",
            root_dir.display()
        )
    })?;

    Ok(())
}

fn physical_memory_gb() -> u64 {
    const BYTES_PER_GIB: u64 = 1024 * 1024 * 1024;
    (detect_total_physical_memory_bytes().unwrap_or(0) / BYTES_PER_GIB).max(1)
}

#[cfg_attr(
    not(any(target_os = "linux", target_os = "android")),
    allow(dead_code)
)]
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

#[cfg(any(target_os = "linux", target_os = "android"))]
fn detect_total_physical_memory_bytes() -> Option<u64> {
    let contents = fs::read_to_string("/proc/meminfo").ok()?;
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

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "windows")))]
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
