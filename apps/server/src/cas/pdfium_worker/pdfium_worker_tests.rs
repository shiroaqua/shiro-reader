#[cfg(test)]
mod tests {
    use std::{
        fs::{self, File},
        io::{Cursor, Write},
        process::Command,
    };
    use shiro_book_container::{CasDir, CasLayout, StagedCasFile};
    use shiro_domain::{BookType, FileSize};
    use tempfile::TempDir;
    use super::super::{
        PDFIUM_WORKER_SUBCOMMAND, PdfSandboxIpcRequest, PdfSandboxIpcResponse, PdfSandboxTaskKind,
        apply_os_sandbox_isolation, execute_sandboxed_pdf_task,
    };
    use crate::ServerError;

    const ENV_PROBE_CONTAINER: &str = "SHIRO_TEST_SANDBOX_CONTAINER_PATH";
    const ENV_PROBE_BARE_PDF: &str = "SHIRO_TEST_SANDBOX_BARE_PDF_PATH";
    const ENV_PROBE_CORRUPT_PDF: &str = "SHIRO_TEST_SANDBOX_CORRUPT_PDF_PATH";
    const ENV_PROBE_HOST_SECRET: &str = "SHIRO_TEST_SANDBOX_HOST_SECRET";
    const ENV_PROBE_WRITE_TARGET: &str = "SHIRO_TEST_SANDBOX_WRITE_TARGET";

    fn minimal_valid_pdf_bytes() -> Vec<u8> {
        // Minimal RFC-compliant 1-page PDF 1.4 with valid xref offsets.
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let off1 = pdf.len();
        pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
        let off2 = pdf.len();
        pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
        let off3 = pdf.len();
        pdf.extend_from_slice(
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>\nendobj\n",
        );
        let xref_off = pdf.len();
        let xref = format!(
            "xref\n0 4\n0000000000 65535 f \n{off1:010} 00000 n \n{off2:010} 00000 n \n{off3:010} 00000 n \ntrailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n"
        );
        pdf.extend_from_slice(xref.as_bytes());
        pdf
    }

    #[cfg(target_os = "linux")]
    fn assert_rlimit_core_zero_from_preopened_proc_limits(limits_file: &mut File) {
        use std::io::{Read, Seek, SeekFrom};
        limits_file.seek(SeekFrom::Start(0)).unwrap();
        let mut text = String::new();
        limits_file.read_to_string(&mut text).unwrap();
        let core_line = text
            .lines()
            .find(|line| line.starts_with("Max core file size"))
            .expect("procfs limits must contain Max core file size");
        let cols: Vec<&str> = core_line.split_whitespace().collect();
        // Format: "Max" "core" "file" "size" "<soft>" "<hard>" "bytes"
        assert!(cols.len() >= 6, "unexpected limits line: {core_line}");
        assert_eq!(cols[4], "0", "RLIMIT_CORE soft limit must be 0, got: {core_line}");
        assert_eq!(cols[5], "0", "RLIMIT_CORE hard limit must be 0, got: {core_line}");
    }

    #[test]
    fn sandbox_probe_child_enforces_rlimit_core_zero_blocks_open_and_reads_passed_fd() {
        let Ok(container_path) = std::env::var(ENV_PROBE_CONTAINER) else {
            // Only runs when spawned by parent supervisor test below.
            return;
        };
        let bare_pdf_path = std::env::var(ENV_PROBE_BARE_PDF).unwrap();
        let corrupt_pdf_path = std::env::var(ENV_PROBE_CORRUPT_PDF).unwrap();
        let host_secret_path = std::env::var(ENV_PROBE_HOST_SECRET).unwrap();
        let write_target_path = std::env::var(ENV_PROBE_WRITE_TARGET).unwrap();

        // Pre-open read-only container FDs (simulating parent FD passing) & /proc/self/limits before sandbox lock.
        let readonly_fd = File::open(&container_path).unwrap();
        let readonly_fd_cover = File::open(&container_path).unwrap();
        let mut readonly_fd_write_check = File::open(&container_path).unwrap();
        let readonly_fd_bare_pdf = File::open(&bare_pdf_path).unwrap();
        let readonly_fd_corrupt = File::open(&corrupt_pdf_path).unwrap();
        #[cfg(target_os = "linux")]
        let mut proc_limits_fd = File::open("/proc/self/limits").unwrap();

        // Lock current child process into irreversible OS sandbox (RLIMIT_CORE=0 + Landlock/seccomp).
        apply_os_sandbox_isolation().unwrap();

        // 1) Verify RLIMIT_CORE == 0 (core dumps strictly disabled).
        #[cfg(target_os = "linux")]
        assert_rlimit_core_zero_from_preopened_proc_limits(&mut proc_limits_fd);

        // 2) Verify open/openat/create on ANY host filesystem path is hard-blocked by OS sandbox!
        assert!(
            File::open(&host_secret_path).is_err(),
            "OS sandbox MUST reject opening host path after apply_os_sandbox_isolation"
        );
        assert!(
            File::create(&write_target_path).is_err(),
            "OS sandbox MUST reject File::create after apply_os_sandbox_isolation"
        );
        #[cfg(target_os = "linux")]
        assert!(
            File::open("/etc/passwd").is_err(),
            "OS sandbox MUST reject opening /etc/passwd via open/openat"
        );

        // 3) Verify writing to a passed read-only container FD fails.
        assert!(
            readonly_fd_write_check.write(b"mutate").is_err(),
            "passed container FD must be strictly read-only"
        );

        // 4) Verify pre-opened read-only container FD parses [42..42+size) PDF cleanly!
        let req = PdfSandboxIpcRequest {
            task_id: 7,
            kind: PdfSandboxTaskKind::ValidateAndExtractMetadata,
        };
        let resp = execute_sandboxed_pdf_task(readonly_fd, req).unwrap();
        match resp {
            PdfSandboxIpcResponse::Validated { task_id, page_count } => {
                assert_eq!(task_id, 7);
                assert_eq!(page_count.as_u32(), 1);
            }
            other => panic!("expected Validated(1 page), got {other:?}"),
        }

        // 5) Verify RenderCover task returns non-empty cover image bytes & image/* MIME.
        let cover_req = PdfSandboxIpcRequest {
            task_id: 8,
            kind: PdfSandboxTaskKind::RenderCover { max_width: 256, max_height: 256 },
        };
        let cover_resp = execute_sandboxed_pdf_task(readonly_fd_cover, cover_req).unwrap();
        match cover_resp {
            PdfSandboxIpcResponse::CoverRendered { task_id, cover_bytes, mime_type } => {
                assert_eq!(task_id, 8);
                assert!(!cover_bytes.is_empty(), "RenderCover must produce non-empty image bytes");
                assert!(mime_type.starts_with("image/"), "unexpected cover mime_type: {mime_type}");
            }
            other => panic!("expected CoverRendered, got {other:?}"),
        }

        // 6) Rule G-3(4): Raw %PDF-1.4 FD without 42B .book container header MUST be hard rejected.
        let bare_req = PdfSandboxIpcRequest {
            task_id: 9,
            kind: PdfSandboxTaskKind::ValidateAndExtractMetadata,
        };
        let bare_res = execute_sandboxed_pdf_task(readonly_fd_bare_pdf, bare_req);
        assert!(
            matches!(
                bare_res,
                Err(_) | Ok(PdfSandboxIpcResponse::CorruptBook { .. })
            ),
            "raw offset-0 %PDF-1.4 without 42B .book header must be rejected, got {bare_res:?}"
        );

        // 7) Corrupt PDF payload inside a valid 42B container must fail as CorruptBook / CasCorruptBook.
        let corrupt_req = PdfSandboxIpcRequest {
            task_id: 10,
            kind: PdfSandboxTaskKind::ValidateAndExtractMetadata,
        };
        let corrupt_res = execute_sandboxed_pdf_task(readonly_fd_corrupt, corrupt_req);
        assert!(
            matches!(
                corrupt_res,
                Ok(PdfSandboxIpcResponse::CorruptBook { task_id: 10, .. })
                    | Err(ServerError::CasCorruptBook { .. })
            ),
            "corrupt PDF container must produce CorruptBook, got {corrupt_res:?}"
        );
    }

    #[test]
    fn os_sandbox_isolation_subprocess_probe_passes_end_to_end() {
        assert_eq!(PDFIUM_WORKER_SUBCOMMAND, "pdfium-worker");
        let tmp = TempDir::new().unwrap();
        let cas_dir = CasDir::open_or_create(tmp.path().join("cas"), CasLayout::Sharded).unwrap();
        let staging = tmp.path().join("staging");
        fs::create_dir_all(&staging).unwrap();

        let pdf_bytes = minimal_valid_pdf_bytes();
        let pdf_sz = FileSize::try_new(pdf_bytes.len() as u64).unwrap();
        let mut cur = Cursor::new(&pdf_bytes);
        let staged = StagedCasFile::stage_from_payload(&staging, BookType::Pdf, pdf_sz, &mut cur).unwrap();
        let tok = staged.fsync_data().unwrap().promote_noreplace_and_sync_dir(&cas_dir).unwrap();
        let container_path = cas_dir.container_path(tok.content_hash());

        let corrupt_payload = b"NOT-A-VALID-PDF-BODY-0123456789";
        let corrupt_sz = FileSize::try_new(corrupt_payload.len() as u64).unwrap();
        let mut c_cur = Cursor::new(corrupt_payload);
        let c_staged = StagedCasFile::stage_from_payload(&staging, BookType::Pdf, corrupt_sz, &mut c_cur).unwrap();
        let c_tok = c_staged.fsync_data().unwrap().promote_noreplace_and_sync_dir(&cas_dir).unwrap();
        let corrupt_path = cas_dir.container_path(c_tok.content_hash());

        let bare_pdf = tmp.path().join("bare-offset0.pdf");
        fs::write(&bare_pdf, &pdf_bytes).unwrap();
        let host_secret = tmp.path().join("host-secret.txt");
        fs::write(&host_secret, b"must-not-be-readable-inside-sandbox").unwrap();
        let write_target = tmp.path().join("sandbox-must-not-create.txt");

        let exe = std::env::current_exe().unwrap();
        let probe_name = "cas::pdfium_worker::pdfium_worker_tests::tests::sandbox_probe_child_enforces_rlimit_core_zero_blocks_open_and_reads_passed_fd";
        let output = Command::new(exe)
            .args(["--exact", probe_name, "--nocapture"])
            .env(ENV_PROBE_CONTAINER, &container_path)
            .env(ENV_PROBE_BARE_PDF, &bare_pdf)
            .env(ENV_PROBE_CORRUPT_PDF, &corrupt_path)
            .env(ENV_PROBE_HOST_SECRET, &host_secret)
            .env(ENV_PROBE_WRITE_TARGET, &write_target)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "sandbox child probe failed:\nstdout={stdout}\nstderr={stderr}"
        );
        assert!(
            stdout.contains("1 passed"),
            "sandbox child probe must actually execute 1 test:\nstdout={stdout}\nstderr={stderr}"
        );
        assert!(!write_target.exists(), "sandboxed child must never create host files");
    }

    #[test]
    fn ipc_request_and_response_serde_roundtrip() {
        let requests = [
            PdfSandboxIpcRequest { task_id: 7, kind: PdfSandboxTaskKind::ValidateAndExtractMetadata },
            PdfSandboxIpcRequest { task_id: 42, kind: PdfSandboxTaskKind::RenderCover { max_width: 320, max_height: 480 } },
        ];
        for req in requests {
            let raw = serde_json::to_string(&req).unwrap();
            let dec: PdfSandboxIpcRequest = serde_json::from_str(&raw).unwrap();
            assert_eq!(dec, req);
        }

        let validated_raw = r#"{"status":"validated","task_id":7,"page_count":1}"#;
        let validated: PdfSandboxIpcResponse = serde_json::from_str(validated_raw).unwrap();
        match &validated {
            PdfSandboxIpcResponse::Validated { task_id, page_count } => {
                assert_eq!(*task_id, 7);
                assert_eq!(page_count.as_u32(), 1);
            }
            other => panic!("expected Validated, got {other:?}"),
        }

        let responses = [
            validated,
            PdfSandboxIpcResponse::CoverRendered { task_id: 42, cover_bytes: vec![0x89, b'P', b'N', b'G'], mime_type: "image/png".to_owned() },
            PdfSandboxIpcResponse::CorruptBook { task_id: 99, detail: "truncated xref table".to_owned() },
            PdfSandboxIpcResponse::PolicyRejected { task_id: 100, detail: "encrypted pdf disallowed".to_owned() },
        ];
        for resp in responses {
            let raw = serde_json::to_string(&resp).unwrap();
            let dec: PdfSandboxIpcResponse = serde_json::from_str(&raw).unwrap();
            assert_eq!(dec, resp);
        }
    }
}
