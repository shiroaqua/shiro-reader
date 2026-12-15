//! Subprocess-isolated PDFium sandbox worker (`§1.5.4`, `Rule G-3(4)`,
//! `workspace_contracts.md §1.2, §4.8`).
//!
//! The main `shiro-server` process never loads or invokes `libpdfium`. All PDF parsing, metadata
//! validation, and cover rendering execute exclusively inside the self-spawned
//! `shiro-server pdfium-worker` child process, which dynamically binds `libpdfium` before
//! locking down OS filesystem access and then processes per-task read-only container file
//! descriptors (`SCM_RIGHTS` on Linux / `DuplicateHandle` on Windows) through
//! [`ContainerPayloadReader::from_file`] via `FPDF_LoadCustomDocument` over `[42..42+size)`.

use std::{
    ffi::{c_char, c_int, c_uchar, c_ulong, c_void},
    fs::File,
    path::PathBuf,
    sync::OnceLock,
};

use serde::{Deserialize, Serialize};
use shiro_book_container::ContainerPayloadReader;
use shiro_domain::{BookType, PageCount};

use crate::{ServerError, cas::pdfium_ipc};

/// CLI subcommand used by [`crate::cas::PdfiumSupervisor`] when spawning isolated worker children.
pub const PDFIUM_WORKER_SUBCOMMAND: &str = "pdfium-worker";

/// Task discriminator dispatched over the parent/worker IPC channel (`§1.5.4`,
/// `workspace_contracts.md §4.8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PdfSandboxTaskKind {
    ValidateAndExtractMetadata,
    RenderCover { max_width: u32, max_height: u32 },
}

/// Request frame sent by the supervisor alongside a per-task read-only container file descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfSandboxIpcRequest {
    pub task_id: u64,
    pub kind: PdfSandboxTaskKind,
}

/// Response frame returned by the sandboxed `pdfium-worker` child process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PdfSandboxIpcResponse {
    Validated {
        task_id: u64,
        page_count: PageCount,
    },
    CoverRendered {
        task_id: u64,
        cover_bytes: Vec<u8>,
        mime_type: String,
    },
    CorruptBook {
        task_id: u64,
        detail: String,
    },
    PolicyRejected {
        task_id: u64,
        detail: String,
    },
}

const MAX_COVER_DIMENSION: u32 = 4096;
const MAX_DEFLATE_STORED_BLOCK: usize = 65_535;
const FPDF_ANNOT: c_int = 0x01;

fn sandbox_err(detail: impl Into<String>) -> ServerError {
    ServerError::SandboxFailure { detail: detail.into() }
}

mod pdfium_dyn {
    use super::*;

    #[repr(C)]
    pub(super) struct FpdfFileAccess {
        pub(super) m_file_len: c_ulong,
        pub(super) m_get_block: Option<
            unsafe extern "C" fn(
                param: *mut c_void,
                position: c_ulong,
                p_buf: *mut c_uchar,
                size: c_ulong,
            ) -> c_int,
        >,
        pub(super) m_param: *mut c_void,
    }

    pub(super) type FpdfDocument = *mut c_void;
    pub(super) type FpdfPage = *mut c_void;
    pub(super) type FpdfBitmap = *mut c_void;

    pub(super) struct PdfiumApi {
        _lib_handle: usize,
        pub(super) load_custom_document:
            unsafe extern "C" fn(*mut FpdfFileAccess, *const c_char) -> FpdfDocument,
        pub(super) close_document: unsafe extern "C" fn(FpdfDocument),
        pub(super) get_page_count: unsafe extern "C" fn(FpdfDocument) -> c_int,
        pub(super) load_page: unsafe extern "C" fn(FpdfDocument, c_int) -> FpdfPage,
        pub(super) close_page: unsafe extern "C" fn(FpdfPage),
        pub(super) get_page_width_f: unsafe extern "C" fn(FpdfPage) -> f32,
        pub(super) get_page_height_f: unsafe extern "C" fn(FpdfPage) -> f32,
        pub(super) bitmap_create: unsafe extern "C" fn(c_int, c_int, c_int) -> FpdfBitmap,
        pub(super) bitmap_fill_rect:
            unsafe extern "C" fn(FpdfBitmap, c_int, c_int, c_int, c_int, c_ulong) -> c_int,
        pub(super) render_page_bitmap:
            unsafe extern "C" fn(FpdfBitmap, FpdfPage, c_int, c_int, c_int, c_int, c_int, c_int),
        pub(super) bitmap_get_buffer: unsafe extern "C" fn(FpdfBitmap) -> *mut c_void,
        pub(super) bitmap_get_stride: unsafe extern "C" fn(FpdfBitmap) -> c_int,
        pub(super) bitmap_destroy: unsafe extern "C" fn(FpdfBitmap),
    }

    static PDFIUM_API: OnceLock<PdfiumApi> = OnceLock::new();

    #[cfg(unix)]
    mod platform_dl {
        use std::ffi::{CStr, CString, c_char, c_int, c_void};
        use std::os::unix::ffi::OsStrExt;
        use std::path::Path;

        const RTLD_NOW: c_int = 2;
        #[cfg(target_os = "macos")]
        const RTLD_LOCAL: c_int = 4;
        #[cfg(not(target_os = "macos"))]
        const RTLD_LOCAL: c_int = 0;

        unsafe extern "C" {
            fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
            fn dlclose(handle: *mut c_void) -> c_int;
            fn dlerror() -> *const c_char;
        }

        pub(super) fn last_dl_error() -> String {
            // SAFETY: `dlerror` returns null or a static thread-local NUL-terminated error string.
            let ptr = unsafe { dlerror() };
            if ptr.is_null() {
                "unknown dlopen/dlsym error".to_owned()
            } else {
                // SAFETY: Non-null `dlerror` pointer is a valid NUL-terminated C string.
                unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
            }
        }

        pub(super) fn open_library(path: &Path) -> Result<*mut c_void, String> {
            let c_path = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| format!("invalid NUL byte in library path: {}", path.display()))?;
            // SAFETY: `c_path` is a valid NUL-terminated path passed to `dlopen(RTLD_NOW | RTLD_LOCAL)`.
            let handle = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
            if handle.is_null() {
                Err(last_dl_error())
            } else {
                Ok(handle)
            }
        }

        pub(super) fn resolve_symbol(handle: *mut c_void, name: &str) -> Result<*mut c_void, String> {
            let c_name = CString::new(name).map_err(|_| format!("invalid symbol name: {name}"))?;
            // SAFETY: `handle` is an open `dlopen` handle and `c_name` is a valid C string.
            let sym = unsafe { dlsym(handle, c_name.as_ptr()) };
            if sym.is_null() {
                Err(format!("missing symbol {name}: {}", last_dl_error()))
            } else {
                Ok(sym)
            }
        }

        pub(super) fn close_library(handle: *mut c_void) {
            if !handle.is_null() {
                // SAFETY: `handle` was returned by `dlopen`.
                let _rc = unsafe { dlclose(handle) };
            }
        }
    }

    #[cfg(windows)]
    mod platform_dl {
        use std::ffi::{CString, c_char, c_void};
        use std::os::windows::ffi::OsStrExt;
        use std::path::Path;

        unsafe extern "system" {
            fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
            fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
            fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
        }

        pub(super) fn open_library(path: &Path) -> Result<*mut c_void, String> {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
            // SAFETY: `wide` is a NUL-terminated UTF-16 path passed to `LoadLibraryW`.
            let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
            if handle.is_null() {
                Err(std::io::Error::last_os_error().to_string())
            } else {
                Ok(handle)
            }
        }

        pub(super) fn resolve_symbol(handle: *mut c_void, name: &str) -> Result<*mut c_void, String> {
            let c_name = CString::new(name).map_err(|_| format!("invalid symbol name: {name}"))?;
            // SAFETY: `handle` is a loaded HMODULE and `c_name` is a valid NUL-terminated ASCII name.
            let sym = unsafe { GetProcAddress(handle, c_name.as_ptr()) };
            if sym.is_null() {
                Err(format!("missing symbol {name}: {}", std::io::Error::last_os_error()))
            } else {
                Ok(sym)
            }
        }

        pub(super) fn close_library(handle: *mut c_void) {
            if !handle.is_null() {
                // SAFETY: `handle` was returned by `LoadLibraryW`.
                let _rc = unsafe { FreeLibrary(handle) };
            }
        }
    }

    #[cfg(target_os = "windows")]
    const PDFIUM_LIB_NAME: &str = "pdfium.dll";
    #[cfg(target_os = "macos")]
    const PDFIUM_LIB_NAME: &str = "libpdfium.dylib";
    #[cfg(all(unix, not(target_os = "macos")))]
    const PDFIUM_LIB_NAME: &str = "libpdfium.so";

    #[cfg(any(debug_assertions, test))]
    fn dev_staging_subdir() -> &'static str {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        { "linux-x64" }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        { "linux-arm64" }
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        { "windows-x64" }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        { "macos-arm64" }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        { "macos-x64" }
        #[cfg(not(any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
        )))]
        { "linux-x64" }
    }

    fn candidate_library_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Some(explicit) = std::env::var_os("SHIRO_PDFIUM_PATH") && !explicit.is_empty() {
            paths.push(PathBuf::from(explicit));
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            paths.push(exe_dir.join("native").join(PDFIUM_LIB_NAME));
            if let Some(parent_dir) = exe_dir.parent() {
                paths.push(parent_dir.join("native").join(PDFIUM_LIB_NAME));
            }
        }
        #[cfg(any(debug_assertions, test))]
        {
            let staging = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("client")
                .join("src-tauri")
                .join("staging")
                .join(dev_staging_subdir())
                .join("native")
                .join(PDFIUM_LIB_NAME);
            paths.push(staging);
        }
        paths.push(PathBuf::from(PDFIUM_LIB_NAME));
        paths
    }

    fn bind_api(handle: *mut c_void) -> Result<PdfiumApi, String> {
        macro_rules! load_sym {
            ($name:literal, $ty:ty) => {{
                let ptr = platform_dl::resolve_symbol(handle, $name)?;
                // SAFETY: Symbol name and C ABI function signature match `fpdfview.h` verbatim.
                unsafe { std::mem::transmute::<*mut c_void, $ty>(ptr) }
            }};
        }
        let init_library: unsafe extern "C" fn() = load_sym!("FPDF_InitLibrary", unsafe extern "C" fn());
        let api = PdfiumApi {
            _lib_handle: handle as usize,
            load_custom_document: load_sym!(
                "FPDF_LoadCustomDocument",
                unsafe extern "C" fn(*mut FpdfFileAccess, *const c_char) -> FpdfDocument
            ),
            close_document: load_sym!("FPDF_CloseDocument", unsafe extern "C" fn(FpdfDocument)),
            get_page_count: load_sym!(
                "FPDF_GetPageCount",
                unsafe extern "C" fn(FpdfDocument) -> c_int
            ),
            load_page: load_sym!(
                "FPDF_LoadPage",
                unsafe extern "C" fn(FpdfDocument, c_int) -> FpdfPage
            ),
            close_page: load_sym!("FPDF_ClosePage", unsafe extern "C" fn(FpdfPage)),
            get_page_width_f: load_sym!(
                "FPDF_GetPageWidthF",
                unsafe extern "C" fn(FpdfPage) -> f32
            ),
            get_page_height_f: load_sym!(
                "FPDF_GetPageHeightF",
                unsafe extern "C" fn(FpdfPage) -> f32
            ),
            bitmap_create: load_sym!(
                "FPDFBitmap_Create",
                unsafe extern "C" fn(c_int, c_int, c_int) -> FpdfBitmap
            ),
            bitmap_fill_rect: load_sym!(
                "FPDFBitmap_FillRect",
                unsafe extern "C" fn(FpdfBitmap, c_int, c_int, c_int, c_int, c_ulong) -> c_int
            ),
            render_page_bitmap: load_sym!(
                "FPDF_RenderPageBitmap",
                unsafe extern "C" fn(FpdfBitmap, FpdfPage, c_int, c_int, c_int, c_int, c_int, c_int)
            ),
            bitmap_get_buffer: load_sym!(
                "FPDFBitmap_GetBuffer",
                unsafe extern "C" fn(FpdfBitmap) -> *mut c_void
            ),
            bitmap_get_stride: load_sym!(
                "FPDFBitmap_GetStride",
                unsafe extern "C" fn(FpdfBitmap) -> c_int
            ),
            bitmap_destroy: load_sym!("FPDFBitmap_Destroy", unsafe extern "C" fn(FpdfBitmap)),
        };
        // SAFETY: `FPDF_InitLibrary` is called once after binding the dynamic library inside the worker child.
        unsafe { init_library() };
        Ok(api)
    }

    pub(super) fn ensure_loaded() -> Result<&'static PdfiumApi, ServerError> {
        if let Some(api) = PDFIUM_API.get() {
            return Ok(api);
        }
        let mut errors = Vec::new();
        for path in candidate_library_paths() {
            match platform_dl::open_library(&path) {
                Ok(handle) => match bind_api(handle) {
                    Ok(api) => {
                        if PDFIUM_API.set(api).is_err() {
                            tracing::debug!("pdfium dynamic API already initialized");
                        }
                        if let Some(bound) = PDFIUM_API.get() {
                            return Ok(bound);
                        }
                    }
                    Err(err) => {
                        platform_dl::close_library(handle);
                        errors.push(format!("{}: {err}", path.display()));
                    }
                },
                Err(err) => errors.push(format!("{}: {err}", path.display())),
            }
        }
        Err(sandbox_err(format!(
            "failed to dynamically load {PDFIUM_LIB_NAME} inside pdfium-worker: {}",
            errors.join(" | ")
        )))
    }

    pub(super) fn get_loaded() -> Result<&'static PdfiumApi, ServerError> {
        PDFIUM_API
            .get()
            .ok_or_else(|| sandbox_err("libpdfium was not bound before sandbox isolation"))
    }
}

#[cfg(target_os = "linux")]
mod linux_sandbox {
    use std::{ffi::{c_int, c_long, c_ulong}, io};
    use super::sandbox_err;
    use crate::ServerError;

    const RLIMIT_CORE: c_int = 4;
    const PR_SET_NO_NEW_PRIVS: c_int = 38;
    const SECCOMP_SET_MODE_FILTER: c_ulong = 1;
    const RET_KILL: u32 = 0x8000_0000;
    const RET_EACCES: u32 = 0x0005_0000 | 13;
    const RET_ALLOW: u32 = 0x7FFF_0000;
    const LD_W_ABS: u16 = 0x20;
    const JEQ_K: u16 = 0x15;
    const RET_K: u16 = 0x06;
    #[repr(C)] struct Rlimit { rlim_cur: c_ulong, rlim_max: c_ulong }
    #[repr(C)] #[derive(Clone, Copy)] struct SockFilter { code: u16, jt: u8, jf: u8, k: u32 }
    #[repr(C)] struct SockFprog { len: u16, filter: *const SockFilter }
    const fn bpf(code: u16, jt: u8, jf: u8, k: u32) -> SockFilter { SockFilter { code, jt, jf, k } }

    #[cfg(target_arch = "x86_64")]
    const FILTER_SPEC: (c_long, &[SockFilter]) = {
        const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
        (317, &[ // SYS_seccomp=317; block open(2), creat(85), openat(257), openat2(437)
            bpf(LD_W_ABS, 0, 0, 4), bpf(JEQ_K, 1, 0, AUDIT_ARCH_X86_64), bpf(RET_K, 0, 0, RET_KILL),
            bpf(LD_W_ABS, 0, 0, 0),
            bpf(JEQ_K, 4, 0, 2), bpf(JEQ_K, 3, 0, 85), bpf(JEQ_K, 2, 0, 257), bpf(JEQ_K, 1, 0, 437),
            bpf(RET_K, 0, 0, RET_ALLOW), bpf(RET_K, 0, 0, RET_EACCES),
        ])
    };
    #[cfg(target_arch = "aarch64")]
    const FILTER_SPEC: (c_long, &[SockFilter]) = {
        const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;
        (277, &[ // SYS_seccomp=277; block openat(56), openat2(437)
            bpf(LD_W_ABS, 0, 0, 4), bpf(JEQ_K, 1, 0, AUDIT_ARCH_AARCH64), bpf(RET_K, 0, 0, RET_KILL),
            bpf(LD_W_ABS, 0, 0, 0),
            bpf(JEQ_K, 2, 0, 56), bpf(JEQ_K, 1, 0, 437),
            bpf(RET_K, 0, 0, RET_ALLOW), bpf(RET_K, 0, 0, RET_EACCES),
        ])
    };
    unsafe extern "C" {
        fn setrlimit(resource: c_int, rlim: *const Rlimit) -> c_int;
        fn prctl(option: c_int, ...) -> c_int;
        fn syscall(number: c_long, ...) -> c_long;
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub(super) fn install() -> Result<(), ServerError> {
        let zero_core = Rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: `zero_core` is an initialized `Rlimit` passed to `setrlimit(RLIMIT_CORE)`.
        if unsafe { setrlimit(RLIMIT_CORE, &raw const zero_core) } != 0 {
            return Err(sandbox_err(format!("setrlimit(RLIMIT_CORE=0) failed: {}", io::Error::last_os_error())));
        }
        let (one, zero): (c_ulong, c_ulong) = (1, 0);
        // SAFETY: `PR_SET_NO_NEW_PRIVS` takes four unsigned long arguments `(1, 0, 0, 0)`.
        if unsafe { prctl(PR_SET_NO_NEW_PRIVS, one, zero, zero, zero) } != 0 {
            return Err(sandbox_err(format!("prctl(PR_SET_NO_NEW_PRIVS) failed: {}", io::Error::last_os_error())));
        }
        let (sys_seccomp, filter) = FILTER_SPEC;
        let len = u16::try_from(filter.len()).map_err(|_| sandbox_err("seccomp filter len overflow"))?;
        let prog = SockFprog { len, filter: filter.as_ptr() };
        // SAFETY: `prog` references static `filter` storage for `SYS_seccomp(SECCOMP_SET_MODE_FILTER)`.
        if unsafe { syscall(sys_seccomp, SECCOMP_SET_MODE_FILTER, zero, &raw const prog) } != 0 {
            return Err(sandbox_err(format!("seccomp(SECCOMP_SET_MODE_FILTER) failed: {}", io::Error::last_os_error())));
        }
        Ok(())
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub(super) fn install() -> Result<(), ServerError> {
        Err(sandbox_err("unsupported Linux arch for seccomp-bpf"))
    }
}

/// Ensures `libpdfium` is bound in the worker child and installs Linux `RLIMIT_CORE = 0` +
/// dual-arch `seccomp-bpf` blocking `open`/`creat`/`openat`/`openat2`.
#[cfg(target_os = "linux")]
fn apply_os_sandbox_isolation() -> Result<(), ServerError> {
    let _api = pdfium_dyn::ensure_loaded()?;
    linux_sandbox::install()
}

/// Ensures `libpdfium` is bound in the worker child and installs Win32 job-object UI/handle isolation.
#[cfg(target_os = "windows")]
fn apply_os_sandbox_isolation() -> Result<(), ServerError> {
    let _api = pdfium_dyn::ensure_loaded()?;
    #[repr(C)] struct JobUi { class: u32 }
    const _: () = assert!(size_of::<JobUi>() == 4);
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn SetErrorMode(mode: u32) -> u32;
        fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: u32, info: *const c_void, len: u32) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    // SAFETY: Win32 job-object and error-mode calls use valid stack values and process handle.
    unsafe {
        SetErrorMode(0x0001 | 0x0002 | 0x8000);
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(sandbox_err(format!("CreateJobObjectW failed: {}", std::io::Error::last_os_error())));
        }
        let ui = JobUi { class: 0x0000_00FF };
        let ok = SetInformationJobObject(job, 4, (&raw const ui).cast(), 4) != 0
            && AssignProcessToJobObject(job, GetCurrentProcess()) != 0;
        let err = (!ok).then(std::io::Error::last_os_error);
        if CloseHandle(job) == 0 && err.is_none() {
            return Err(sandbox_err(format!("CloseHandle failed: {}", std::io::Error::last_os_error())));
        }
        if let Some(e) = err {
            return Err(sandbox_err(format!("Windows job sandbox failed: {e}")));
        }
    }
    Ok(())
}

/// Fallback OS sandbox isolation hook for other non-Linux/non-Windows platforms.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn apply_os_sandbox_isolation() -> Result<(), ServerError> {
    let _api = pdfium_dyn::ensure_loaded()?;
    #[cfg(unix)] {
        #[repr(C)] struct Rlimit { rlim_cur: u64, rlim_max: u64 }
        unsafe extern "C" { fn setrlimit(resource: c_int, rlim: *const Rlimit) -> c_int; }
        let zero = Rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: `zero` is a valid initialized `Rlimit` passed to `setrlimit(RLIMIT_CORE)`.
        if unsafe { setrlimit(4, &raw const zero) } != 0 {
            return Err(sandbox_err(format!("setrlimit failed: {}", std::io::Error::last_os_error())));
        }
        Ok(())
    }
    #[cfg(not(unix))] Err(sandbox_err("OS sandbox isolation unsupported on this target"))
}

#[cfg(any(target_os = "windows", target_pointer_width = "32"))]
const fn c_ulong_to_u64(value: c_ulong) -> u64 {
    value as u64
}

#[cfg(all(not(target_os = "windows"), target_pointer_width = "64"))]
const fn c_ulong_to_u64(value: c_ulong) -> u64 {
    value
}

unsafe extern "C" fn container_get_block(
    param: *mut c_void,
    position: c_ulong,
    p_buf: *mut c_uchar,
    size: c_ulong,
) -> c_int {
    if param.is_null() || p_buf.is_null() || size == 0 {
        return 0;
    }
    let Ok(len) = usize::try_from(size) else {
        return 0;
    };
    let offset = c_ulong_to_u64(position);
    // SAFETY: `param` points to the heap-boxed `ContainerPayloadReader<File>` kept alive by
    // `PdfDocumentGuard` strictly past `FPDF_CloseDocument`, and `p_buf` is a valid PDFium buffer of `len` bytes.
    let reader = unsafe { &mut *param.cast::<ContainerPayloadReader<File>>() };
    let buf = unsafe { std::slice::from_raw_parts_mut(p_buf, len) };
    if reader.read_exact_at(offset, buf).is_ok() { 1 } else { 0 }
}

struct PdfDocumentGuard {
    api: &'static pdfium_dyn::PdfiumApi,
    doc: pdfium_dyn::FpdfDocument,
    _file_access: Box<pdfium_dyn::FpdfFileAccess>,
    _reader: Box<ContainerPayloadReader<File>>,
}

impl Drop for PdfDocumentGuard {
    fn drop(&mut self) {
        if !self.doc.is_null() {
            // SAFETY: `self.doc` is closed before `_file_access` and `_reader` are dropped.
            unsafe { (self.api.close_document)(self.doc) };
        }
    }
}

struct PdfPageGuard {
    api: &'static pdfium_dyn::PdfiumApi,
    page: pdfium_dyn::FpdfPage,
}

impl Drop for PdfPageGuard {
    fn drop(&mut self) {
        if !self.page.is_null() {
            // SAFETY: `self.page` was returned by `FPDF_LoadPage` and is still open.
            unsafe { (self.api.close_page)(self.page) };
        }
    }
}

struct PdfBitmapGuard {
    api: &'static pdfium_dyn::PdfiumApi,
    bitmap: pdfium_dyn::FpdfBitmap,
}

impl Drop for PdfBitmapGuard {
    fn drop(&mut self) {
        if !self.bitmap.is_null() {
            // SAFETY: `self.bitmap` was returned by `FPDFBitmap_Create` and is still open.
            unsafe { (self.api.bitmap_destroy)(self.bitmap) };
        }
    }
}

fn load_pdf_document(
    api: &'static pdfium_dyn::PdfiumApi,
    reader: ContainerPayloadReader<File>,
) -> Result<Option<PdfDocumentGuard>, ServerError> {
    let payload_size = reader.payload_size().as_u64();
    let file_len = c_ulong::try_from(payload_size)
        .map_err(|_| sandbox_err(format!("PDF payload length {payload_size} exceeds FPDF_FILEACCESS limit")))?;
    let mut boxed_reader = Box::new(reader);
    let param_ptr = std::ptr::from_mut(boxed_reader.as_mut()).cast::<c_void>();
    let mut boxed_access = Box::new(pdfium_dyn::FpdfFileAccess {
        m_file_len: file_len,
        m_get_block: Some(container_get_block),
        m_param: param_ptr,
    });
    let access_ptr = std::ptr::from_mut(boxed_access.as_mut());
    // SAFETY: `access_ptr` and `param_ptr` stay pinned on the heap inside `PdfDocumentGuard` past `FPDF_CloseDocument`.
    let doc = unsafe { (api.load_custom_document)(access_ptr, std::ptr::null()) };
    if doc.is_null() {
        return Ok(None);
    }
    Ok(Some(PdfDocumentGuard {
        api,
        doc,
        _file_access: boxed_access,
        _reader: boxed_reader,
    }))
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) -> Result<(), ServerError> {
    let len = u32::try_from(data.len()).map_err(|_| sandbox_err("PNG chunk length overflow"))?;
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in kind.iter().chain(data.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    for part in [
        len.to_be_bytes().as_slice(),
        kind.as_slice(),
        data,
        (!crc).to_be_bytes().as_slice(),
    ] {
        out.extend_from_slice(part);
    }
    Ok(())
}

/// Pure-Rust PNG encoder using multi-block stored DEFLATE chunks (`<= 65,535` B each),
/// cumulative Adler-32, and IEEE CRC-32 (supports arbitrary dimensions with zero extra crates).
fn encode_rgb_scanlines_png(width: u32, height: u32, raw_scanlines: &[u8]) -> Result<Vec<u8>, ServerError> {
    let (mut s1, mut s2) = (1_u32, 0_u32);
    for &b in raw_scanlines {
        s1 = (s1 + u32::from(b)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    let block_count = raw_scanlines.len().div_ceil(MAX_DEFLATE_STORED_BLOCK).max(1);
    let mut zlib = Vec::with_capacity(raw_scanlines.len().saturating_add(block_count.saturating_mul(5)).saturating_add(6));
    zlib.extend_from_slice(&[0x78, 0x01]);
    if raw_scanlines.is_empty() {
        zlib.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        let chunks = raw_scanlines.chunks(MAX_DEFLATE_STORED_BLOCK);
        let total = chunks.len();
        for (idx, block) in chunks.enumerate() {
            let is_last = idx.saturating_add(1) == total;
            let block_len = u16::try_from(block.len())
                .map_err(|_| sandbox_err("PNG DEFLATE block length overflow"))?;
            zlib.push(if is_last { 0x01 } else { 0x00 });
            zlib.extend_from_slice(&block_len.to_le_bytes());
            zlib.extend_from_slice(&(!block_len).to_le_bytes());
            zlib.extend_from_slice(block);
        }
    }
    zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

    let ([w0, w1, w2, w3], [h0, h1, h2, h3]) = (width.to_be_bytes(), height.to_be_bytes());
    let mut png = Vec::with_capacity(zlib.len().saturating_add(64));
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    push_png_chunk(&mut png, b"IHDR", &[w0, w1, w2, w3, h0, h1, h2, h3, 8, 2, 0, 0, 0])?;
    push_png_chunk(&mut png, b"IDAT", &zlib)?;
    push_png_chunk(&mut png, b"IEND", &[])?;
    Ok(png)
}

fn compute_target_cover_dimensions(page_w: f32, page_h: f32, max_w: u32, max_h: u32) -> Option<(u32, u32)> {
    if !page_w.is_finite() || !page_h.is_finite() || page_w <= 0.0 || page_h <= 0.0 {
        return None;
    }
    let clamped_max_w = max_w.min(MAX_COVER_DIMENSION);
    let clamped_max_h = max_h.min(MAX_COVER_DIMENSION);
    if clamped_max_w == 0 || clamped_max_h == 0 {
        return None;
    }
    let (pw, ph) = (f64::from(page_w), f64::from(page_h));
    let scale = (f64::from(clamped_max_w) / pw).min(f64::from(clamped_max_h) / ph);
    let scaled_w = (pw * scale).round().clamp(1.0, f64::from(clamped_max_w));
    let scaled_h = (ph * scale).round().clamp(1.0, f64::from(clamped_max_h));
    // `scaled_w` and `scaled_h` are finite values strictly within `1.0..=MAX_COVER_DIMENSION`.
    let (w, h) = (scaled_w as u32, scaled_h as u32);
    Some((w.clamp(1, clamped_max_w), h.clamp(1, clamped_max_h)))
}

fn render_first_page_cover_png(
    doc_guard: &PdfDocumentGuard,
    max_width: u32,
    max_height: u32,
) -> Result<Option<Vec<u8>>, ServerError> {
    let api = doc_guard.api;
    // SAFETY: `doc_guard.doc` is a valid open `FPDF_DOCUMENT`.
    let page = unsafe { (api.load_page)(doc_guard.doc, 0) };
    if page.is_null() {
        return Ok(None);
    }
    let page_guard = PdfPageGuard { api, page };

    // SAFETY: `page_guard.page` is a valid open `FPDF_PAGE`.
    let (page_w, page_h) = unsafe {
        ((api.get_page_width_f)(page_guard.page), (api.get_page_height_f)(page_guard.page))
    };
    let Some((target_w, target_h)) =
        compute_target_cover_dimensions(page_w, page_h, max_width, max_height)
    else {
        return Ok(None);
    };
    let (Ok(w_i32), Ok(h_i32)) = (c_int::try_from(target_w), c_int::try_from(target_h)) else {
        return Err(sandbox_err("cover dimension overflowed c_int"));
    };

    // SAFETY: `w_i32` and `h_i32` are positive bounds `<= MAX_COVER_DIMENSION`.
    let bitmap = unsafe { (api.bitmap_create)(w_i32, h_i32, 0) };
    if bitmap.is_null() {
        return Err(sandbox_err("FPDFBitmap_Create returned null"));
    }
    let bitmap_guard = PdfBitmapGuard { api, bitmap };

    // SAFETY: `bitmap_guard.bitmap` and `page_guard.page` are valid open PDFium objects.
    unsafe {
        let _filled = (api.bitmap_fill_rect)(bitmap_guard.bitmap, 0, 0, w_i32, h_i32, 0xFFFF_FFFF);
        (api.render_page_bitmap)(bitmap_guard.bitmap, page_guard.page, 0, 0, w_i32, h_i32, 0, FPDF_ANNOT);
    }

    // SAFETY: `bitmap_guard.bitmap` is valid and rendered with 4 bytes/pixel (BGRx).
    let (buf_ptr, raw_stride) = unsafe {
        ((api.bitmap_get_buffer)(bitmap_guard.bitmap), (api.bitmap_get_stride)(bitmap_guard.bitmap))
    };
    if buf_ptr.is_null() || raw_stride <= 0 {
        return Err(sandbox_err("FPDFBitmap_GetBuffer/GetStride returned invalid buffer"));
    }
    let (w_usize, h_usize, stride) = (
        usize::try_from(target_w).map_err(|_| sandbox_err("width usize overflow"))?,
        usize::try_from(target_h).map_err(|_| sandbox_err("height usize overflow"))?,
        usize::try_from(raw_stride).map_err(|_| sandbox_err("stride usize overflow"))?,
    );
    let min_row_bytes = w_usize.checked_mul(4).ok_or_else(|| sandbox_err("row byte size overflow"))?;
    if stride < min_row_bytes {
        return Err(sandbox_err(format!("PDFium bitmap stride {stride} < {min_row_bytes}")));
    }
    let total_bgra = stride.checked_mul(h_usize).ok_or_else(|| sandbox_err("bitmap total byte overflow"))?;
    // SAFETY: PDFium allocated `stride * height` readable bytes starting at `buf_ptr`.
    let bgra = unsafe { std::slice::from_raw_parts(buf_ptr.cast::<u8>(), total_bgra) };

    let rgb_row_bytes = w_usize
        .checked_mul(3)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| sandbox_err("PNG row capacity overflow"))?;
    let mut raw_scanlines = Vec::with_capacity(
        rgb_row_bytes
            .checked_mul(h_usize)
            .ok_or_else(|| sandbox_err("PNG scanlines capacity overflow"))?,
    );
    for y in 0..h_usize {
        raw_scanlines.push(0); // PNG filter type 0 (None)
        let row_start = y.saturating_mul(stride);
        let Some(row) = bgra.get(row_start..row_start.saturating_add(min_row_bytes)) else {
            return Err(sandbox_err("PDFium bitmap row out of bounds"));
        };
        for &[b, g, r, _x] in row.as_chunks::<4>().0 {
            raw_scanlines.extend_from_slice(&[r, g, b]);
        }
    }
    encode_rgb_scanlines_png(target_w, target_h, &raw_scanlines).map(Some)
}

/// Executes a PDF task strictly on the passed read-only container FD bounded to `[42..42+size)`.
fn execute_sandboxed_pdf_task(
    readonly_container_fd: File,
    request: PdfSandboxIpcRequest,
) -> Result<PdfSandboxIpcResponse, ServerError> {
    let task_id = request.task_id;
    let corrupt = |detail: String| Ok(PdfSandboxIpcResponse::CorruptBook { task_id, detail });
    let reject = |detail: String| Ok(PdfSandboxIpcResponse::PolicyRejected { task_id, detail });

    let (header, reader) = match ContainerPayloadReader::from_file(readonly_container_fd) {
        Ok(pair) => pair,
        Err(err) => return corrupt(format!("invalid .book container: {err}")),
    };
    if header.book_type() != BookType::Pdf {
        return corrupt(format!("unexpected book type: {:?}", header.book_type()));
    }
    if let PdfSandboxTaskKind::RenderCover { max_width, max_height } = request.kind
        && (max_width == 0 || max_height == 0)
    {
        return reject(format!("invalid cover dimensions: {max_width}x{max_height}"));
    }
    if reader.payload_size().as_u64() == 0 {
        return corrupt("empty PDF container payload".to_owned());
    }

    let api = pdfium_dyn::get_loaded()?;
    let Some(doc_guard) = load_pdf_document(api, reader)? else {
        return corrupt("PDFium rejected document structure".to_owned());
    };
    // SAFETY: `doc_guard.doc` is a valid open `FPDF_DOCUMENT`.
    let raw_pages = unsafe { (api.get_page_count)(doc_guard.doc) };
    let Ok(page_count_u32) = u32::try_from(raw_pages) else {
        return corrupt(format!("PDFium returned invalid page count: {raw_pages}"));
    };
    if page_count_u32 == 0 {
        return corrupt("PDF document has zero pages".to_owned());
    }

    match request.kind {
        PdfSandboxTaskKind::ValidateAndExtractMetadata => Ok(PdfSandboxIpcResponse::Validated {
            task_id,
            page_count: PageCount::new(page_count_u32),
        }),
        PdfSandboxTaskKind::RenderCover { max_width, max_height } => {
            match render_first_page_cover_png(&doc_guard, max_width, max_height)? {
                Some(cover_bytes) => Ok(PdfSandboxIpcResponse::CoverRendered {
                    task_id,
                    cover_bytes,
                    mime_type: "image/png".to_owned(),
                }),
                None => corrupt("PDFium failed to load or measure first page for cover".to_owned()),
            }
        }
    }
}

fn parse_ipc_fd_env<T: std::str::FromStr>() -> Result<T, ServerError>
where
    T::Err: std::fmt::Display,
{
    let key = pdfium_ipc::ENV_PDFIUM_IPC_FD;
    let raw = std::env::var(key).map_err(|err| ServerError::SandboxFailure {
        detail: format!("missing {key} env var: {err}"),
    })?;
    raw.trim().parse().map_err(|err| ServerError::SandboxFailure {
        detail: format!("invalid {key} value '{raw}': {err}"),
    })
}

#[cfg(unix)]
fn take_inherited_ipc_stream() -> Result<std::os::unix::net::UnixStream, ServerError> {
    use std::os::fd::{FromRawFd, OwnedFd, RawFd};
    let raw_fd: RawFd = parse_ipc_fd_env()?;
    if raw_fd < 0 {
        return Err(ServerError::SandboxFailure { detail: format!("negative IPC fd: {raw_fd}") });
    }
    // SAFETY: Supervisor passes a dedicated inherited UnixStream FD via ENV_PDFIUM_IPC_FD.
    let stream = std::os::unix::net::UnixStream::from(unsafe { OwnedFd::from_raw_fd(raw_fd) });
    stream.set_nonblocking(false).map_err(|err| ServerError::SandboxFailure {
        detail: format!("invalid inherited IPC socket fd {raw_fd}: {err}"),
    })?;
    Ok(stream)
}

#[cfg(windows)]
fn take_inherited_ipc_stream() -> Result<File, ServerError> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
    let raw_val: usize = parse_ipc_fd_env()?;
    if raw_val == 0 {
        return Err(ServerError::SandboxFailure { detail: "null inherited IPC handle".to_owned() });
    }
    // SAFETY: Supervisor passes a dedicated inherited pipe handle via ENV_PDFIUM_IPC_FD.
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(raw_val as RawHandle) }))
}

/// Entrypoint invoked ONLY by the `shiro-server pdfium-worker` child process.
///
/// Dynamically binds `libpdfium`, installs OS-level sandbox isolation, and then serves IPC
/// requests accompanied by read-only container descriptors until the supervisor closes the channel.
pub fn run_pdfium_worker_process() -> Result<(), ServerError> {
    let mut stream = take_inherited_ipc_stream()?;
    let _api = pdfium_dyn::ensure_loaded()?;
    apply_os_sandbox_isolation()?;
    while let Some((request, readonly_file)) = pdfium_ipc::recv_request_with_fd(&mut stream)? {
        let resp = execute_sandboxed_pdf_task(readonly_file, request)?;
        pdfium_ipc::send_response(&mut stream, &resp)?;
    }
    Ok(())
}

#[cfg(test)]
mod pdfium_worker_tests;
