//! Host-managed asynchronous background process runner (`process.run`, `process.read`,
//! `process.list`, `process.stop`).
//!
//! Runs long shell commands or streaming line monitors in isolated process groups with scrubbed
//! environments, redacts captured output, spools bounded logs on disk, notifies a host-supplied
//! [`BgProcessWakeSink`] on completion/timeout/monitor events, and tears down cleanly on
//! `process.stop`, thread stop/delete, and host shutdown.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use goat2_contracts::{BackgroundProcessSummary, ThreadId};
use goat2_engine_api::now_rfc3339;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use goat2_host_kit::process_bg::{
    BgProcessStatus, DEFAULT_READ_OUTPUT_BYTES, HeadTailBuffer, MAX_GLOBAL_RUNNING_PROCESSES,
    MAX_RECENT_ENDED_PER_THREAD, MAX_RUNNING_PER_THREAD, MonitorMatcher, ProcessMode,
    ProcessWakeMode, clamp_read_tail_bytes, clamp_timeout_ms, clamp_wait_ms, fit_output,
    normalize_label, should_scrub_env_key,
};
use serde::Serialize;
use tokio::sync::{Notify, mpsc, oneshot};

#[path = "bg_process_supervisor.rs"]
mod supervisor;

#[path = "bg_process_fenced.rs"]
mod fenced;

use supervisor::{SuperviseArgs, pump_stream, run_monitor_coalescer, supervise_process};

#[cfg(windows)]
pub(super) type PlatformJob = std::os::windows::io::OwnedHandle;
#[cfg(not(windows))]
pub(super) type PlatformJob = ();

/// Graceful stop grace period before escalating to SIGKILL on Unix.
pub(super) const STOP_GRACE: Duration = Duration::from_secs(2);

/// Boxed future returned by [`BgProcessWakeSink::deliver_wake`].
pub type WakeFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// Host callback bridge delivering durable thread wakes and card overlay refreshes.
pub trait BgProcessWakeSink: Send + Sync + 'static {
    fn deliver_wake(
        &self,
        thread_id: ThreadId,
        wake_id: String,
        text: String,
        wake_mode: ProcessWakeMode,
    ) -> WakeFuture;

    fn notify_changed(&self, thread_id: &ThreadId);
}

/// Public snapshot of one host-managed background process.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BgProcessSnapshot {
    pub process_id: String,
    pub thread_id: ThreadId,
    pub label: String,
    pub cwd: String,
    pub mode: ProcessMode,
    pub status: BgProcessStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_path: Option<String>,
    pub output_bytes: u64,
    pub omitted_bytes: u64,
    pub monitor_wakes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

/// Parameters for launching one background process on the local host.
#[derive(Debug, Clone)]
pub struct BgProcessStartParams {
    pub thread_id: ThreadId,
    pub data_dir: PathBuf,
    pub command: String,
    pub cwd: PathBuf,
    pub label: Option<String>,
    pub wait_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub mode: ProcessMode,
    pub match_pattern: Option<String>,
    pub wake_mode: ProcessWakeMode,
    pub client_request_id: String,
}

/// Error returned when launching or managing a background process fails.
#[derive(Debug, Clone)]
pub struct BgProcessError {
    pub code: &'static str,
    pub message: String,
}

impl BgProcessError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

pub(super) fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub(super) struct ProcessState {
    pub(super) status: BgProcessStatus,
    pub(super) exit_code: Option<i32>,
    pub(super) ended_at: Option<String>,
    pub(super) ended_instant: Option<Instant>,
    pub(super) buffer: HeadTailBuffer,
    pub(super) monitor_wakes: usize,
    pub(super) suppress_wake: bool,
    pub(super) inline_waiter_active: bool,
    pub(super) inline_claimed: bool,
}

pub(super) struct ProcessEntry {
    pub(super) process_id: String,
    pub(super) thread_id: ThreadId,
    pub(super) label: String,
    pub(super) cwd: String,
    pub(super) mode: ProcessMode,
    pub(super) started_at: String,
    pub(super) started_instant: Instant,
    pub(super) log_path: Option<PathBuf>,
    pub(super) state: Mutex<ProcessState>,
    pub(super) exited: Notify,
    pub(super) inline_waiter_done: Notify,
    pub(super) stop_tx: Mutex<Option<oneshot::Sender<()>>>,
    pub(super) stopped_flag: AtomicBool,
    pub(super) pid_reservation: Mutex<Option<goat2_host_kit::pid_wake_guard::PidWakeReservation>>,
}

impl ProcessEntry {
    fn snapshot(&self, include_output: bool, tail_bytes: Option<usize>) -> BgProcessSnapshot {
        let guard = lock_or_recover(&self.state);
        self.snapshot_locked(&guard, include_output, tail_bytes)
    }

    fn snapshot_locked(
        &self,
        guard: &ProcessState,
        include_output: bool,
        tail_bytes: Option<usize>,
    ) -> BgProcessSnapshot {
        let duration_ms = guard
            .ended_instant
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started_instant)
            .as_millis() as u64;
        let mut omitted_bytes = guard.buffer.omitted_bytes();
        let output = include_output.then(|| {
            let redacted = goat2_secret_redaction::redact_text(&guard.buffer.render());
            match tail_bytes {
                Some(cap) => tail_utf8_bytes(&redacted, clamp_read_tail_bytes(Some(cap))),
                None => {
                    let (shown, omitted) =
                        fit_output(&redacted, DEFAULT_READ_OUTPUT_BYTES, omitted_bytes);
                    omitted_bytes = omitted;
                    shown
                }
            }
        });
        BgProcessSnapshot {
            process_id: self.process_id.clone(),
            thread_id: self.thread_id.clone(),
            label: self.label.clone(),
            cwd: self.cwd.clone(),
            mode: self.mode,
            status: guard.status,
            exit_code: guard.exit_code,
            started_at: self.started_at.clone(),
            ended_at: guard.ended_at.clone(),
            duration_ms,
            log_path: self.log_path.as_ref().map(|p| p.display().to_string()),
            output_bytes: guard.buffer.total_bytes(),
            omitted_bytes,
            monitor_wakes: guard.monitor_wakes,
            output,
        }
    }

    fn is_running(&self) -> bool {
        lock_or_recover(&self.state).status == BgProcessStatus::Running
    }
}

enum IdempotencySlot {
    InFlight(Arc<Notify>),
    Ready(String),
}

#[derive(Default)]
struct Registry {
    entries: HashMap<String, Arc<ProcessEntry>>,
    by_thread: HashMap<ThreadId, VecDeque<String>>,
    idempotency: HashMap<(ThreadId, String), IdempotencySlot>,
    reserved_global: usize,
    reserved_by_thread: HashMap<ThreadId, usize>,
}

/// Releases reserved idempotency & capacity slots if spawning fails or is cancelled before commit.
struct StartReservationGuard<'a> {
    registry: &'a Mutex<Registry>,
    thread_id: ThreadId,
    key: (ThreadId, String),
    notify: Arc<Notify>,
    committed: bool,
}

impl Drop for StartReservationGuard<'_> {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut reg = lock_or_recover(self.registry);
        if matches!(
            reg.idempotency.get(&self.key),
            Some(IdempotencySlot::InFlight(_))
        ) {
            reg.idempotency.remove(&self.key);
        }
        reg.reserved_global = reg.reserved_global.saturating_sub(1);
        if let Some(count) = reg.reserved_by_thread.get_mut(&self.thread_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                reg.reserved_by_thread.remove(&self.thread_id);
            }
        }
        drop(reg);
        self.notify.notify_waiters();
    }
}

/// Guarantees `supervise_process` is never stuck waiting if `start()` is dropped during `waitMs`.
struct InlineWaiterGuard<'a> {
    entry: &'a ProcessEntry,
    active: bool,
}

impl Drop for InlineWaiterGuard<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut state = lock_or_recover(&self.entry.state);
        state.inline_waiter_active = false;
        drop(state);
        self.entry.inline_waiter_done.notify_waiters();
    }
}

/// Host-wide registry and supervisor for background processes.
#[derive(Default)]
pub struct BgProcessManager {
    registry: Mutex<Registry>,
    /// Starts that wait for the launcher of the Vault fence. Taken alone or inside `registry`.
    starting: Mutex<Vec<Arc<fenced::Starting>>>,
}

impl BgProcessManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Launch a background process for `params.thread_id`, optionally waiting up to `waitMs`
    /// before returning so short commands return inline without a follow-up wake.
    pub async fn start(
        &self,
        sink: Arc<dyn BgProcessWakeSink>,
        params: BgProcessStartParams,
    ) -> Result<BgProcessSnapshot, BgProcessError> {
        let command_trimmed = params.command.trim();
        if command_trimmed.is_empty() {
            return Err(BgProcessError::new(
                "invalid_params",
                "command must not be empty",
            ));
        }
        let client_req_id = params.client_request_id.trim().to_owned();
        if client_req_id.is_empty() {
            return Err(BgProcessError::new(
                "invalid_params",
                "clientRequestId must not be empty",
            ));
        }
        if !params.cwd.is_dir() {
            return Err(BgProcessError::new(
                "invalid_params",
                format!(
                    "cwd does not exist or is not a directory: {}",
                    params.cwd.display()
                ),
            ));
        }

        enum ReserveStep {
            Existing(Box<BgProcessSnapshot>),
            Wait(Arc<Notify>),
            Acquired(Arc<Notify>),
        }

        let idem_key = (params.thread_id.clone(), client_req_id.clone());
        let mut reservation = loop {
            let step = {
                let mut reg = lock_or_recover(&self.registry);
                match reg.idempotency.get(&idem_key) {
                    Some(IdempotencySlot::Ready(existing_id)) => {
                        if let Some(entry) = reg.entries.get(existing_id) {
                            Ok(ReserveStep::Existing(Box::new(entry.snapshot(true, None))))
                        } else {
                            reg.idempotency.remove(&idem_key);
                            reserve_capacity_and_key(&mut reg, &params.thread_id, &idem_key)
                                .map(ReserveStep::Acquired)
                        }
                    }
                    Some(IdempotencySlot::InFlight(notify)) => {
                        Ok(ReserveStep::Wait(Arc::clone(notify)))
                    }
                    None => reserve_capacity_and_key(&mut reg, &params.thread_id, &idem_key)
                        .map(ReserveStep::Acquired),
                }
            }?;
            match step {
                ReserveStep::Existing(snapshot) => return Ok(*snapshot),
                ReserveStep::Wait(notify) => {
                    let notified = notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    let still_in_flight = matches!(
                        lock_or_recover(&self.registry).idempotency.get(&idem_key),
                        Some(IdempotencySlot::InFlight(n)) if Arc::ptr_eq(n, &notify)
                    );
                    if still_in_flight {
                        notified.await;
                    }
                }
                ReserveStep::Acquired(notify) => {
                    break StartReservationGuard {
                        registry: &self.registry,
                        thread_id: params.thread_id.clone(),
                        key: idem_key.clone(),
                        notify,
                        committed: false,
                    };
                }
            }
        };

        let wait_ms = clamp_wait_ms(params.wait_ms);
        let timeout_ms = clamp_timeout_ms(params.mode, params.timeout_ms);
        let redacted_label = params
            .label
            .as_deref()
            .map(goat2_secret_redaction::redact_text);
        let redacted_command = goat2_secret_redaction::redact_text(command_trimmed);
        let label = normalize_label(redacted_label.as_deref(), &redacted_command);
        let process_id = format!("proc_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let log_path = prepare_log_path(&params.data_dir, &params.thread_id, &process_id);
        // Open spool file BEFORE spawning the OS child so there is zero `.await` between
        // spawn, registry commit, and supervisor installation (cancel-safe).
        let spool = match log_path.as_ref() {
            Some(path) => tokio::fs::File::create(path)
                .await
                .ok()
                .map(|f| Arc::new(tokio::sync::Mutex::new((f, 0u64)))),
            None => None,
        };

        let spawn_failed = |err: std::io::Error| {
            BgProcessError::new("spawn_failed", format!("failed to spawn process: {err}"))
        };
        let starting = self.begin_start(&params.thread_id);
        let request = goat2_host_kit::fenced_start::work_request(&params.cwd)
            .await
            .map_err(|err| {
                goat2_host_kit::fenced_start::log_refusal("process.run", &err);
                spawn_failed(err)
            })?;
        let is_fenced = request.is_some();
        let mut child = match request {
            // Cancel-safe too: dropping the wait ends the launcher, and nothing waits after it.
            Some(request) => {
                fenced::spawn(request, command_trimmed, &params.cwd, &starting.starting).await?
            }
            None => {
                let mut cmd = build_shell_command(command_trimmed, &params.cwd);
                spawn_locked(|| cmd.spawn()).map_err(spawn_failed)?
            }
        };
        #[cfg(windows)]
        let platform_job: Option<PlatformJob> = {
            let job = goat2_engine_api::windows_job::own(&child).map_err(|err| {
                let _ = child.start_kill();
                BgProcessError::new(
                    "spawn_failed",
                    format!("failed to assign job object: {err}"),
                )
            })?;
            if let Err(err) = goat2_engine_api::windows_job::resume_suspended(&child) {
                drop(job);
                let _ = child.start_kill();
                return Err(BgProcessError::new(
                    "spawn_failed",
                    format!("failed to resume child: {err}"),
                ));
            }
            Some(job)
        };
        #[cfg(not(windows))]
        let platform_job: Option<PlatformJob> = None;

        let child_pid = child.id();
        let mut group = goat2_engine_api::GroupGuard::new(child_pid.filter(|_| is_fenced));
        let started_at = now_rfc3339();
        let pid_reservation = child_pid.and_then(|pid| {
            let wake_epoch = goat2_host_kit::sleep_monitor::global_sleep_event_bus().wake_epoch();
            // Only reserve a wake-verified PID identity when the OS supports live kernel start-time
            // probing (Linux/macOS/Windows) so unsupported platforms never suffer synthetic false
            // positives after sleep/wake.
            let identity = goat2_host_kit::pid_wake_guard::probe_live_process_identity(pid)?;
            goat2_host_kit::pid_wake_guard::PidWakeReservation::reserve_live(
                pid, identity, wake_epoch,
            )
            .ok()
        });
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let (stop_tx, stop_rx) = oneshot::channel();
        let entry = Arc::new(ProcessEntry {
            process_id: process_id.clone(),
            thread_id: params.thread_id.clone(),
            label: label.clone(),
            cwd: params.cwd.display().to_string(),
            mode: params.mode,
            started_at,
            started_instant: Instant::now(),
            log_path: log_path.clone(),
            state: Mutex::new(ProcessState {
                status: BgProcessStatus::Running,
                exit_code: None,
                ended_at: None,
                ended_instant: None,
                buffer: HeadTailBuffer::default(),
                monitor_wakes: 0,
                suppress_wake: false,
                inline_waiter_active: wait_ms > 0,
                inline_claimed: false,
            }),
            exited: Notify::new(),
            inline_waiter_done: Notify::new(),
            stop_tx: Mutex::new(Some(stop_tx)),
            stopped_flag: AtomicBool::new(false),
            pid_reservation: Mutex::new(pid_reservation),
        });

        {
            let mut reg = lock_or_recover(&self.registry);
            // Asked under the lock a stop takes, so that it finds either the start or the process.
            if is_fenced && starting.starting.is_stopped() {
                drop(reg);
                return Err(fenced::stopped_while_starting());
            }
            group.disarm();
            reg.entries.insert(process_id.clone(), Arc::clone(&entry));
            reg.idempotency
                .insert(idem_key, IdempotencySlot::Ready(process_id.clone()));
            let queue = reg.by_thread.entry(params.thread_id.clone()).or_default();
            queue.push_back(process_id.clone());
            reg.reserved_global = reg.reserved_global.saturating_sub(1);
            if let Some(count) = reg.reserved_by_thread.get_mut(&params.thread_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    reg.reserved_by_thread.remove(&params.thread_id);
                }
            }
            prune_ended_entries(&mut reg, &params.thread_id);
            reservation.committed = true;
        }
        drop(starting);
        reservation.notify.notify_waiters();

        // Snapshot initial Running state before launching the supervisor so `waitMs == 0`
        // returns `Running` consistently while the supervisor owns the completion wake.
        let initial_snapshot = entry.snapshot(true, None);

        let (monitor_tx, monitor_handle) = if params.mode == ProcessMode::Monitor {
            let (tx, rx) = mpsc::channel::<String>(256);
            let sink_clone = Arc::clone(&sink);
            let entry_clone = Arc::clone(&entry);
            let wake_mode = params.wake_mode;
            let handle = tokio::spawn(run_monitor_coalescer(
                sink_clone,
                entry_clone,
                rx,
                wake_mode,
            ));
            (Some(tx), Some(handle))
        } else {
            (None, None)
        };

        let matcher = Arc::new(MonitorMatcher::new(params.match_pattern));
        let stdout_task = stdout.map(|out| {
            tokio::spawn(pump_stream(
                out,
                Arc::clone(&entry),
                spool.clone(),
                monitor_tx.clone(),
                Arc::clone(&matcher),
            ))
        });
        let stderr_task = stderr.map(|err| {
            tokio::spawn(pump_stream(
                err,
                Arc::clone(&entry),
                spool.clone(),
                None,
                Arc::clone(&matcher),
            ))
        });
        drop(monitor_tx);
        // Only the tasks hold the log from here, so it is closed when they end.
        drop(spool);

        let sup_sink = Arc::clone(&sink);
        let sup_entry = Arc::clone(&entry);
        let wake_mode = params.wake_mode;
        tokio::spawn(async move {
            supervise_process(SuperviseArgs {
                sink: sup_sink,
                entry: sup_entry,
                child,
                child_pid,
                platform_job,
                timeout: Duration::from_millis(timeout_ms),
                stop_rx,
                stdout_task,
                stderr_task,
                monitor_handle,
                wake_mode,
            })
            .await;
        });

        let result_snapshot = if wait_ms > 0 {
            let mut inline_guard = InlineWaiterGuard {
                entry: &entry,
                active: true,
            };
            let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
            let snap = loop {
                let notified = entry.exited.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let mut state = lock_or_recover(&entry.state);
                    if state.status.is_terminal() {
                        state.inline_claimed = true;
                        state.suppress_wake = true;
                        state.inline_waiter_active = false;
                        inline_guard.active = false;
                        break entry.snapshot_locked(&state, true, None);
                    }
                }
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    let mut state = lock_or_recover(&entry.state);
                    if state.status.is_terminal() {
                        state.inline_claimed = true;
                        state.suppress_wake = true;
                    }
                    state.inline_waiter_active = false;
                    inline_guard.active = false;
                    break entry.snapshot_locked(&state, true, None);
                }
                let _ = tokio::time::timeout(remaining, notified).await;
            };
            entry.inline_waiter_done.notify_waiters();
            snap
        } else {
            initial_snapshot
        };

        sink.notify_changed(&params.thread_id);

        Ok(result_snapshot)
    }

    /// Read status and redacted output for one process belonging to `thread_id`: the output's end with
    /// `tail_bytes`, its start and end without.
    pub fn read(
        &self,
        thread_id: &ThreadId,
        process_id: &str,
        tail_bytes: Option<usize>,
    ) -> Result<BgProcessSnapshot, BgProcessError> {
        let entry = self.find_owned(thread_id, process_id)?;
        Ok(entry.snapshot(true, tail_bytes))
    }

    /// List processes belonging to `thread_id`.
    pub fn list(&self, thread_id: &ThreadId, include_ended: bool) -> Vec<BgProcessSnapshot> {
        let reg = lock_or_recover(&self.registry);
        let Some(ids) = reg.by_thread.get(thread_id) else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| reg.entries.get(id))
            .filter(|e| include_ended || e.is_running())
            .map(|e| e.snapshot(false, None))
            .collect()
    }

    /// Lightweight summaries of currently running background processes for `ThreadCard`.
    pub fn active_summaries(&self, thread_id: &ThreadId) -> Vec<BackgroundProcessSummary> {
        let reg = lock_or_recover(&self.registry);
        let Some(ids) = reg.by_thread.get(thread_id) else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| reg.entries.get(id))
            .filter(|e| e.is_running())
            .map(|e| BackgroundProcessSummary {
                process_id: e.process_id.clone(),
                label: e.label.clone(),
                mode: e.mode.as_str().to_owned(),
                started_at: e.started_at.clone(),
            })
            .collect()
    }

    /// Explicitly stop a single process belonging to `thread_id`.
    pub async fn stop(
        &self,
        sink: &dyn BgProcessWakeSink,
        thread_id: &ThreadId,
        process_id: &str,
    ) -> Result<BgProcessSnapshot, BgProcessError> {
        let entry = self.find_owned(thread_id, process_id)?;
        stop_entry(&entry).await;
        sink.notify_changed(thread_id);
        Ok(entry.snapshot(true, None))
    }

    /// Stop every running background process owned by `thread_id` (on Stop / Delete / Settle).
    pub async fn end_thread(&self, thread_id: &ThreadId) -> usize {
        let running: Vec<Arc<ProcessEntry>> = {
            let reg = lock_or_recover(&self.registry);
            self.stop_starting(Some(thread_id));
            reg.by_thread
                .get(thread_id)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| reg.entries.get(id))
                        .filter(|e| e.is_running())
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };
        let count = running.len();
        let mut stops = tokio::task::JoinSet::new();
        for entry in running {
            stops.spawn(async move {
                stop_entry(&entry).await;
            });
        }
        while stops.join_next().await.is_some() {}
        {
            let mut reg = lock_or_recover(&self.registry);
            prune_ended_entries(&mut reg, thread_id);
        }
        count
    }

    /// Stop every running background process across the host (called on `Host::shutdown`).
    pub async fn shutdown_all(&self) {
        let running: Vec<Arc<ProcessEntry>> = {
            let reg = lock_or_recover(&self.registry);
            self.stop_starting(None);
            reg.entries
                .values()
                .filter(|e| e.is_running())
                .cloned()
                .collect()
        };
        let mut stops = tokio::task::JoinSet::new();
        for entry in running {
            stops.spawn(async move {
                stop_entry(&entry).await;
            });
        }
        while stops.join_next().await.is_some() {}
    }

    fn find_owned(
        &self,
        thread_id: &ThreadId,
        process_id: &str,
    ) -> Result<Arc<ProcessEntry>, BgProcessError> {
        let reg = lock_or_recover(&self.registry);
        let entry = reg.entries.get(process_id).ok_or_else(|| {
            BgProcessError::new(
                "not_found",
                format!("background process not found: {process_id}"),
            )
        })?;
        if &entry.thread_id != thread_id {
            return Err(BgProcessError::new(
                "not_authorized",
                "background process belongs to another thread",
            ));
        }
        Ok(Arc::clone(entry))
    }
}

async fn stop_entry(entry: &Arc<ProcessEntry>) {
    entry.stopped_flag.store(true, Ordering::SeqCst);
    {
        let mut state = lock_or_recover(&entry.state);
        state.suppress_wake = true;
    }
    let tx = lock_or_recover(&entry.stop_tx).take();
    if let Some(tx) = tx {
        let _ = tx.send(());
    }
    let notified = entry.exited.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if entry.is_running() {
        let _ = tokio::time::timeout(STOP_GRACE + Duration::from_secs(3), notified).await;
    }
}

fn reserve_capacity_and_key(
    reg: &mut Registry,
    thread_id: &ThreadId,
    idem_key: &(ThreadId, String),
) -> Result<Arc<Notify>, BgProcessError> {
    let thread_running = reg
        .by_thread
        .get(thread_id)
        .map(|ids| {
            ids.iter()
                .filter_map(|id| reg.entries.get(id))
                .filter(|e| e.is_running())
                .count()
        })
        .unwrap_or(0)
        + reg.reserved_by_thread.get(thread_id).copied().unwrap_or(0);
    if thread_running >= MAX_RUNNING_PER_THREAD {
        return Err(BgProcessError::new(
            "limit_reached",
            format!(
                "thread already has {thread_running} running background processes (max {MAX_RUNNING_PER_THREAD}); stop or wait for one first"
            ),
        ));
    }
    let global_running =
        reg.entries.values().filter(|e| e.is_running()).count() + reg.reserved_global;
    if global_running >= MAX_GLOBAL_RUNNING_PROCESSES {
        return Err(BgProcessError::new(
            "limit_reached",
            format!(
                "host already has {global_running} running background processes (max {MAX_GLOBAL_RUNNING_PROCESSES}); stop or wait for one first"
            ),
        ));
    }
    let notify = Arc::new(Notify::new());
    reg.idempotency.insert(
        idem_key.clone(),
        IdempotencySlot::InFlight(Arc::clone(&notify)),
    );
    reg.reserved_global += 1;
    *reg.reserved_by_thread.entry(thread_id.clone()).or_default() += 1;
    Ok(notify)
}

fn build_shell_command(command: &str, cwd: &Path) -> tokio::process::Command {
    #[cfg(unix)]
    let mut cmd = {
        let mut c = tokio::process::Command::new("/bin/sh");
        c.arg("-c").arg(command);
        // Uses posix_spawnattr_setpgroup on macOS (no pre_exec / fork).
        c.process_group(0);
        c.no_console_window();
        c
    };

    #[cfg(windows)]
    let mut cmd = {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c.no_console_window_with(CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED);
        c
    };

    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let kept_env = child_env();
    cmd.env_clear();
    for (k, v) in kept_env {
        cmd.env(k, v);
    }
    cmd
}

/// What a background process gets of this host's environment.
fn child_env() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    std::env::vars_os()
        .filter(|(k, _)| !should_scrub_env_key(&k.to_string_lossy()))
        .collect()
}

fn prepare_log_path(data_dir: &Path, thread_id: &ThreadId, process_id: &str) -> Option<PathBuf> {
    let dir = data_dir
        .join("threads")
        .join(thread_id.as_str())
        .join("bg-processes");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(format!("{process_id}.log")))
}

/// Maximum ended background process entries retained across all threads host-wide so finished
/// threads cannot accumulate unbounded 64 KiB `HeadTailBuffer`s over a long host uptime.
const MAX_GLOBAL_ENDED_ENTRIES: usize = 256;

fn prune_ended_entries(reg: &mut Registry, thread_id: &ThreadId) {
    let mut removed_ids = Vec::new();
    if let Some(ids) = reg.by_thread.get_mut(thread_id) {
        let mut ended_indices = Vec::new();
        for (idx, id) in ids.iter().enumerate() {
            if reg.entries.get(id).is_some_and(|e| !e.is_running()) {
                ended_indices.push(idx);
            }
        }
        let excess = ended_indices
            .len()
            .saturating_sub(MAX_RECENT_ENDED_PER_THREAD);
        for &idx in ended_indices.iter().take(excess).rev() {
            if let Some(id) = ids.remove(idx) {
                removed_ids.push(id);
            }
        }
    }
    for id in &removed_ids {
        reg.entries.remove(id);
    }

    // Enforce global ended-entry ceiling across all threads (oldest ended first).
    let mut all_ended: Vec<(Option<Instant>, String, ThreadId)> = reg
        .entries
        .iter()
        .filter(|(_, e)| !e.is_running())
        .map(|(id, e)| {
            let ended_at = lock_or_recover(&e.state).ended_instant;
            (ended_at, id.clone(), e.thread_id.clone())
        })
        .collect();
    let global_excess = all_ended.len().saturating_sub(MAX_GLOBAL_ENDED_ENTRIES);
    if global_excess > 0 {
        all_ended.sort_by_key(|(at, _, _)| *at);
        for (_, id, tid) in all_ended.into_iter().take(global_excess) {
            reg.entries.remove(&id);
            if let Some(ids) = reg.by_thread.get_mut(&tid) {
                ids.retain(|x| x != &id);
                if ids.is_empty() {
                    reg.by_thread.remove(&tid);
                }
            }
            removed_ids.push(id);
        }
    }

    if !removed_ids.is_empty() {
        let removed_set: std::collections::HashSet<&str> =
            removed_ids.iter().map(String::as_str).collect();
        reg.idempotency.retain(|_, v| match v {
            IdempotencySlot::Ready(id) => !removed_set.contains(id.as_str()),
            IdempotencySlot::InFlight(_) => true,
        });
    }
}

pub(super) fn head_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn tail_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut start = s.len().saturating_sub(max_bytes);
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_owned()
}

#[cfg(test)]
#[path = "bg_process_log_tests.rs"]
mod log_tests;

// Every test drives a Unix shell (sh -c, signals, process groups): on Windows the module would only leave its imports
// and helpers unused, which Windows cross-lint (-D warnings) refuses.
#[cfg(all(test, unix))]
#[path = "bg_process_tests.rs"]
mod tests;
