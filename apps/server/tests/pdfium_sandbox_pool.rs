#![cfg(test)]

mod common;

use std::{
    fs,
    io::Cursor,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    time::Duration,
};
use axum::http::StatusCode;
use common::default_raw_cfg;
use shiro_book_container::{CasDir, CasLayout, StagedCasFile};
use shiro_domain::{BookType, FileSize};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::NonZeroDuration;
use shiro_server::{
    PdfSandboxLimits, PdfiumProcessPool, PdfiumSupervisor, ServerError, ServerRuntimeConfig,
};
use tempfile::TempDir;
use tokio::sync::Mutex;

static SANDBOX_POOL_SERIAL: Mutex<()> = Mutex::const_new(());

fn minimal_valid_pdf_bytes() -> Vec<u8> {
    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");
    let off1 = pdf.len();
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
    let off2 = pdf.len();
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
    let off3 = pdf.len();
    pdf.extend_from_slice(b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n");
    let xref_off = pdf.len();
    let xref = format!(
        "xref\n0 4\n0000000000 65535 f \n{off1:010} 00000 n \n{off2:010} 00000 n \n{off3:010} 00000 n \ntrailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n"
    );
    pdf.extend_from_slice(xref.as_bytes());
    pdf
}

fn create_pdf_container(dir: &Path, payload: &[u8]) -> PathBuf {
    let cas_dir = CasDir::open_or_create(dir.join("cas"), CasLayout::Sharded).unwrap();
    let staging = dir.join("staging");
    fs::create_dir_all(&staging).unwrap();
    let sz = FileSize::try_new(payload.len() as u64).unwrap();
    let mut cur = Cursor::new(payload);
    let staged = StagedCasFile::stage_from_payload(&staging, BookType::Pdf, sz, &mut cur).unwrap();
    let tok = staged.fsync_data().unwrap().promote_noreplace_and_sync_dir(&cas_dir).unwrap();
    cas_dir.container_path(tok.content_hash())
}

fn spawn_pool_with_idle(
    timeout_ms: u64,
    rotation_quota: usize,
    idle_scale_down: Duration,
) -> (PdfiumProcessPool, tokio::task::JoinHandle<()>) {
    let mut raw = default_raw_cfg();
    raw.sandbox_task_timeout_ms = timeout_ms;
    raw.sandbox_rotation_quota = rotation_quota;
    let runtime = ServerRuntimeConfig::validate_runtime_raw(raw).unwrap();
    let limits = PdfSandboxLimits {
        max_workers: NonZeroUsize::new(1).unwrap(),
        idle_scale_down: NonZeroDuration::try_new(idle_scale_down).unwrap(),
    };
    let worker_exe = PathBuf::from(env!("CARGO_BIN_EXE_shiro-server"));
    let (sup, pool) = PdfiumSupervisor::new(runtime, limits, worker_exe, NonZeroUsize::new(8).unwrap());
    let task = tokio::spawn(sup.run());
    (pool, task)
}

fn spawn_pool(timeout_ms: u64, rotation_quota: usize) -> (PdfiumProcessPool, tokio::task::JoinHandle<()>) {
    spawn_pool_with_idle(timeout_ms, rotation_quota, Duration::from_secs(30))
}

#[cfg(target_os = "linux")]
fn find_child_worker_pids() -> Vec<u32> {
    use shiro_server::PDFIUM_WORKER_SUBCOMMAND;
    let my_pid = std::process::id().to_string();
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else { return out };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else { continue };
        let Ok(pid) = pid_str.parse::<u32>() else { continue };
        let Ok(status) = fs::read_to_string(entry.path().join("status")) else { continue };
        let is_child = status.lines().any(|l| {
            l.strip_prefix("PPid:").map(|v| v.trim() == my_pid).unwrap_or(false)
        });
        if !is_child { continue; }
        let Ok(cmdline) = fs::read(entry.path().join("cmdline")) else { continue };
        if cmdline.split(|&b| b == 0).any(|arg| arg == PDFIUM_WORKER_SUBCOMMAND.as_bytes()) {
            out.push(pid);
        }
    }
    out.sort_unstable();
    out
}

#[cfg(target_os = "linux")]
fn assert_worker_rlimit_core_zero(pid: u32) {
    let text = fs::read_to_string(format!("/proc/{pid}/limits"))
        .expect("live pdfium-worker child must have readable /proc/<pid>/limits");
    let core_line = text
        .lines()
        .find(|line| line.starts_with("Max core file size"))
        .expect("/proc/<pid>/limits must contain Max core file size");
    let cols: Vec<&str> = core_line.split_whitespace().collect();
    assert!(cols.len() >= 6, "unexpected limits line: {core_line}");
    assert_eq!(cols[4], "0", "live pdfium-worker RLIMIT_CORE soft limit must be 0: {core_line}");
    assert_eq!(cols[5], "0", "live pdfium-worker RLIMIT_CORE hard limit must be 0: {core_line}");
}

#[cfg(target_os = "linux")]
fn send_signal(pid: u32, sig: &str) {
    use std::process::Command;
    let status = Command::new("kill").args([sig, &pid.to_string()]).status().unwrap();
    assert!(status.success(), "kill {sig} {pid} failed");
}

#[tokio::test]
async fn pdf_pool_validates_renders_cover_verifies_live_sandbox_and_rejects_corrupt_or_bare_pdf() {
    let _guard = SANDBOX_POOL_SERIAL.lock().await;
    let tmp = TempDir::new().unwrap();
    let ok_pdf = minimal_valid_pdf_bytes();
    let ok_path = create_pdf_container(tmp.path(), &ok_pdf);
    let bad_path = create_pdf_container(tmp.path(), b"NOT-A-VALID-PDF-PAYLOAD-0123456789");
    let bare_path = tmp.path().join("bare-offset-zero.pdf");
    fs::write(&bare_path, &ok_pdf).unwrap();

    let (pool, task) = spawn_pool(5_000, 10);
    let res = pool.validate_and_extract(ok_path.clone()).await.unwrap();
    assert_eq!(res.page_count.as_u32(), 1);

    // Verify real spawned `shiro-server pdfium-worker` child mounted RLIMIT_CORE=0 sandbox!
    #[cfg(target_os = "linux")]
    {
        let pids = find_child_worker_pids();
        assert_eq!(pids.len(), 1);
        assert_worker_rlimit_core_zero(pids[0]);
    }

    // Exercise PdfiumProcessPool::render_cover -> non-empty cover bytes + page_count == 1.
    let cover_res = pool.render_cover(ok_path, 256, 256).await.unwrap();
    assert_eq!(cover_res.page_count.as_u32(), 1);
    let (cover_bytes, cover_mime) = cover_res.cover_bytes.expect("render_cover must return cover_bytes");
    assert!(!cover_bytes.is_empty());
    assert!(cover_mime.starts_with("image/"));

    // Corrupt PDF inside .book container -> 422 CasCorruptBook.
    let err = pool.validate_and_extract(bad_path).await.unwrap_err();
    assert!(matches!(err, ServerError::CasCorruptBook { .. }));
    assert_eq!(err.http_status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err.error_code(), ErrorCode::CasCorruptBook);

    // Rule G-3(4): Raw offset-0 %PDF-1.4 file without 42B .book container header MUST be rejected.
    let err_bare = pool.validate_and_extract(bare_path).await.unwrap_err();
    assert!(
        matches!(err_bare, ServerError::Container(_) | ServerError::CasCorruptBook { .. } | ServerError::BadRequest { .. }),
        "bare offset-0 PDF must be hard rejected, got {err_bare:?}",
    );

    pool.shutdown().await.unwrap();
    let _ = task.await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn pdf_pool_enforces_sandbox_rotation_quota_without_premature_respawn() {
    let _guard = SANDBOX_POOL_SERIAL.lock().await;
    let tmp = TempDir::new().unwrap();
    let ok_path = create_pdf_container(tmp.path(), &minimal_valid_pdf_bytes());

    // Set SANDBOX_ROTATION_QUOTA = 3 to prove tasks 1 & 2 reuse the SAME pid1 (no premature rotation).
    let (pool, task) = spawn_pool(5_000, 3);
    assert_eq!(pool.validate_and_extract(ok_path.clone()).await.unwrap().page_count.as_u32(), 1);
    let pids_after_1 = find_child_worker_pids();
    assert_eq!(pids_after_1.len(), 1);
    let pid1 = pids_after_1[0];
    assert_worker_rlimit_core_zero(pid1);

    // Task 2 (< quota 3): MUST NOT rotate prematurely — PID stays identical to pid1.
    assert_eq!(pool.validate_and_extract(ok_path.clone()).await.unwrap().page_count.as_u32(), 1);
    assert_eq!(
        find_child_worker_pids(),
        vec![pid1],
        "worker MUST NOT rotate before reaching SANDBOX_ROTATION_QUOTA (2 < 3)"
    );

    // Task 3 (== quota 3): reaches quota and triggers graceful retirement.
    assert_eq!(pool.validate_and_extract(ok_path.clone()).await.unwrap().page_count.as_u32(), 1);
    // Task 4: MUST run on a freshly spawned replacement worker with strictly different pid2 != pid1.
    assert_eq!(pool.validate_and_extract(ok_path).await.unwrap().page_count.as_u32(), 1);
    let pids_after_4 = find_child_worker_pids();
    assert_eq!(pids_after_4.len(), 1);
    assert_ne!(pids_after_4[0], pid1, "worker MUST rotate PID after reaching SANDBOX_ROTATION_QUOTA (3)");

    pool.shutdown().await.unwrap();
    let _ = task.await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn pdf_pool_recovers_from_abrt_segv_crashes_and_sigkills_hung_worker_on_timeout() {
    use std::time::Instant;
    let _guard = SANDBOX_POOL_SERIAL.lock().await;
    let tmp = TempDir::new().unwrap();
    let ok_path = create_pdf_container(tmp.path(), &minimal_valid_pdf_bytes());

    let (pool, task) = spawn_pool(500, 20);
    // Warm up worker pid1.
    assert_eq!(pool.validate_and_extract(ok_path.clone()).await.unwrap().page_count.as_u32(), 1);
    let pid1 = find_child_worker_pids()[0];

    // 1) Worker crash recovery (SIGABRT): pool auto-respawns healthy worker pid2.
    send_signal(pid1, "-ABRT");
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(pool.validate_and_extract(ok_path.clone()).await.unwrap().page_count.as_u32(), 1);
    let pid2 = find_child_worker_pids()[0];
    assert_ne!(pid2, pid1, "SIGABRT crashed worker must be replaced by fresh PID");

    // 2) Worker crash recovery (SIGSEGV): pool auto-respawns healthy worker pid3.
    send_signal(pid2, "-SEGV");
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(pool.validate_and_extract(ok_path.clone()).await.unwrap().page_count.as_u32(), 1);
    let pid3 = find_child_worker_pids()[0];
    assert_ne!(pid3, pid2, "SIGSEGV crashed worker must be replaced by fresh PID");
    assert_ne!(pid3, pid1);

    // 3) Timeout supervision (SANDBOX_TASK_TIMEOUT = 500ms): freeze worker via SIGSTOP -> SIGKILL + SandboxTimeout.
    send_signal(pid3, "-STOP");
    let started = Instant::now();
    let err = pool.validate_and_extract(ok_path.clone()).await.unwrap_err();
    let elapsed = started.elapsed();
    assert!(matches!(err, ServerError::SandboxTimeout));
    assert_eq!(err.http_status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(err.error_code(), ErrorCode::SandboxTimeout);
    assert!(elapsed >= Duration::from_millis(400) && elapsed < Duration::from_secs(4));

    // Subsequent healthy PDF task must succeed on newly spawned pid4 (old pid3 SIGKILLed).
    assert_eq!(pool.validate_and_extract(ok_path).await.unwrap().page_count.as_u32(), 1);
    let pids_after = find_child_worker_pids();
    assert!(!pids_after.contains(&pid3), "timed-out worker pid3 must have been SIGKILLed");

    pool.shutdown().await.unwrap();
    let _ = task.await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn pdf_pool_scales_down_idle_workers_after_idle_scale_down_and_respawns_on_demand() {
    let _guard = SANDBOX_POOL_SERIAL.lock().await;
    let tmp = TempDir::new().unwrap();
    let ok_path = create_pdf_container(tmp.path(), &minimal_valid_pdf_bytes());

    let (pool, task) = spawn_pool_with_idle(5_000, 10, Duration::from_millis(120));
    assert_eq!(pool.validate_and_extract(ok_path.clone()).await.unwrap().page_count.as_u32(), 1);
    let pids_before = find_child_worker_pids();
    assert_eq!(pids_before.len(), 1);
    let pid1 = pids_before[0];

    // Wait past idle_scale_down (120ms) and confirm active pdfium-worker children drop to 0.
    let mut scaled_down = false;
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if find_child_worker_pids().is_empty() {
            scaled_down = true;
            break;
        }
    }
    assert!(scaled_down, "idle pdfium-worker child MUST scale down to 0 after idle_scale_down");

    // Submitting a new task after scale-down must transparently respawn a fresh worker and succeed.
    assert_eq!(pool.validate_and_extract(ok_path).await.unwrap().page_count.as_u32(), 1);
    let pids_after = find_child_worker_pids();
    assert_eq!(pids_after.len(), 1);
    assert_ne!(pids_after[0], pid1);

    pool.shutdown().await.unwrap();
    let _ = task.await;
}
