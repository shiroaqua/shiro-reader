//! Single-owner OS subprocess pool supervisor and bounded handle for isolated PDFium execution
//! (`§1.5.4`, `附录 C.1`).
//!
//! [`PdfiumSupervisor`] exclusively owns the idle child process pool and dispatches up to
//! [`PdfSandboxLimits::max_workers`] jobs concurrently across independent isolated worker
//! subprocesses while enforcing triple self-healing:
//! 1. Per-task hard timeout (`sandbox_task_timeout`) with immediate
//!    `SIGKILL` and replacement respawn (`504 SandboxTimeout`);
//! 2. Crash recovery (`SIGSEGV` / `SIGABRT`) with automatic worker respawn and idle scale-down
//!    governed by [`PdfSandboxLimits::idle_scale_down`];
//! 3. Graceful worker rotation after `sandbox_rotation_quota` completed
//!    IPC tasks to reclaim C++ heap fragmentation.

use std::{
    collections::VecDeque,
    fs::File,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
#[cfg(unix)]
use std::os::fd::AsRawFd;

use domain::PageCount;
use protocol::NonZeroDuration;
use tokio::{
    process::{Child, Command},
    sync::{mpsc, oneshot},
    time::Instant,
};

use crate::{
    PdfSandboxLimits, ServerError,
    cas::{
        pdfium_ipc,
        pdfium_worker::{
            PDFIUM_WORKER_SUBCOMMAND, PdfSandboxIpcRequest, PdfSandboxIpcResponse,
            PdfSandboxTaskKind,
        },
    },
};

const SUPERVISOR_ACTOR: &str = "pdfium_supervisor";
const GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(500);

/// Result produced by the sandboxed PDFium worker pool for validation and optional cover render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfValidationResult {
    pub page_count: PageCount,
    pub cover_bytes: Option<(Vec<u8>, &'static str)>,
}

#[derive(Debug)]
struct ManagedPdfWorker {
    child: Child,
    #[cfg(unix)]
    ipc_stream: Option<tokio::net::UnixStream>,
    completed_tasks: usize,
    last_used: Instant,
}

enum WorkerCallError {
    OpenFailed(ServerError),
    TimedOut,
    Broken(ServerError),
}

#[derive(Debug)]
enum PdfSandboxJob {
    Execute {
        container_path: PathBuf,
        kind: PdfSandboxTaskKind,
        reply: oneshot::Sender<Result<PdfValidationResult, ServerError>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

struct PendingExecJob {
    container_path: PathBuf,
    kind: PdfSandboxTaskKind,
    reply: oneshot::Sender<Result<PdfValidationResult, ServerError>>,
    attempt: u8,
}

type JobReplyPair = (
    oneshot::Sender<Result<PdfValidationResult, ServerError>>,
    Result<PdfValidationResult, ServerError>,
);

struct WorkerTaskDone {
    worker: Option<ManagedPdfWorker>,
    ipc_tasks_done: usize,
    retry_job: Option<PendingExecJob>,
    reply: Option<JobReplyPair>,
}

/// Single-owner OS subprocess pool supervisor (`SANDBOX_TASK_TIMEOUT` SIGKILL, crash respawn,
/// `SANDBOX_ROTATION_QUOTA`).
#[derive(Debug)]
pub struct PdfiumSupervisor {
    rx: mpsc::Receiver<PdfSandboxJob>,
    limits: PdfSandboxLimits,
    task_timeout: NonZeroDuration,
    rotation_quota: NonZeroUsize,
    worker_exe: PathBuf,
    workers: Vec<ManagedPdfWorker>,
}

/// Cheaply cloneable bounded handle for dispatching PDF tasks to [`PdfiumSupervisor`].
#[derive(Debug, Clone)]
pub struct PdfiumProcessPool {
    tx: mpsc::Sender<PdfSandboxJob>,
}

impl PdfiumSupervisor {
    /// Constructs a [`PdfiumSupervisor`] and its paired bounded [`PdfiumProcessPool`] handle.
    #[must_use]
    pub fn new(
        limits: PdfSandboxLimits,
        task_timeout: NonZeroDuration,
        rotation_quota: NonZeroUsize,
        worker_exe: PathBuf,
        queue_capacity: NonZeroUsize,
    ) -> (Self, PdfiumProcessPool) {
        let (tx, rx) = mpsc::channel(queue_capacity.get());
        let supervisor = Self {
            rx,
            limits,
            task_timeout,
            rotation_quota,
            worker_exe,
            workers: Vec::new(),
        };
        (supervisor, PdfiumProcessPool { tx })
    }

    /// Runs the single-owner supervisor event loop managing parallel worker dispatching,
    /// task timeouts, crash respawns, quota rotation, idle scale-down, and graceful shutdown.
    pub async fn run(mut self) {
        let max_workers = self.limits.max_workers.get();
        let (done_tx, mut done_rx) = mpsc::channel::<WorkerTaskDone>(max_workers.saturating_mul(2).max(2));
        let mut pending_jobs: VecDeque<PendingExecJob> = VecDeque::new();
        let mut in_flight_workers: usize = 0;
        let mut next_task_id: u64 = 1;

        loop {
            let idle_deadline = self.next_idle_deadline();
            tokio::select! {
                maybe_done = done_rx.recv(), if in_flight_workers > 0 => {
                    if let Some(done) = maybe_done {
                        in_flight_workers = in_flight_workers.saturating_sub(1);
                        self.handle_worker_done(done, in_flight_workers, &mut pending_jobs).await;
                        self.dispatch_pending_jobs(
                            &mut pending_jobs,
                            &mut in_flight_workers,
                            &mut next_task_id,
                            &done_tx,
                        )
                        .await;
                    }
                }
                () = sleep_until_opt(idle_deadline), if idle_deadline.is_some() => {
                    self.scale_down_idle_workers().await;
                }
                maybe_job = self.rx.recv() => {
                    let Some(job) = maybe_job else {
                        self.drain_in_flight_and_shutdown(&mut pending_jobs, &mut in_flight_workers, &mut done_rx).await;
                        break;
                    };
                    match job {
                        PdfSandboxJob::Execute { container_path, kind, reply } => {
                            pending_jobs.push_back(PendingExecJob {
                                container_path,
                                kind,
                                reply,
                                attempt: 0,
                            });
                            self.dispatch_pending_jobs(
                                &mut pending_jobs,
                                &mut in_flight_workers,
                                &mut next_task_id,
                                &done_tx,
                            )
                            .await;
                        }
                        PdfSandboxJob::Shutdown { reply } => {
                            self.drain_in_flight_and_shutdown(&mut pending_jobs, &mut in_flight_workers, &mut done_rx).await;
                            if reply.send(()).is_err() {
                                tracing::debug!("pdfium shutdown caller dropped reply");
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    fn next_idle_deadline(&self) -> Option<Instant> {
        let earliest = self.workers.iter().map(|w| w.last_used).min()?;
        let limit = self.limits.idle_scale_down.get();
        Some(earliest.checked_add(limit).unwrap_or(earliest))
    }

    async fn handle_worker_done(
        &mut self,
        done: WorkerTaskDone,
        in_flight_workers: usize,
        pending_jobs: &mut VecDeque<PendingExecJob>,
    ) {
        let quota = self.rotation_quota.get();
        let max_workers = self.limits.max_workers.get();

        // Update idle pool (or retire at quota) STRICTLY BEFORE replying on `done.reply`
        // so sequential callers deterministically reuse the same idle worker PID below quota
        // and see retired workers already reaped at quota.
        if let Some(mut worker) = done.worker {
            worker.completed_tasks = worker.completed_tasks.saturating_add(done.ipc_tasks_done);
            worker.last_used = Instant::now();
            if worker.completed_tasks >= quota
                || self.workers.len().saturating_add(in_flight_workers) >= max_workers
            {
                retire_gracefully(worker).await;
            } else {
                self.workers.push(worker);
            }
        }

        if let Some(retry_job) = done.retry_job {
            pending_jobs.push_front(retry_job);
        } else if let Some((reply, outcome)) = done.reply
            && reply.send(outcome).is_err()
        {
            tracing::debug!("pdfium job caller dropped reply");
        }
    }

    async fn dispatch_pending_jobs(
        &mut self,
        pending_jobs: &mut VecDeque<PendingExecJob>,
        in_flight_workers: &mut usize,
        next_task_id: &mut u64,
        done_tx: &mpsc::Sender<WorkerTaskDone>,
    ) {
        let max_workers = self.limits.max_workers.get();
        let timeout = self.task_timeout.get();

        while *in_flight_workers < max_workers {
            let Some(job) = pending_jobs.pop_front() else {
                break;
            };
            self.prune_dead_workers().await;
            let (worker, reused) = match self.workers.pop() {
                Some(w) => (w, true),
                None => match self.spawn_worker() {
                    Ok(w) => (w, false),
                    Err(err) => {
                        if job.reply.send(Err(err)).is_err() {
                            tracing::debug!("pdfium job caller dropped reply on spawn error");
                        }
                        continue;
                    }
                },
            };
            let task_id_base = *next_task_id;
            *next_task_id = next_task_id.wrapping_add(2);
            *in_flight_workers = in_flight_workers.saturating_add(1);
            let tx = done_tx.clone();
            tokio::spawn(async move {
                let done = run_worker_job_task(worker, reused, job, task_id_base, timeout).await;
                if tx.send(done).await.is_err() {
                    tracing::debug!("pdfium supervisor dropped before worker task completion");
                }
            });
        }
    }

    async fn drain_in_flight_and_shutdown(
        &mut self,
        pending_jobs: &mut VecDeque<PendingExecJob>,
        in_flight_workers: &mut usize,
        done_rx: &mut mpsc::Receiver<WorkerTaskDone>,
    ) {
        for pending in pending_jobs.drain(..) {
            if pending
                .reply
                .send(Err(ServerError::ActorChannelClosed { actor: SUPERVISOR_ACTOR }))
                .is_err()
            {
                tracing::debug!("pending pdfium caller dropped before shutdown");
            }
        }
        self.shutdown_all_workers().await;
        while *in_flight_workers > 0 {
            match done_rx.recv().await {
                Some(done) => {
                    *in_flight_workers = in_flight_workers.saturating_sub(1);
                    if let Some(worker) = done.worker {
                        retire_gracefully(worker).await;
                    }
                    if let Some((reply, outcome)) = done.reply
                        && reply.send(outcome).is_err()
                    {
                        tracing::debug!("in-flight pdfium caller dropped during shutdown");
                    } else if let Some(retry) = done.retry_job
                        && retry
                            .reply
                            .send(Err(ServerError::ActorChannelClosed { actor: SUPERVISOR_ACTOR }))
                            .is_err()
                    {
                        tracing::debug!("retry pdfium caller dropped during shutdown");
                    }
                }
                None => break,
            }
        }
    }

    async fn prune_dead_workers(&mut self) {
        for mut worker in std::mem::take(&mut self.workers) {
            match worker.child.try_wait() {
                Ok(None) => self.workers.push(worker),
                Ok(Some(status)) => tracing::warn!(?status, "reaped exited pdfium worker"),
                Err(err) => {
                    tracing::warn!(error = %err, "try_wait failed for pdfium worker; reaping");
                    kill_and_reap(worker).await;
                }
            }
        }
    }

    async fn scale_down_idle_workers(&mut self) {
        let limit = self.limits.idle_scale_down.get();
        for worker in std::mem::take(&mut self.workers) {
            if worker.last_used.elapsed() >= limit {
                retire_gracefully(worker).await;
            } else {
                self.workers.push(worker);
            }
        }
    }

    async fn shutdown_all_workers(&mut self) {
        for worker in std::mem::take(&mut self.workers) {
            retire_gracefully(worker).await;
        }
    }

    #[cfg(unix)]
    fn spawn_worker(&self) -> Result<ManagedPdfWorker, ServerError> {
        let (parent_std, child_std) = std::os::unix::net::UnixStream::pair().map_err(|err| {
            ServerError::SandboxFailure { detail: format!("IPC socketpair failed: {err}") }
        })?;
        let child_fd = child_std.as_raw_fd();
        pdfium_ipc::clear_cloexec(child_fd)?;
        parent_std.set_nonblocking(true).map_err(|err| ServerError::SandboxFailure {
            detail: format!("set_nonblocking failed: {err}"),
        })?;
        let ipc_stream = tokio::net::UnixStream::from_std(parent_std).map_err(|err| {
            ServerError::SandboxFailure { detail: format!("tokio IPC stream failed: {err}") }
        })?;
        let mut cmd = Command::new(&self.worker_exe);
        cmd.arg(PDFIUM_WORKER_SUBCOMMAND)
            .env(pdfium_ipc::ENV_PDFIUM_IPC_FD, child_fd.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let child = cmd.spawn().map_err(|err| ServerError::SandboxFailure {
            detail: format!("spawn pdfium worker {} failed: {err}", self.worker_exe.display()),
        })?;
        drop(child_std);
        Ok(ManagedPdfWorker {
            child,
            ipc_stream: Some(ipc_stream),
            completed_tasks: 0,
            last_used: Instant::now(),
        })
    }

    #[cfg(not(unix))]
    fn spawn_worker(&self) -> Result<ManagedPdfWorker, ServerError> {
        Err(ServerError::SandboxFailure {
            detail: format!("non-Unix PDF worker unsupported: {}", self.worker_exe.display()),
        })
    }
}

async fn run_worker_job_task(
    worker: ManagedPdfWorker,
    reused: bool,
    mut job: PendingExecJob,
    mut task_id_seq: u64,
    timeout: Duration,
) -> WorkerTaskDone {
    let initial_file = match open_readonly_container(&job.container_path) {
        Ok(file) => file,
        Err(err) => {
            return WorkerTaskDone {
                worker: Some(worker),
                ipc_tasks_done: 0,
                retry_job: None,
                reply: Some((job.reply, Err(err))),
            };
        }
    };

    let call_res = match tokio::time::timeout(
        timeout,
        run_job_ipc(&worker, &job.container_path, Some(initial_file), job.kind, &mut task_id_seq),
    )
    .await
    {
        Ok(inner) => inner,
        Err(_elapsed) => Err(WorkerCallError::TimedOut),
    };

    match call_res {
        Ok((outcome, ipc_tasks_done)) => WorkerTaskDone {
            worker: Some(worker),
            ipc_tasks_done,
            retry_job: None,
            reply: Some((job.reply, outcome)),
        },
        Err(WorkerCallError::OpenFailed(err)) => WorkerTaskDone {
            worker: Some(worker),
            ipc_tasks_done: 0,
            retry_job: None,
            reply: Some((job.reply, Err(err))),
        },
        Err(WorkerCallError::TimedOut) => {
            kill_and_reap(worker).await;
            WorkerTaskDone {
                worker: None,
                ipc_tasks_done: 0,
                retry_job: None,
                reply: Some((job.reply, Err(ServerError::SandboxTimeout))),
            }
        }
        Err(WorkerCallError::Broken(err)) => {
            kill_and_reap(worker).await;
            if job.attempt == 0 && reused {
                job.attempt = 1;
                WorkerTaskDone {
                    worker: None,
                    ipc_tasks_done: 0,
                    retry_job: Some(job),
                    reply: None,
                }
            } else {
                WorkerTaskDone {
                    worker: None,
                    ipc_tasks_done: 0,
                    retry_job: None,
                    reply: Some((job.reply, Err(err))),
                }
            }
        }
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(ts) => tokio::time::sleep_until(ts).await,
        None => std::future::pending().await,
    }
}

fn open_readonly_container(path: &Path) -> Result<File, ServerError> {
    File::open(path).map_err(|source| ServerError::Io { stage: "open_pdf_container", source })
}

fn map_cover_mime(mime: &str) -> Result<&'static str, ServerError> {
    match mime {
        "image/png" => Ok("image/png"),
        "image/jpeg" => Ok("image/jpeg"),
        "image/webp" => Ok("image/webp"),
        other => Err(ServerError::SandboxFailure {
            detail: format!("unsupported cover mime type: {other}"),
        }),
    }
}

async fn kill_and_reap(mut worker: ManagedPdfWorker) {
    #[cfg(unix)]
    {
        worker.ipc_stream = None;
    }
    if let Err(err) = worker.child.kill().await {
        tracing::warn!(error = %err, "failed to kill pdfium worker");
    }
    if let Err(err) = worker.child.wait().await {
        tracing::warn!(error = %err, "failed to reap pdfium worker");
    }
}

async fn retire_gracefully(mut worker: ManagedPdfWorker) {
    #[cfg(unix)]
    {
        worker.ipc_stream = None;
    }
    match tokio::time::timeout(GRACEFUL_EXIT_TIMEOUT, worker.child.wait()).await {
        Ok(Ok(_status)) => {}
        Ok(Err(err)) => tracing::warn!(error = %err, "failed waiting for retiring pdfium worker"),
        Err(_elapsed) => {
            tracing::warn!("pdfium worker grace exit timed out; forcing SIGKILL");
            kill_and_reap(worker).await;
        }
    }
}

#[cfg(unix)]
async fn exchange_once(
    stream: &tokio::net::UnixStream,
    file: File,
    task_id: u64,
    kind: PdfSandboxTaskKind,
) -> Result<PdfSandboxIpcResponse, WorkerCallError> {
    let req = PdfSandboxIpcRequest { task_id, kind };
    pdfium_ipc::send_request_with_fd(stream, &req, file.as_raw_fd())
        .await
        .map_err(WorkerCallError::Broken)?;
    drop(file);
    let resp = pdfium_ipc::recv_response(stream).await.map_err(WorkerCallError::Broken)?;
    let resp_id = match &resp {
        PdfSandboxIpcResponse::Validated { task_id, .. }
        | PdfSandboxIpcResponse::CoverRendered { task_id, .. }
        | PdfSandboxIpcResponse::CorruptBook { task_id, .. }
        | PdfSandboxIpcResponse::PolicyRejected { task_id, .. } => *task_id,
    };
    if resp_id != task_id {
        return Err(WorkerCallError::Broken(ServerError::SandboxFailure {
            detail: format!("IPC task_id mismatch: expected {task_id}, got {resp_id}"),
        }));
    }
    Ok(resp)
}

#[cfg(unix)]
async fn run_job_ipc(
    worker: &ManagedPdfWorker,
    container_path: &Path,
    initial_file: Option<File>,
    kind: PdfSandboxTaskKind,
    next_task_id: &mut u64,
) -> Result<(Result<PdfValidationResult, ServerError>, usize), WorkerCallError> {
    let Some(stream) = worker.ipc_stream.as_ref() else {
        return Err(WorkerCallError::Broken(ServerError::SandboxFailure {
            detail: "missing worker IPC stream".to_owned(),
        }));
    };
    let file = match initial_file {
        Some(f) => f,
        None => open_readonly_container(container_path).map_err(WorkerCallError::OpenFailed)?,
    };
    let tid = *next_task_id;
    *next_task_id = next_task_id.wrapping_add(1);
    match (kind, exchange_once(stream, file, tid, kind).await?) {
        (_, PdfSandboxIpcResponse::CorruptBook { detail, .. }) => {
            Ok((Err(ServerError::CasCorruptBook { detail }), 1))
        }
        (_, PdfSandboxIpcResponse::PolicyRejected { detail, .. }) => {
            Ok((Err(ServerError::CasPolicyRejected { detail }), 1))
        }
        (
            PdfSandboxTaskKind::ValidateAndExtractMetadata,
            PdfSandboxIpcResponse::Validated { page_count, .. },
        ) => Ok((Ok(PdfValidationResult { page_count, cover_bytes: None }), 1)),
        (
            PdfSandboxTaskKind::RenderCover { .. },
            PdfSandboxIpcResponse::CoverRendered { cover_bytes, mime_type, .. },
        ) => {
            let static_mime = map_cover_mime(&mime_type).map_err(WorkerCallError::Broken)?;
            let meta_file =
                open_readonly_container(container_path).map_err(WorkerCallError::OpenFailed)?;
            let meta_tid = *next_task_id;
            *next_task_id = next_task_id.wrapping_add(1);
            match exchange_once(
                stream,
                meta_file,
                meta_tid,
                PdfSandboxTaskKind::ValidateAndExtractMetadata,
            )
            .await?
            {
                PdfSandboxIpcResponse::Validated { page_count, .. } => Ok((
                    Ok(PdfValidationResult { page_count, cover_bytes: Some((cover_bytes, static_mime)) }),
                    2,
                )),
                PdfSandboxIpcResponse::CorruptBook { detail, .. } => {
                    Ok((Err(ServerError::CasCorruptBook { detail }), 2))
                }
                PdfSandboxIpcResponse::PolicyRejected { detail, .. } => {
                    Ok((Err(ServerError::CasPolicyRejected { detail }), 2))
                }
                PdfSandboxIpcResponse::CoverRendered { .. } => {
                    Err(WorkerCallError::Broken(ServerError::SandboxFailure {
                        detail: "unexpected CoverRendered for metadata validation".to_owned(),
                    }))
                }
            }
        }
        _ => Err(WorkerCallError::Broken(ServerError::SandboxFailure {
            detail: "mismatched IPC response variant".to_owned(),
        })),
    }
}

#[cfg(not(unix))]
async fn run_job_ipc(
    _worker: &ManagedPdfWorker,
    _container_path: &Path,
    _initial_file: Option<File>,
    _kind: PdfSandboxTaskKind,
    _next_task_id: &mut u64,
) -> Result<(Result<PdfValidationResult, ServerError>, usize), WorkerCallError> {
    Err(WorkerCallError::Broken(ServerError::SandboxFailure {
        detail: "non-Unix PDF sandbox IPC unsupported".to_owned(),
    }))
}

impl PdfiumProcessPool {
    async fn dispatch<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<T>) -> PdfSandboxJob,
    ) -> Result<T, ServerError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(build(reply))
            .await
            .map_err(|_| ServerError::ActorChannelClosed { actor: SUPERVISOR_ACTOR })?;
        rx.await.map_err(|_| ServerError::ActorChannelClosed { actor: SUPERVISOR_ACTOR })
    }

    /// Dispatches a PDF structural validation and metadata extraction job to the isolated pool.
    pub async fn validate_and_extract(
        &self,
        container_path: PathBuf,
    ) -> Result<PdfValidationResult, ServerError> {
        self.dispatch(|reply| PdfSandboxJob::Execute {
            container_path,
            kind: PdfSandboxTaskKind::ValidateAndExtractMetadata,
            reply,
        })
        .await?
    }

    /// Dispatches a bounded PDF cover rendering job to the isolated pool.
    pub async fn render_cover(
        &self,
        container_path: PathBuf,
        max_width: u32,
        max_height: u32,
    ) -> Result<PdfValidationResult, ServerError> {
        self.dispatch(|reply| PdfSandboxJob::Execute {
            container_path,
            kind: PdfSandboxTaskKind::RenderCover { max_width, max_height },
            reply,
        })
        .await?
    }

    /// Gracefully terminates all managed worker children and stops the supervisor loop.
    pub async fn shutdown(&self) -> Result<(), ServerError> {
        self.dispatch(|reply| PdfSandboxJob::Shutdown { reply }).await
    }
}
