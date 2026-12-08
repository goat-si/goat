//! One isolated screen/code-cell process. The caller owns its thread and turn lifecycle.
use serde_json::{Value, json};
#[cfg(not(windows))]
use std::process::Stdio;
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(not(windows))]
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{Semaphore, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

mod bindings;
mod call_log;
mod code_reply;
mod cursor_call;
mod replies;
mod wire;
mod write_task;
pub(super) use self::bindings::Bindings;
use self::bindings::*;
use self::call_log::*;
use self::code_reply::*;
use self::cursor_call::*;
use self::replies::*;
use self::wire::*;
use self::write_task::*;

const FRAME_LIMIT: u64 = 1024 * 1024;
const RESULT_WRAPPER_BYTES: usize = r#"{"v":}"#.len();
const CODE_TRUNCATED_PREVIEW_MAX_BYTES: usize = 4096;
const CODE_CURSOR_KEYS: &[&str] = &[
    "nextCursor",
    "nextTextOffset",
    "nextOffset",
    "nextBefore",
    "afterSequence",
    "cursor",
];
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const BACKSTOP: Duration = Duration::from_secs(2);
const NEEDS_HUMAN_ABORT_WAIT: Duration = Duration::from_millis(500);
const MAX_WINDOWS_OPENED: usize = 64;

#[cfg(unix)]
pub(super) async fn spawn_retry<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut attempts = 0u64;
    loop {
        match spawn() {
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
            }
            result => return result,
        }
    }
}

/// The app engine's refusal while computer-use permission waits for the person (P3-U G36).
pub const PERMISSION_PENDING: &str = "computer_use_permission_pending";

#[derive(Debug, thiserror::Error)]
pub enum ChildError {
    #[error("screen child I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("screen child sent an invalid frame")]
    Protocol,
    #[error("screen child deadline expired")]
    Deadline,
    #[error("screen child startup stopped")]
    StartupStopped,
}

/// Output of running a single cell on a `ScreenChild`.
#[derive(Debug)]
pub struct ChildRunOutput {
    pub frame: Value,
    pub needs_human: Option<Box<super::goat_port::CellNeedsHumanAbort>>,
    pub unknown_outcome: Option<(u32, String)>,
    pub poisoned: bool,
}

/// A booted child, killed when dropped. Only one cell may run at a time.
pub struct ScreenChild {
    #[cfg(not(windows))]
    child: Child,
    #[cfg(not(windows))]
    input: ChildStdin,
    #[cfg(not(windows))]
    output: BufReader<ChildStdout>,
    #[cfg(windows)]
    process: super::win_sandbox::platform::OwnedHandle,
    #[cfg(windows)]
    job: super::win_sandbox::platform::WinJobGuard,
    #[cfg(windows)]
    input: tokio::fs::File,
    #[cfg(windows)]
    output: BufReader<tokio::fs::File>,
    site_notes: Option<Arc<super::site_notes::SiteNotesStore>>,
    phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
}

/// Per-run secret-vault policy enforced structurally at the host screen-cell dispatch boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecretVaultPolicy {
    /// Normal authenticated agent turns: allow host-managed secret requests when configured.
    #[default]
    Allowed,
    /// Direct CLI REPL sessions: refuse all secret-vault autofill calls regardless of global
    /// `SecretRequests` state or guest property obfuscation.
    Disabled {
        /// Hands-free delegation guidance returned in `error.nextStep`.
        next_step: &'static str,
    },
}

pub struct CellRequest<'a> {
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub cell_id: &'a str,
    pub code: &'a str,
    pub reset: bool,
    pub limits: Value,
    pub wall_ms: u64,
    pub mode: super::goat_port::CellMode,
    pub code_ctx: Option<super::goat_port::CodeCellRunContext>,
    pub binding_hints: &'a super::ScreenBindingHints,
    pub upload_roots: &'a [PathBuf],
    /// The end of the Pool brain permit the cell runs under (GOAT2_POOL=1, the Pool's main bot), on
    /// the monotonic clock and as wall-clock milliseconds: the cell's own deadline is no later,
    /// counted from when it really starts (after any wait for a slot or a child), and every call
    /// after it is refused unsent. None when not gated.
    pub brain_deadline: Option<(std::time::Instant, u64)>,
}

/// The packaged helper sits next to the host executable.
pub fn helper_path() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name(format!("goat2-screen-cell{}", std::env::consts::EXE_SUFFIX)))
}

#[derive(Clone)]
pub(super) struct EmergencyStopWatch {
    pub(super) state:
        Option<tokio::sync::watch::Receiver<goat2_contracts::ComputerUseControlState>>,
    pub(super) generation: tokio::sync::watch::Receiver<u64>,
}

impl ScreenChild {
    pub async fn spawn(path: &Path) -> Result<Self, ChildError> {
        Self::spawn_inner(path, None).await
    }

    pub async fn spawn_cancellable(
        path: &Path,
        cancel: watch::Receiver<bool>,
    ) -> Result<Self, ChildError> {
        Self::spawn_inner(path, Some(cancel)).await
    }

    async fn spawn_inner(
        path: &Path,
        mut cancel: Option<watch::Receiver<bool>>,
    ) -> Result<Self, ChildError> {
        #[cfg(not(windows))]
        let mut session = {
            let mut command = Command::new(path);
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            #[cfg(unix)]
            command.process_group(0);
            // A freshly installed executable can briefly be held open by another fork. Match the
            // host's Git spawn retry; every error other than ETXTBSY is returned immediately.
            let mut child = tokio::select! {
                biased;
                _ = async {
                    match cancel.as_mut() {
                        Some(cancel) => { if !*cancel.borrow() { let _ = cancel.changed().await; } },
                        None => std::future::pending::<()>().await,
                    }
                } => return Err(ChildError::StartupStopped),
                // Each attempt spawns under the host's spawn lock (goat2_engine_api::spawn_guard);
                // spawn_retry's waits run outside it.
                result = spawn_retry(|| goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())) => result?,
            };
            // Lowered from the host after the spawn, never in a pre_exec hook (it would make std fork
            // on macOS); the window before this call is described at lower_spawned_priority.
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                goat2_engine_api::process::lower_spawned_priority(pid, 10)?;
            }
            let input = child.stdin.take().ok_or(ChildError::Protocol)?;
            let output = BufReader::new(child.stdout.take().ok_or(ChildError::Protocol)?);
            Self {
                child,
                input,
                output,
                site_notes: None,
                phone_engine: None,
            }
        };
        #[cfg(windows)]
        let mut session = {
            if cancel.as_ref().is_some_and(|c| *c.borrow()) {
                return Err(ChildError::StartupStopped);
            }
            let spawned = super::win_sandbox::platform::spawn_sandboxed(path)?;
            Self {
                process: spawned.process,
                job: spawned.job,
                input: spawned.stdin,
                output: BufReader::new(spawned.stdout),
                site_notes: None,
                phone_engine: None,
            }
        };
        let handshake = async {
            let hello = session.read_frame().await?;
            if hello["t"] != "hello" || hello["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            session.send(&json!({"t":"boot", "version":1})).await?;
            let ready = session.read_frame().await?;
            if ready["t"] != "ready" || ready["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            Ok(())
        };
        let stopped = async {
            match cancel.as_mut() {
                Some(cancel) => {
                    if !*cancel.borrow() {
                        let _ = cancel.changed().await;
                    }
                }
                None => std::future::pending::<()>().await,
            }
        };
        let boot = async {
            tokio::select! { biased; _ = stopped => Err(ChildError::StartupStopped), result = handshake => result }
        };
        match timeout(STARTUP_TIMEOUT, boot).await {
            Ok(Ok(())) => Ok(session),
            Ok(Err(e)) => {
                session.kill().await;
                Err(e)
            }
            Err(_) => {
                session.kill().await;
                Err(ChildError::Deadline)
            }
        }
    }

    pub async fn kill(&mut self) {
        self.kill_group();
        #[cfg(not(windows))]
        {
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
    }

    fn kill_group(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // SAFETY: the child is the leader of its own process group.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
        #[cfg(windows)]
        {
            self.job.terminate();
            // SAFETY: valid owned process handle.
            unsafe {
                windows_sys::Win32::System::Threading::TerminateProcess(self.process.raw(), 1);
            }
        }
    }

    pub fn is_alive(&mut self) -> io::Result<bool> {
        #[cfg(not(windows))]
        {
            Ok(self.child.try_wait()?.is_none())
        }
        #[cfg(windows)]
        {
            // SAFETY: valid owned process handle.
            let wait = unsafe {
                windows_sys::Win32::System::Threading::WaitForSingleObject(self.process.raw(), 0)
            };
            Ok(wait == windows_sys::Win32::Foundation::WAIT_TIMEOUT)
        }
    }

    async fn send(&mut self, frame: &Value) -> Result<(), ChildError> {
        send_frame(&mut self.input, frame).await
    }

    async fn read_frame(&mut self) -> Result<Value, ChildError> {
        let mut buf = Vec::new();
        read_frame_cancel_safe(&mut self.output, &mut buf).await
    }

    pub(super) fn set_site_notes(
        &mut self,
        site_notes: Option<Arc<super::site_notes::SiteNotesStore>>,
    ) {
        self.site_notes = site_notes;
    }

    pub(super) fn set_phone_engine(
        &mut self,
        phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
    ) {
        self.phone_engine = phone_engine;
    }

    /// Start the wall budget only after the child has completed its handshake.
    pub async fn run(&mut self, request: CellRequest<'_>) -> Result<Value, ChildError> {
        self.run_with_engine(
            request,
            "",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .map(|out| out.frame)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_with_engine(
        &mut self,
        request: CellRequest<'_>,
        thread: &str,
        engine: Option<std::sync::Arc<dyn super::app_port::AppEngine>>,
        tab_port: Option<std::sync::Arc<dyn super::relay::TabPort>>,
        cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
        bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
        landed: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
        images: std::sync::Arc<std::sync::Mutex<Vec<super::app_port::AppImage>>>,
        actions: std::sync::Arc<std::sync::Mutex<super::supervisor::CellActions>>,
    ) -> Result<ChildRunOutput, ChildError> {
        self.run_with_engine_and_secrets(
            request,
            thread,
            engine,
            tab_port,
            cursor_phases,
            None,
            None,
            bindings,
            landed,
            images,
            actions,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_with_engine_and_secrets(
        &mut self,
        request: CellRequest<'_>,
        thread: &str,
        engine: Option<std::sync::Arc<dyn super::app_port::AppEngine>>,
        tab_port: Option<std::sync::Arc<dyn super::relay::TabPort>>,
        cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
        secret_requests: Option<std::sync::Arc<crate::secrets::SecretRequests>>,
        vault_policy: Option<super::supervisor::VaultPolicy>,
        bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
        landed: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
        images: std::sync::Arc<std::sync::Mutex<Vec<super::app_port::AppImage>>>,
        actions: std::sync::Arc<std::sync::Mutex<super::supervisor::CellActions>>,
    ) -> Result<ChildRunOutput, ChildError> {
        self.run_with_engine_and_secret_policy(
            request,
            thread,
            engine,
            tab_port,
            cursor_phases,
            secret_requests,
            SecretVaultPolicy::Allowed,
            vault_policy,
            None,
            bindings,
            landed,
            images,
            actions,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_with_engine_and_secret_policy(
        &mut self,
        request: CellRequest<'_>,
        thread: &str,
        engine: Option<std::sync::Arc<dyn super::app_port::AppEngine>>,
        tab_port: Option<std::sync::Arc<dyn super::relay::TabPort>>,
        cursor_phases: Option<crate::cursor::ScreenCursorPhases>,
        secret_requests: Option<std::sync::Arc<crate::secrets::SecretRequests>>,
        secret_policy: SecretVaultPolicy,
        vault_policy: Option<super::supervisor::VaultPolicy>,
        emergency_stop: Option<EmergencyStopWatch>,
        bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
        landed: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
        images: std::sync::Arc<std::sync::Mutex<Vec<super::app_port::AppImage>>>,
        actions: std::sync::Arc<std::sync::Mutex<super::supervisor::CellActions>>,
    ) -> Result<ChildRunOutput, ChildError> {
        let CellRequest {
            run_id,
            turn_id,
            cell_id,
            code,
            reset,
            limits,
            wall_ms,
            mode,
            code_ctx,
            binding_hints,
            upload_roots,
            brain_deadline,
        } = request;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ChildError::Protocol)?
            .as_millis();
        let mut deadline_ms = (now.min(u64::MAX as u128) as u64).saturating_add(wall_ms);
        let remaining = Duration::from_millis(wall_ms).saturating_add(BACKSTOP);
        let mut deadline = tokio::time::Instant::now() + Duration::from_millis(wall_ms);
        if let Some((until, until_wall_ms)) = brain_deadline {
            deadline = deadline.min(tokio::time::Instant::from_std(until));
            deadline_ms = deadline_ms.min(until_wall_ms);
        }
        let brain_passed = || {
            brain_deadline.is_some_and(|(until, until_wall_ms)| {
                std::time::Instant::now() >= until
                    || SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(u64::MAX, |d| d.as_millis().min(u64::MAX as u128) as u64)
                        >= until_wall_ms
            })
        };
        let mut readiness: Option<super::app_port::AppReadiness> = None;
        let mut phone_readiness: Option<super::phone_port::PhoneReadiness> = None;

        let code_limits = super::goat_port::CodeCellLimits::from_limits_json(&limits);

        // Host-authoritative call budget: up to 128 in Code mode, up to 64 in Screen mode.
        let effective_calls_max = match mode {
            super::goat_port::CellMode::Code => code_limits.calls_per_cell,
            super::goat_port::CellMode::Screen => limits
                .get("callsPerCell")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v >= 1)
                .map_or(SCREEN_CALLS_PER_CELL_MAX, |v| {
                    v.min(SCREEN_CALLS_PER_CELL_MAX)
                }),
        };
        let mut call_budget = CallBudget::new(effective_calls_max);

        // Read-lane concurrency semaphore (up to 32 in Code mode; wait time counts against wall_ms).
        let read_concurrency = code_limits.pending_calls as usize;
        let read_sem = Arc::new(Semaphore::new(read_concurrency));

        let mut per_tool_counts: HashMap<String, u32> = HashMap::new();
        let mut cell_task_count: u32 = 0;
        let mut next_step_index: u32 = 0;
        let mut notify_count = 0u32;
        let mut notify_bytes = 0usize;
        let mut notifications_truncated = false;

        // The cell's effective reply limits: its own lowering-only request, else the contract
        // defaults (the request was validated against the ceilings on the way in).
        let app_limits = {
            let defaults = super::app_port::AppLimits::default();
            let read = |key: &str, default: u32| {
                limits
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .map_or(default, |v| v.min(default))
            };
            super::app_port::AppLimits {
                tree_bytes: read("treeBytes", defaults.tree_bytes),
                return_bytes: read("returnBytes", defaults.return_bytes),
                image_bytes: read("imageBytes", defaults.image_bytes),
            }
        };
        // Call ids must strictly increase within a cell. The possibly-landed set is keyed by
        // id, so a reused id could otherwise let a later NotSent result erase an earlier call
        // that may have landed; a reused id is a protocol violation and ends the cell before
        // it is counted or reaches the engine.
        let mut last_call_id = 0u64;
        {
            let stale_targets = {
                let mut table = bindings.lock().unwrap();
                if table.turn != turn_id {
                    table.turn = turn_id.into();
                    table.refs.clear();
                    table.phones.clear();
                    table.tabs.clear();
                    table.tab_ids.clear();
                    std::mem::take(&mut table.cursor_targets)
                } else {
                    Vec::new()
                }
            };
            if let Some(phases) = &cursor_phases {
                for stale in &stale_targets {
                    phases.ended(stale, crate::cursor::CursorHideReason::Ended);
                }
            }
        }
        struct CellCursorCleanup {
            phases: Option<crate::cursor::ScreenCursorPhases>,
            bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
            cell_id: String,
        }
        impl Drop for CellCursorCleanup {
            fn drop(&mut self) {
                let Some(phases) = &self.phases else {
                    return;
                };
                let targets = self
                    .bindings
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .cursor_targets
                    .clone();
                for target in &targets {
                    phases.end_cell(target, &self.cell_id);
                }
            }
        }
        let _cell_cursor_cleanup = CellCursorCleanup {
            phases: cursor_phases.clone(),
            bindings: bindings.clone(),
            cell_id: cell_id.to_owned(),
        };

        let input = &mut self.input;
        let output = &mut self.output;
        let site_notes = self.site_notes.as_deref();
        let phone_engine = self.phone_engine.clone();
        let work = async {
            let mut cell_frame = json!({
                "t": "cell",
                "runId": run_id,
                "turnId": turn_id,
                "cellId": cell_id,
                "code": code,
                "reset": reset,
                "limits": limits,
                "deadlineMs": deadline_ms,
            });
            if mode == super::goat_port::CellMode::Code {
                cell_frame["mode"] = json!("code");
            }
            send_frame(input, &cell_frame).await?;

            let mut read_buf = Vec::new();
            let mut read_set: JoinSet<GoatDone> = JoinSet::new();
            let mut write_queue: VecDeque<PendingWrite> = VecDeque::new();
            let mut write_inflight: Option<InFlightWrite> = None;
            let mut windows_opened = OpenedWindowsTracker::default();
            struct PendingBatchCall {
                frame: Value,
                method: super::app_port::AppMethod,
                started: std::time::Instant,
            }
            let mut pending_batch: Vec<PendingBatchCall> = Vec::new();
            let mut pending_batch_size: usize = 0;
            let mut cell_halted_by: Option<u64> = None;

            loop {
                enum Event {
                    Frame(Result<Value, ChildError>),
                    ReadDone(Result<GoatDone, tokio::task::JoinError>),
                    WriteDone(Result<GoatDone, tokio::task::JoinError>),
                }

                let event = tokio::select! {
                    frame = read_frame_cancel_safe(output, &mut read_buf) => Event::Frame(frame),
                    Some(res) = read_set.join_next(), if !read_set.is_empty() => Event::ReadDone(res),
                    res = async { (&mut write_inflight.as_mut().unwrap().handle).await }, if write_inflight.is_some() => {
                        if let Some(mut w) = write_inflight.take()
                            && res.is_ok()
                        {
                            w.mark_settled();
                        }
                        Event::WriteDone(res)
                    }
                };

                let completed_goat = match event {
                    Event::ReadDone(res) => match res {
                        Ok(done) => Some(done),
                        Err(_) => return Err(ChildError::Protocol),
                    },
                    Event::WriteDone(res) => match res {
                        Ok(done) => Some(done),
                        Err(_) => return Err(ChildError::Protocol),
                    },
                    Event::Frame(frame_res) => {
                        let mut frame = frame_res?;
                        if frame["cellId"] != cell_id {
                            read_set.abort_all();
                            if let Some(w) = write_inflight.take() {
                                w.handle.abort();
                            }
                            return Err(ChildError::Protocol);
                        }
                        match frame["t"].as_str() {
                            Some("result") => {
                                if notifications_truncated {
                                    frame["notificationsTruncated"] = json!(true);
                                }
                                read_set.abort_all();
                                if let Some(w) = write_inflight.take() {
                                    w.handle.abort();
                                }
                                let mut frame = frame;
                                windows_opened.apply_to_frame(&mut frame);
                                classify_script_error_frame(&mut frame);
                                let poisoned = frame
                                    .get("poisoned")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false)
                                    || matches!(
                                        frame["status"].as_str(),
                                        Some("deadline" | "stopped" | "aborted")
                                    );
                                return Ok(ChildRunOutput {
                                    frame,
                                    needs_human: None,
                                    unknown_outcome: None,
                                    poisoned,
                                });
                            }
                            Some("notify")
                                if frame["runId"] == run_id && frame["turnId"] == turn_id =>
                            {
                                if mode == super::goat_port::CellMode::Code
                                    && let Some(ctx) = code_ctx.as_ref()
                                {
                                    let seq = frame["seq"].as_u64().ok_or(ChildError::Protocol)?;
                                    if seq != u64::from(notify_count) + 1 {
                                        return Err(ChildError::Protocol);
                                    }
                                    notify_count += 1;
                                    let raw =
                                        frame["message"].as_str().ok_or(ChildError::Protocol)?;
                                    let redacted = ctx.port.redact_text(raw);
                                    let message =
                                        super::journal::truncate_utf8_bytes(&redacted, 1024);
                                    if redacted.len() > message.len() {
                                        notifications_truncated = true;
                                    }
                                    if notify_count > 32
                                        || message.len() > 16 * 1024usize - notify_bytes
                                    {
                                        notifications_truncated = true;
                                    } else if !message.is_empty() {
                                        notify_bytes += message.len();
                                        ctx.port.notify(notify_count, message).await;
                                    }
                                }
                                continue;
                            }
                            Some("call")
                                if frame["callId"].as_u64().is_some()
                                    && frame["runId"] == run_id
                                    && frame["turnId"] == turn_id =>
                            {
                                let id = frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
                                if id <= last_call_id {
                                    read_set.abort_all();
                                    if let Some(w) = write_inflight.take() {
                                        w.handle.abort();
                                    }
                                    return Err(ChildError::Protocol);
                                }
                                last_call_id = id;
                                if !call_budget.admit() {
                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"call_limit","message":"The screen cell call limit was reached.","effectStarted":false}})).await?;
                                    continue;
                                }
                                // Past the brain permit (this machine paused or slept, or the cell
                                // started late): another machine may answer for the main bot now.
                                if brain_passed() {
                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"brain_fenced","message":"Not sent: this machine's Pool brain permit ran out.","effectStarted":false}})).await?;
                                    continue;
                                }

                                let method_name = frame["method"].as_str().unwrap_or_default();
                                let call_started = std::time::Instant::now();

                                if matches!(method_name, "goat.store" | "goat.load" | "goat.delete")
                                {
                                    let Some(ctx) = code_ctx
                                        .as_ref()
                                        .filter(|_| mode == super::goat_port::CellMode::Code)
                                    else {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"unavailable","message":"Code Mode host bridge is not attached.","effectStarted":false}})).await?;
                                        continue;
                                    };
                                    if frame["parallel"] == true && method_name != "goat.load" {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"parallel_read_only","message":"goat.parallel only allows read-only tools.","effectStarted":false}})).await?;
                                        continue;
                                    }
                                    let args = frame["args"]
                                        .as_array()
                                        .and_then(|a| a.first())
                                        .cloned()
                                        .unwrap_or(Value::Null);
                                    let step = next_step_index;
                                    next_step_index = next_step_index.saturating_add(1);
                                    let mut decision = ctx.journal.kv_execute_step(
                                        thread,
                                        &ctx.lineage_id,
                                        step,
                                        method_name,
                                        &args,
                                    );
                                    if decision.as_ref().is_err_and(|err| err.effect_started) {
                                        landed.lock().unwrap().insert(id);
                                        ctx.journal
                                            .record_unknown_outcome(
                                                thread,
                                                &ctx.lineage_id,
                                                step,
                                                method_name,
                                                super::journal::step_fingerprint(
                                                    method_name,
                                                    &args,
                                                ),
                                                super::journal::step_key(&ctx.lineage_id, step),
                                            )
                                            .map_err(|_| ChildError::Protocol)?;
                                        decision =
                                            Ok(super::journal::ReplayDecision::UnknownOutcome {
                                                step_index: step,
                                                path: method_name.to_owned(),
                                            });
                                    }
                                    if let Ok(super::journal::ReplayDecision::UnknownOutcome {
                                        step_index,
                                        path,
                                    }) = &decision
                                    {
                                        read_set.abort_all();
                                        write_queue.clear();
                                        if let Some(w) = write_inflight.take() {
                                            w.handle.abort();
                                        }
                                        let _ = send_frame(input, &json!({"t":"abort","cellId":cell_id,"callId":id,"reason":"unknown_outcome"})).await;
                                        let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                            loop {
                                                let f = read_frame_cancel_safe(output, &mut read_buf).await?;
                                                if f["cellId"] == cell_id && f["t"] == "result" { return Ok::<Value, ChildError>(f); }
                                            }
                                        }).await.ok().and_then(Result::ok).unwrap_or_else(|| json!({"t":"result","cellId":cell_id,"status":"aborted","console":[]}));
                                        if notifications_truncated {
                                            abort_frame["notificationsTruncated"] = json!(true);
                                        }
                                        return Ok(ChildRunOutput {
                                            frame: abort_frame,
                                            needs_human: None,
                                            unknown_outcome: Some((*step_index, path.clone())),
                                            poisoned: true,
                                        });
                                    }
                                    let reply = match decision {
                                        Ok(super::journal::ReplayDecision::ReplayHit {
                                            result,
                                            ..
                                        }) => {
                                            if serde_json::to_vec(&result).map_or(true, |v| {
                                                v.len().saturating_add(RESULT_WRAPPER_BYTES)
                                                    > code_limits.return_bytes as usize
                                            }) {
                                                json!({"error":{"code":"reply_too_large","reason":"reply_too_large","message":"The KV reply exceeded the cell return limit.","retryable":false,"effectStarted":false}})
                                            } else {
                                                json!({"result":{"v":result}})
                                            }
                                        }
                                        Ok(
                                            super::journal::ReplayDecision::IdempotencyConflict {
                                                ..
                                            },
                                        ) => {
                                            json!({"error":{"code":"idempotency_conflict","message":"KV step conflicts with the recorded journal.","effectStarted":false}})
                                        }
                                        Ok(super::journal::ReplayDecision::UnknownOutcome {
                                            ..
                                        }) => {
                                            json!({"error":{"code":"unknown_outcome","message":"KV step has an unknown outcome.","effectStarted":true}})
                                        }
                                        Ok(super::journal::ReplayDecision::Execute { .. }) => {
                                            return Err(ChildError::Protocol);
                                        }
                                        Err(err) => {
                                            json!({"error":{"code":err.code,"reason":err.reason,"message":err.message,"retryable":false,"effectStarted":err.effect_started}})
                                        }
                                    };
                                    let mut reply = reply;
                                    reply["t"] = json!("reply");
                                    reply["cellId"] = json!(cell_id);
                                    reply["callId"] = json!(id);
                                    send_frame(input, &reply).await?;
                                    continue;
                                }

                                // Universal Code Mode (`goat.call`, `goat.describe`, `goat.task`).
                                if let Some(mut parsed) = parse_goat_call(method_name, &frame) {
                                    let Some(ctx) = code_ctx.as_ref() else {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"unavailable","message":"Code Mode host bridge is not attached.","effectStarted":false}})).await?;
                                        continue;
                                    };
                                    if parsed.path.is_empty() {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"goat.call requires a non-empty tool path.","effectStarted":false}})).await?;
                                        continue;
                                    }
                                    // Canonicalize aliases (e.g. `goat_thread_wait`, `goat_task_create`,
                                    // `goat_thread_read`) BEFORE all guards, counters, and journal fingerprints.
                                    let raw_path = parsed.path;
                                    let canonical_path = ctx
                                        .port
                                        .canonical_path(&raw_path)
                                        .unwrap_or_else(|| raw_path.clone());
                                    parsed.path = canonical_path;
                                    if parsed.path == "goat.describe" {
                                        parsed.is_describe = true;
                                    }

                                    // Defense-in-depth host block on blocking `*.wait` / `*_wait` / `mode: "wait"`.
                                    if parsed.path.ends_with(".wait")
                                        || raw_path.ends_with("_wait")
                                        || matches!(
                                            parsed.path.as_str(),
                                            "thread.wait" | "operation.wait"
                                        )
                                        || parsed.args.get("mode").and_then(Value::as_str)
                                            == Some("wait")
                                    {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"Blocking wait calls are not permitted inside a code cell; use async delegation or return to the turn.","effectStarted":false}})).await?;
                                        continue;
                                    }

                                    // Recursion guard on canonical path (`code.run`, `screen.run`, `surface.call`).
                                    if matches!(
                                        parsed.path.as_str(),
                                        "code.run" | "screen.run" | "surface.call"
                                    ) {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":format!("Tool '{}' cannot be called recursively inside a goat_run cell.", parsed.path),"effectStarted":false}})).await?;
                                        continue;
                                    }

                                    // Treat BOTH `task.create` and `thread.start` (plus `goat.task`) as task calls.
                                    if matches!(
                                        parsed.path.as_str(),
                                        "task.create" | "thread.start"
                                    ) {
                                        parsed.is_task = true;
                                    }
                                    if parsed.is_task {
                                        if let Some(obj) = parsed.args.as_object_mut() {
                                            obj.insert("mode".to_owned(), json!("async"));
                                        } else {
                                            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"invalid_argument","message":"goat.task requires an object argument.","effectStarted":false}})).await?;
                                            continue;
                                        }
                                    }

                                    let is_read = parsed.is_describe
                                        || ctx.port.is_read_only(&parsed.path) == Some(true);

                                    // `goat.parallel` strictly allows read-only tools.
                                    if parsed.parallel && !is_read {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"parallel_read_only","message":"goat.parallel only allows read-only tools.","effectStarted":false}})).await?;
                                        continue;
                                    }

                                    // Per-tool cap (16 calls per distinct canonical tool per cell).
                                    let count =
                                        per_tool_counts.entry(parsed.path.clone()).or_insert(0);
                                    if *count >= goat2_contracts::CODE_PER_TOOL_CALLS_MAX {
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"tool_call_limit","message":"Per-tool call limit reached in this code cell.","effectStarted":false}})).await?;
                                        continue;
                                    }
                                    *count += 1;

                                    if parsed.is_describe {
                                        let sem = read_sem.clone();
                                        let port = ctx.port.clone();
                                        let path = parsed.path;
                                        let args = parsed.args;
                                        let line = parsed.line;
                                        let parallel = parsed.parallel;
                                        read_set.spawn(async move {
                                            let _permit = sem.acquire_owned().await;
                                            let meta = super::goat_port::CodeCellCallMeta {
                                                step_index: None,
                                                fingerprint: None,
                                                call_line: line,
                                                parallel,
                                            };
                                            let outcome =
                                                port.call(&path, args.clone(), None, meta).await;
                                            GoatDone {
                                                call_id: id,
                                                step_index: None,
                                                path,
                                                args,
                                                key: None,
                                                fingerprint: None,
                                                line,
                                                is_read: true,
                                                outcome,
                                            }
                                        });
                                        continue;
                                    }

                                    let step_index = next_step_index;
                                    next_step_index = next_step_index.saturating_add(1);
                                    match ctx.journal.replay_or_admit(
                                        thread,
                                        &ctx.lineage_id,
                                        step_index,
                                        &parsed.path,
                                        &parsed.args,
                                    ) {
                                        super::journal::ReplayDecision::ReplayHit {
                                            result,
                                            ..
                                        } => {
                                            match prepare_code_tool_reply(
                                                result,
                                                is_read,
                                                code_limits.return_bytes,
                                            ) {
                                                PreparedCodeReply::Value(bounded) => {
                                                    send_frame(
                                                        input,
                                                        &json!({
                                                            "t": "reply",
                                                            "cellId": cell_id,
                                                            "callId": id,
                                                            "result": {"v": bounded}
                                                        }),
                                                    )
                                                    .await?;
                                                }
                                                PreparedCodeReply::Error { error, .. } => {
                                                    send_frame(
                                                        input,
                                                        &json!({
                                                            "t": "reply",
                                                            "cellId": cell_id,
                                                            "callId": id,
                                                            "error": error
                                                        }),
                                                    )
                                                    .await?;
                                                }
                                            }
                                            continue;
                                        }
                                        super::journal::ReplayDecision::IdempotencyConflict {
                                            step_index,
                                            expected_path,
                                            actual_path,
                                        } => {
                                            send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"idempotency_conflict","message":format!("Step {step_index} conflicts with recorded journal call (expected {expected_path}, got {actual_path})."),"effectStarted":false}})).await?;
                                            continue;
                                        }
                                        super::journal::ReplayDecision::UnknownOutcome {
                                            step_index,
                                            path,
                                        } => {
                                            read_set.abort_all();
                                            write_queue.clear();
                                            if let Some(w) = write_inflight.take() {
                                                w.handle.abort();
                                            }
                                            let _ = send_frame(
                                                input,
                                                &json!({
                                                    "t": "abort",
                                                    "cellId": cell_id,
                                                    "callId": id,
                                                    "reason": "unknown_outcome"
                                                }),
                                            )
                                            .await;
                                            let mut abort_frame =
                                                timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                                    loop {
                                                        let f = read_frame_cancel_safe(
                                                            output,
                                                            &mut read_buf,
                                                        )
                                                        .await?;
                                                        if f["cellId"] == cell_id
                                                            && f["t"] == "result"
                                                        {
                                                            return Ok::<Value, ChildError>(f);
                                                        }
                                                    }
                                                })
                                                .await
                                                .ok()
                                                .and_then(Result::ok)
                                                .unwrap_or_else(|| {
                                                    json!({
                                                        "t": "result",
                                                        "cellId": cell_id,
                                                        "status": "aborted",
                                                        "console": []
                                                    })
                                                });
                                            if notifications_truncated {
                                                abort_frame["notificationsTruncated"] = json!(true);
                                            }
                                            return Ok(ChildRunOutput {
                                                frame: abort_frame,
                                                needs_human: None,
                                                unknown_outcome: Some((step_index, path)),
                                                poisoned: true,
                                            });
                                        }
                                        super::journal::ReplayDecision::Execute {
                                            key,
                                            fingerprint,
                                        } => {
                                            if parsed.is_task {
                                                if cell_task_count
                                                    >= goat2_contracts::CODE_TASKS_PER_CELL_MAX
                                                {
                                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"task_limit","message":"Per-cell goat.task limit (4) reached.","effectStarted":false}})).await?;
                                                    continue;
                                                }
                                                let turn_ok = ctx
                                                    .turn_task_count
                                                    .fetch_update(
                                                        Ordering::AcqRel,
                                                        Ordering::Acquire,
                                                        |cur| {
                                                            (cur < goat2_contracts::CODE_TASKS_PER_TURN_MAX)
                                                                .then_some(cur + 1)
                                                        },
                                                    )
                                                    .is_ok();
                                                if !turn_ok {
                                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":id,"error":{"code":"task_limit","message":"Per-turn goat.task limit (8) reached.","effectStarted":false}})).await?;
                                                    continue;
                                                }
                                                cell_task_count += 1;
                                            }
                                            if is_read {
                                                let sem = read_sem.clone();
                                                let port = ctx.port.clone();
                                                let path = parsed.path;
                                                let args = parsed.args;
                                                let line = parsed.line;
                                                let parallel = parsed.parallel;
                                                let fp_for_meta = fingerprint.clone();
                                                read_set.spawn(async move {
                                                    let _permit = sem.acquire_owned().await;
                                                    let meta = super::goat_port::CodeCellCallMeta {
                                                        step_index: Some(step_index),
                                                        fingerprint: Some(fp_for_meta),
                                                        call_line: line,
                                                        parallel,
                                                    };
                                                    let outcome = port
                                                        .call(
                                                            &path,
                                                            args.clone(),
                                                            Some(key.clone()),
                                                            meta,
                                                        )
                                                        .await;
                                                    GoatDone {
                                                        call_id: id,
                                                        step_index: Some(step_index),
                                                        path,
                                                        args,
                                                        key: Some(key),
                                                        fingerprint: Some(fingerprint),
                                                        line,
                                                        is_read: true,
                                                        outcome,
                                                    }
                                                });
                                            } else {
                                                let pending = PendingWrite {
                                                    call_id: id,
                                                    step_index,
                                                    path: parsed.path,
                                                    args: parsed.args,
                                                    key,
                                                    fingerprint,
                                                    line: parsed.line,
                                                    parallel: parsed.parallel,
                                                };
                                                if write_inflight.is_none() {
                                                    write_inflight = Some(spawn_write_task(
                                                        pending,
                                                        thread,
                                                        &ctx.lineage_id,
                                                        ctx.journal.clone(),
                                                        ctx.port.clone(),
                                                        landed.clone(),
                                                    ));
                                                } else {
                                                    write_queue.push_back(pending);
                                                }
                                            }
                                        }
                                    }
                                    continue;
                                }

                                // Plan mode is strictly read-only: refuse all browser tab, cursor,
                                // and desktop app calls from inside `code.run` (`goat_run`) or
                                // `screen.run` before touching `tab_port`, `landed`, or `engine`.
                                if cell_in_plan_mode(code_ctx.as_ref(), engine.as_deref(), thread)
                                    .await
                                {
                                    record_screen_call(
                                        &actions,
                                        &frame,
                                        &json!({"error":{"code":"plan_mode_read_only","effectStarted":false}}),
                                        call_started,
                                    );
                                    send_frame(
                                        input,
                                        &json!({
                                            "t": "reply",
                                            "cellId": cell_id,
                                            "callId": frame["callId"],
                                            "error": {
                                                "code": "plan_mode_read_only",
                                                "message": format!(
                                                    "{method_name} is refused while this thread is in Plan mode (read-only)."
                                                ),
                                                "effectStarted": false,
                                                "nothingSent": true
                                            }
                                        }),
                                    )
                                    .await?;
                                    continue;
                                }

                                // Structural zero-vault enforcement for direct CLI REPL runs:
                                // refuse every secret-vault/credential-autofill method at dispatch
                                // regardless of global `secret_requests` state or JS obfuscation.
                                if let SecretVaultPolicy::Disabled { next_step } = secret_policy
                                    && matches!(
                                        method_name,
                                        "tab_fill_secret"
                                            | "tab_fill_login"
                                            | "tab_fill_card"
                                            | "tab_fill_one_time_code"
                                            | "phone_fill_secret"
                                    )
                                {
                                    let err_obj = json!({
                                        "code": "secret_vault_unavailable",
                                        "message": "Secret-vault and credential-autofill APIs are unavailable in direct CLI REPL sessions.",
                                        "effectStarted": false,
                                        "nothingSent": true,
                                        "nextStep": next_step,
                                    });
                                    record_screen_call(
                                        &actions,
                                        &frame,
                                        &json!({"error": err_obj}),
                                        call_started,
                                    );
                                    send_frame(
                                        input,
                                        &json!({
                                            "t": "reply",
                                            "cellId": cell_id,
                                            "callId": frame["callId"],
                                            "error": err_obj,
                                        }),
                                    )
                                    .await?;
                                    continue;
                                }

                                // Host-owned cursor state / native overlay toggle (`screen.cursor.*`).
                                if matches!(method_name, "cursor_state" | "cursor_set_enabled") {
                                    let response = handle_cursor_call(
                                        method_name,
                                        &frame,
                                        run_id,
                                        engine.as_deref(),
                                        cursor_phases.as_ref(),
                                    )
                                    .await;
                                    let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                    reply
                                        .as_object_mut()
                                        .unwrap()
                                        .extend(response.as_object().cloned().unwrap_or_default());
                                    send_frame(input, &reply).await?;
                                    continue;
                                }

                                // Tab calls go through the desktop relay; any other method on a tab
                                // target is not connected yet (never the app engine's).
                                let tab_target = super::tabs::is_tab_target(&frame);
                                if let Some(method) =
                                    super::tabs::TabMethod::route(method_name, tab_target)
                                {
                                    let start_stop_gen = emergency_stop
                                        .as_ref()
                                        .map(|estop| *estop.generation.borrow());
                                    if emergency_stop.as_ref().is_some_and(|estop| {
                                        estop
                                            .state
                                            .as_ref()
                                            .is_some_and(|rx| rx.borrow().emergency_stopped)
                                    }) {
                                        actions.lock().unwrap().note_tab(method);
                                        let err_obj = json!({
                                            "code": "computer_use_emergency_stopped",
                                            "message": "Computer use emergency stop is active; nothing was sent.",
                                            "nextStep": "Resume computer use explicitly before using browser automation.",
                                            "effectStarted": false,
                                            "nothingSent": true,
                                        });
                                        record_screen_call(
                                            &actions,
                                            &frame,
                                            &json!({"error": err_obj}),
                                            call_started,
                                        );
                                        send_frame(
                                            input,
                                            &json!({
                                                "t": "reply",
                                                "cellId": cell_id,
                                                "callId": frame["callId"],
                                                "error": err_obj,
                                            }),
                                        )
                                        .await?;
                                        continue;
                                    }
                                    let vault_permit = if matches!(
                                        method,
                                        super::tabs::TabMethod::FillSecret
                                            | super::tabs::TabMethod::FillLogin
                                            | super::tabs::TabMethod::FillCard
                                            | super::tabs::TabMethod::FillOneTimeCode
                                    ) {
                                        if let Some(policy) = vault_policy.as_ref() {
                                            match policy(thread) {
                                                super::supervisor::VaultAccess::Granted(permit) => {
                                                    Some(permit)
                                                }
                                                super::supervisor::VaultAccess::Denied => {
                                                    send_frame(input, &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":{"code":"capability_denied", "message":"This thread cannot access personal vaults.", "effectStarted":false, "nothingSent":true}})).await?;
                                                    continue;
                                                }
                                                super::supervisor::VaultAccess::Busy => {
                                                    send_frame(input, &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":{"code":"policy_busy", "message":"A capability update is in progress; retry after it finishes.", "effectStarted":false, "nothingSent":true, "retryable":true}})).await?;
                                                    continue;
                                                }
                                            }
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    };
                                    let call_id =
                                        frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
                                    // Only a call that can change the tab can have landed; a read that is
                                    // stopped mid-wait is never counted.
                                    if method.effecting() {
                                        landed.lock().unwrap().insert(call_id);
                                    }
                                    actions.lock().unwrap().note_tab(method);
                                    let ctx = super::tabs::TabCallCtx {
                                        thread,
                                        run_id,
                                        turn_id,
                                        cell_id,
                                        call_id,
                                        deadline,
                                        return_bytes: app_limits.return_bytes as usize,
                                        image_bytes: app_limits.image_bytes as usize,
                                        cursor_phases: cursor_phases.as_ref(),
                                        secret_requests: secret_requests.as_deref(),
                                        binding_hints,
                                        upload_roots,
                                        site_notes,
                                    };
                                    let mut estop_watch = emergency_stop.clone();
                                    let wait_estop = async {
                                        let Some(estop) = estop_watch.as_mut() else {
                                            return std::future::pending::<()>().await;
                                        };
                                        let start_gen = start_stop_gen.unwrap_or(0);
                                        let mut state_rx = estop.state.take();
                                        let gen_rx = &mut estop.generation;
                                        let wait_gen = async {
                                            if *gen_rx.borrow_and_update() != start_gen {
                                                return;
                                            }
                                            while gen_rx.changed().await.is_ok() {
                                                if *gen_rx.borrow() != start_gen {
                                                    return;
                                                }
                                            }
                                            std::future::pending::<()>().await
                                        };
                                        let wait_state = async {
                                            match state_rx.as_mut() {
                                                Some(rx) => {
                                                    if rx.borrow_and_update().emergency_stopped {
                                                        return;
                                                    }
                                                    while rx.changed().await.is_ok() {
                                                        if rx.borrow().emergency_stopped {
                                                            return;
                                                        }
                                                    }
                                                    std::future::pending::<()>().await
                                                }
                                                None => std::future::pending::<()>().await,
                                            }
                                        };
                                        tokio::select! {
                                            biased;
                                            _ = wait_gen => {}
                                            _ = wait_state => {}
                                        }
                                    };
                                    let reply_outcome = tokio::select! {
                                        biased;
                                        _ = wait_estop => {
                                            // Dropping the in-flight tab future immediately runs
                                            // `TabRelay::PendingGuard` (`HostFrame::ScreenTabCancel`)
                                            // and `BrowserHelperClient::PendingGuard` (`cancel`).
                                            let may_have_landed = method.effecting();
                                            let err_obj = if may_have_landed {
                                                json!({
                                                    "code": "computer_use_emergency_stopped",
                                                    "message": "Computer use emergency stop interrupted this browser call; inspect the target before retrying.",
                                                    "nextStep": "Resume computer use explicitly and inspect the page before retrying.",
                                                    "effectStarted": true,
                                                    "nothingSent": false,
                                                })
                                            } else {
                                                json!({
                                                    "code": "computer_use_emergency_stopped",
                                                    "message": "Computer use emergency stop interrupted this browser call.",
                                                    "nextStep": "Resume computer use explicitly before using browser automation.",
                                                    "effectStarted": false,
                                                    "nothingSent": false,
                                                })
                                            };
                                            super::tabs::TabCallReply {
                                                body: json!({"error": err_obj}),
                                                may_have_landed,
                                                delivered_site_note_origin: None,
                                            }
                                        }
                                        outcome = super::tabs::call_with_delivery(
                                            tab_port.as_deref(),
                                            &ctx,
                                            method,
                                            &frame,
                                            &bindings,
                                            &images,
                                        ) => outcome,
                                    };
                                    drop(vault_permit);
                                    let body = reply_outcome.body;
                                    let may_have_landed = reply_outcome.may_have_landed;
                                    let mut delivery_guard = DeliveryGuard {
                                        store: site_notes,
                                        thread,
                                        origin: reply_outcome.delivered_site_note_origin,
                                    };
                                    if !may_have_landed {
                                        landed.lock().unwrap().remove(&call_id);
                                    }
                                    let tab_url = body
                                        .get("result")
                                        .and_then(|r| r.get("v"))
                                        .and_then(|v| {
                                            v.get("url")
                                                .or_else(|| v.get("tab").and_then(|t| t.get("url")))
                                        })
                                        .and_then(Value::as_str)
                                        .or_else(|| body.get("url").and_then(Value::as_str))
                                        .or_else(|| {
                                            frame
                                                .get("args")
                                                .and_then(Value::as_array)
                                                .and_then(|a| a.first())
                                                .and_then(|a| a.get("url"))
                                                .and_then(Value::as_str)
                                        });
                                    let reply_tab_id = body
                                        .get("result")
                                        .and_then(|r| r.get("v"))
                                        .and_then(|v| {
                                            v.get("tab")
                                                .and_then(|t| t.get("tabId"))
                                                .or_else(|| v.get("tabId"))
                                        })
                                        .and_then(Value::as_str)
                                        .map(str::to_owned);
                                    if body.get("error").is_none()
                                        && let (Some(minted_id), Some(tid)) = (
                                            body.get("result")
                                                .and_then(|r| r.get("v"))
                                                .and_then(|v| v.get("targetRef"))
                                                .and_then(|t| t.get("id"))
                                                .and_then(Value::as_str),
                                            reply_tab_id.as_deref(),
                                        )
                                    {
                                        bindings
                                            .lock()
                                            .unwrap()
                                            .tab_ids
                                            .insert(minted_id.to_owned(), tid.to_owned());
                                    }
                                    let tab_id = reply_tab_id.or_else(|| {
                                        let target_id = frame
                                            .get("targetRef")
                                            .and_then(|t| t.get("id"))
                                            .and_then(Value::as_str)?;
                                        bindings.lock().unwrap().tab_ids.get(target_id).cloned()
                                    });
                                    if body.get("error").is_none()
                                        && let Some(url) = tab_url
                                    {
                                        actions
                                            .lock()
                                            .unwrap()
                                            .note_tab_url(url, tab_id.as_deref());
                                    }
                                    let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                    reply
                                        .as_object_mut()
                                        .unwrap()
                                        .extend(body.as_object().cloned().unwrap_or_default());
                                    send_frame(input, &reply).await?;
                                    delivery_guard.commit();
                                    record_screen_call(&actions, &frame, &body, call_started);
                                    continue;
                                }
                                if tab_target {
                                    record_screen_call(
                                        &actions,
                                        &frame,
                                        &json!({"error":{"code":"unsupported","effectStarted":false}}),
                                        call_started,
                                    );
                                    send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"unsupported","message":"This tab method is not connected yet; nothing was sent.","nextStep":"Use goto, back, forward, observe, logs or close on a tab for now.","effectStarted":false}})).await?;
                                    continue;
                                }
                                let phone = frame["method"]
                                    .as_str()
                                    .and_then(super::phone_port::PhoneMethod::from_wire);
                                if let Some(method) = phone {
                                    let Some(phone_engine) = phone_engine.as_ref() else {
                                        let error = json!({
                                            "code": "phone_unavailable",
                                            "message": "Phone automation engine is not configured on this host.",
                                            "nextStep": "Attach a phone automation engine on this host.",
                                            "effectStarted": false,
                                            "nothingSent": true,
                                            "safety": {"possibleCommit": false}
                                        });
                                        let resp = json!({"error": error});
                                        send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":error})).await?;
                                        record_screen_call(&actions, &frame, &resp, call_started);
                                        continue;
                                    };
                                    actions.lock().unwrap().note_phone(method);
                                    if method.is_effecting()
                                        && method
                                            != super::phone_port::PhoneMethod::PhoneEmergencyStop
                                        && let Some(halted_id) = cell_halted_by
                                    {
                                        let response = not_run_response(halted_id);
                                        let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                        reply
                                            .as_object_mut()
                                            .unwrap()
                                            .extend(response.as_object().unwrap().clone());
                                        send_frame(input, &reply).await?;
                                        record_screen_call(
                                            &actions,
                                            &frame,
                                            &response,
                                            call_started,
                                        );
                                        continue;
                                    }
                                    use super::phone_port::{
                                        Effect as PhoneEffect, PhoneBinding, PhoneCallCtx,
                                        PhoneMethod, PhoneReadiness,
                                    };
                                    let thread_id = goat2_contracts::ThreadId::new(thread);
                                    let ready = match &phone_readiness {
                                        Some(value) => value.clone(),
                                        None => {
                                            let value = phone_engine.readiness(&thread_id).await;
                                            phone_readiness = Some(value.clone());
                                            value
                                        }
                                    };
                                    let response = match ready {
                                        PhoneReadiness::NotReady { code, next_step } => {
                                            json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false,"nothingSent":true,"safety":{"possibleCommit":false}}})
                                        }
                                        PhoneReadiness::Ready => {
                                            let mut args = frame["args"]
                                                .as_array()
                                                .and_then(|a| a.first())
                                                .cloned()
                                                .unwrap_or_else(|| json!({}));
                                            let target = frame.get("targetRef");
                                            let argument_target = args.get("targetRef");
                                            let binding = bindings.lock().unwrap().resolve_phone(
                                                turn_id,
                                                target,
                                                argument_target,
                                            );
                                            let targetless = matches!(
                                                method,
                                                PhoneMethod::PhoneBind
                                                    | PhoneMethod::PhoneEmergencyStop
                                            );
                                            if ((target.is_some() || argument_target.is_some())
                                                && binding.is_none())
                                                || (target.is_none() && !targetless)
                                            {
                                                let resp = json!({"error":{"code":"stale_reference","message":"The phone target is no longer valid.","effectStarted":false,"nothingSent":true,"safety":{"possibleCommit":false}}});
                                                record_screen_call(
                                                    &actions,
                                                    &frame,
                                                    &resp,
                                                    call_started,
                                                );
                                                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":resp["error"]})).await?;
                                                continue;
                                            }
                                            if let Some(args) = args.as_object_mut() {
                                                args.remove("targetRef");
                                                args.remove("debug");
                                            }
                                            let accepted = binding.as_ref().and(target.cloned());
                                            let call_id = frame["callId"]
                                                .as_u64()
                                                .ok_or(ChildError::Protocol)?;
                                            let ctx = PhoneCallCtx {
                                                thread: thread_id,
                                                run_id: goat2_contracts::RunId::new(run_id),
                                                turn_id: turn_id.into(),
                                                cell_id: cell_id.into(),
                                                call_id,
                                                binding,
                                                target_ref: accepted.clone(),
                                                limits: app_limits,
                                                deadline,
                                                secret_requests: secret_requests.clone(),
                                            };
                                            if method.is_effecting() {
                                                landed.lock().unwrap().insert(call_id);
                                            }
                                            let result = phone_engine.call(ctx, method, args).await;
                                            let effect = match &result {
                                                Ok(reply) => reply.effect,
                                                Err(error) => error.effect(),
                                            };
                                            if effect.may_have_landed() {
                                                landed.lock().unwrap().insert(call_id);
                                            } else {
                                                landed.lock().unwrap().remove(&call_id);
                                            }
                                            match result {
                                                Ok(mut reply) => {
                                                    if reply.effect == PhoneEffect::Unknown {
                                                        let err_obj = json!({
                                                            "code": "unknown_outcome",
                                                            "message": "Phone action outcome is unverifiable; physical input may have committed.",
                                                            "nextStep": "Observe the phone in a new cell and clear taint before retrying.",
                                                            "effectStarted": true,
                                                            "nothingSent": false,
                                                            "safety": {"possibleCommit": true}
                                                        });
                                                        record_screen_call(
                                                            &actions,
                                                            &frame,
                                                            &json!({"error": err_obj}),
                                                            call_started,
                                                        );
                                                        read_set.abort_all();
                                                        write_queue.clear();
                                                        if let Some(w) = write_inflight.take() {
                                                            w.handle.abort();
                                                        }
                                                        let _ = send_frame(input, &json!({"t":"abort","cellId":cell_id,"callId":call_id,"reason":"taint_abort","error":err_obj})).await;
                                                        let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                                            loop {
                                                                let f = read_frame_cancel_safe(output, &mut read_buf).await?;
                                                                if f["cellId"] == cell_id && f["t"] == "result" {
                                                                    return Ok::<Value, ChildError>(f);
                                                                }
                                                            }
                                                        })
                                                        .await
                                                        .ok()
                                                        .and_then(Result::ok)
                                                        .unwrap_or_else(|| json!({"t":"result","cellId":cell_id,"status":"aborted","abortReason":"taint_abort","abortCallId":call_id,"poisoned":true,"error":err_obj,"console":[]}));
                                                        if notifications_truncated {
                                                            abort_frame["notificationsTruncated"] =
                                                                json!(true);
                                                        }
                                                        return Ok(ChildRunOutput {
                                                            frame: abort_frame,
                                                            needs_human: None,
                                                            unknown_outcome: Some((
                                                                next_step_index,
                                                                method.wire_name().to_owned(),
                                                            )),
                                                            poisoned: true,
                                                        });
                                                    }
                                                    if method == PhoneMethod::PhoneBind {
                                                        let parsed =
                                                            serde_json::from_value::<PhoneBinding>(
                                                                reply
                                                                    .value
                                                                    .get("binding")
                                                                    .unwrap_or(&reply.value)
                                                                    .clone(),
                                                            );
                                                        match parsed {
                                                            Ok(phone_binding) => {
                                                                let id =
                                                                    crate::util::new_id("phone");
                                                                let reference = json!({"kind":"phone","environmentId":thread,"runId":run_id,"turnId":turn_id,"id":id,"generation":1});
                                                                bindings
                                                                    .lock()
                                                                    .unwrap()
                                                                    .mint_phone(
                                                                        id,
                                                                        reference.clone(),
                                                                        phone_binding,
                                                                    );
                                                                if let Some(object) =
                                                                    reply.value.as_object_mut()
                                                                {
                                                                    object.insert(
                                                                        "targetRef".into(),
                                                                        reference,
                                                                    );
                                                                }
                                                            }
                                                            Err(_) => {
                                                                let resp = json!({"error":{"code":"invalid_binding","message":"The phone engine returned an invalid binding.","effectStarted":reply.effect.may_have_landed(),"nothingSent":!reply.effect.may_have_landed(),"safety":{"possibleCommit":reply.effect.may_have_landed()}}});
                                                                record_screen_call(
                                                                    &actions,
                                                                    &frame,
                                                                    &resp,
                                                                    call_started,
                                                                );
                                                                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":resp["error"]})).await?;
                                                                continue;
                                                            }
                                                        }
                                                    } else {
                                                        let mut table = bindings.lock().unwrap();
                                                        table.learn_phone(
                                                            accepted.as_ref(),
                                                            &reply.value,
                                                        );
                                                        if method == PhoneMethod::PhoneClaimControl
                                                        {
                                                            if let Some(epoch) = reply
                                                                .value
                                                                .get("controlEpoch")
                                                                .and_then(Value::as_u64)
                                                            {
                                                                table.update_phone_epoch(
                                                                    accepted.as_ref(),
                                                                    Some(epoch),
                                                                );
                                                            }
                                                        } else if method
                                                            == PhoneMethod::PhoneReleaseControl
                                                        {
                                                            if let Some(dev_id) = reply
                                                                .value
                                                                .get("deviceId")
                                                                .and_then(Value::as_str)
                                                            {
                                                                table
                                                                    .clear_phone_epochs_for_device(
                                                                        dev_id,
                                                                    );
                                                            } else {
                                                                table.update_phone_epoch(
                                                                    accepted.as_ref(),
                                                                    None,
                                                                );
                                                            }
                                                        } else if method
                                                            == PhoneMethod::PhoneEmergencyStop
                                                        {
                                                            let is_device_scoped = reply
                                                                .value
                                                                .get("scope")
                                                                .and_then(Value::as_str)
                                                                == Some("device");
                                                            if is_device_scoped
                                                                && let Some(dev_id) = reply
                                                                    .value
                                                                    .get("deviceId")
                                                                    .and_then(Value::as_str)
                                                            {
                                                                table
                                                                    .clear_phone_epochs_for_device(
                                                                        dev_id,
                                                                    );
                                                            } else {
                                                                table.clear_all_phone_epochs();
                                                            }
                                                        }
                                                    }
                                                    let wire_resp =
                                                        json!({"result": {"v": reply.value}});
                                                    let size = serde_json::to_vec(&wire_resp)
                                                        .map_or(usize::MAX, |bytes| bytes.len());
                                                    if size > app_limits.return_bytes as usize {
                                                        let landed_flag =
                                                            reply.effect.may_have_landed();
                                                        json!({"error":{"code":"reply_too_large","message":"The phone engine reply exceeded the cell's return limit.","effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                                                    } else if let Some(image) = reply.image.take() {
                                                        let landed_flag =
                                                            reply.effect.may_have_landed();
                                                        let mut held = images.lock().unwrap();
                                                        let total: usize = held
                                                            .iter()
                                                            .map(|i| i.bytes.len())
                                                            .sum();
                                                        let named = reply
                                                            .value
                                                            .get("imageRef")
                                                            .and_then(Value::as_str)
                                                            == Some(image.image_ref.as_str());
                                                        let repeated = held.iter().any(|i| {
                                                            i.image_ref == image.image_ref
                                                        });
                                                        if !image.well_formed()
                                                            || !named
                                                            || repeated
                                                        {
                                                            json!({"error":{"code":"invalid_image","message":"The phone engine returned an image that does not match its reply.","effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                                                        } else if total
                                                            .saturating_add(image.bytes.len())
                                                            > app_limits.image_bytes as usize
                                                        {
                                                            json!({"error":{"code":"image_too_large","message":"The phone screenshot exceeded the cell's image limit.","effectStarted":landed_flag,"nothingSent":!landed_flag,"safety":{"possibleCommit":landed_flag}}})
                                                        } else {
                                                            held.push(image);
                                                            wire_resp
                                                        }
                                                    } else {
                                                        wire_resp
                                                    }
                                                }
                                                Err(error) => {
                                                    let err_resp = serialize_phone_error(&error);
                                                    if error.effect() == PhoneEffect::Unknown {
                                                        record_screen_call(
                                                            &actions,
                                                            &frame,
                                                            &err_resp,
                                                            call_started,
                                                        );
                                                        read_set.abort_all();
                                                        write_queue.clear();
                                                        if let Some(w) = write_inflight.take() {
                                                            w.handle.abort();
                                                        }
                                                        let _ = send_frame(input, &json!({"t":"abort","cellId":cell_id,"callId":call_id,"reason":"taint_abort","error":err_resp["error"]})).await;
                                                        let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                                            loop {
                                                                let f = read_frame_cancel_safe(output, &mut read_buf).await?;
                                                                if f["cellId"] == cell_id && f["t"] == "result" {
                                                                    return Ok::<Value, ChildError>(f);
                                                                }
                                                            }
                                                        })
                                                        .await
                                                        .ok()
                                                        .and_then(Result::ok)
                                                        .unwrap_or_else(|| json!({"t":"result","cellId":cell_id,"status":"aborted","abortReason":"taint_abort","abortCallId":call_id,"poisoned":true,"error":err_resp["error"],"console":[]}));
                                                        if notifications_truncated {
                                                            abort_frame["notificationsTruncated"] =
                                                                json!(true);
                                                        }
                                                        return Ok(ChildRunOutput {
                                                            frame: abort_frame,
                                                            needs_human: None,
                                                            unknown_outcome: Some((
                                                                next_step_index,
                                                                method.wire_name().to_owned(),
                                                            )),
                                                            poisoned: true,
                                                        });
                                                    }
                                                    if method.is_effecting()
                                                        && error.effect().may_have_landed()
                                                    {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    err_resp
                                                }
                                            }
                                        }
                                    };
                                    let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                    reply
                                        .as_object_mut()
                                        .unwrap()
                                        .extend(response.as_object().unwrap().clone());
                                    send_frame(input, &reply).await?;
                                    record_screen_call(&actions, &frame, &response, call_started);
                                    continue;
                                }
                                let app = frame["method"]
                                    .as_str()
                                    .and_then(super::app_port::AppMethod::from_wire);
                                if let (Some(method), Some(engine)) = (app, engine.as_ref()) {
                                    // Collect grouped `Promise.all` desktop batch calls until the
                                    // whole group arrives so `engine.preflight_batch(...)` runs
                                    // atomically BEFORE any member reaches the driver (`DF-604`).
                                    let batch_meta = extract_batch_meta(&frame);
                                    if let Some((index, size)) = batch_meta {
                                        if index == 0 && !pending_batch.is_empty() {
                                            pending_batch.clear();
                                            pending_batch_size = 0;
                                        }
                                        if pending_batch.is_empty() {
                                            pending_batch_size = size;
                                        }
                                        pending_batch.push(PendingBatchCall {
                                            frame,
                                            method,
                                            started: call_started,
                                        });
                                        if pending_batch.len() < pending_batch_size {
                                            continue;
                                        }
                                        let batch_calls = std::mem::take(&mut pending_batch);
                                        pending_batch_size = 0;
                                        use super::app_port::{AppCallCtx, AppReadiness};
                                        let thread_id = goat2_contracts::ThreadId::new(thread);
                                        let ready = match &readiness {
                                            Some(value) => value.clone(),
                                            None => {
                                                let value = engine.readiness(&thread_id).await;
                                                readiness = Some(value.clone());
                                                value
                                            }
                                        };
                                        if let AppReadiness::NotReady { code, next_step } = ready {
                                            for item in batch_calls {
                                                actions.lock().unwrap().note_app(item.method);
                                                let resp = json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false}});
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    item.started,
                                                );
                                            }
                                            continue;
                                        }
                                        if let Some(halted_id) = cell_halted_by {
                                            for item in batch_calls {
                                                actions.lock().unwrap().note_app(item.method);
                                                let resp = not_run_response(halted_id);
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    item.started,
                                                );
                                            }
                                            continue;
                                        }
                                        struct ResolvedBatchItem {
                                            frame: Value,
                                            method: super::app_port::AppMethod,
                                            started: std::time::Instant,
                                            ctx: AppCallCtx,
                                            args: Value,
                                            accepted: Option<Value>,
                                        }
                                        let mut resolved = Vec::with_capacity(batch_calls.len());
                                        let mut stale_error_at: Option<(usize, u64)> = None;
                                        for (idx, item) in batch_calls.iter().enumerate() {
                                            actions.lock().unwrap().note_app(item.method);
                                            let mut args = item.frame["args"]
                                                .as_array()
                                                .and_then(|a| a.first())
                                                .cloned()
                                                .unwrap_or_else(|| json!({}));
                                            let target = item.frame.get("targetRef");
                                            let argument_target = args.get("targetRef");
                                            let binding = bindings.lock().unwrap().resolve(
                                                turn_id,
                                                target,
                                                argument_target,
                                            );
                                            let call_id = item.frame["callId"]
                                                .as_u64()
                                                .ok_or(ChildError::Protocol)?;
                                            if binding.is_none() {
                                                if stale_error_at.is_none() {
                                                    stale_error_at = Some((idx, call_id));
                                                }
                                                continue;
                                            }
                                            if let Some(map) = args.as_object_mut() {
                                                map.remove("targetRef");
                                                map.remove("debug");
                                            }
                                            let accepted = binding.and(target.cloned());
                                            let ctx = AppCallCtx {
                                                thread: thread_id.clone(),
                                                run_id: goat2_contracts::RunId::new(run_id),
                                                turn_id: turn_id.into(),
                                                cell_id: cell_id.into(),
                                                call_id,
                                                binding,
                                                deadline,
                                                target_ref: accepted.clone(),
                                                limits: app_limits,
                                                binding_hints: binding_hints.clone(),
                                            };
                                            resolved.push(ResolvedBatchItem {
                                                frame: item.frame.clone(),
                                                method: item.method,
                                                started: item.started,
                                                ctx,
                                                args,
                                                accepted,
                                            });
                                        }
                                        if let Some((bad_idx, bad_call_id)) = stale_error_at {
                                            for (idx, item) in batch_calls.into_iter().enumerate() {
                                                let resp = if idx == bad_idx {
                                                    json!({"error":{"code":"stale_reference","message":"The app target is no longer valid.","effectStarted":false}})
                                                } else {
                                                    not_run_response(bad_call_id)
                                                };
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    item.started,
                                                );
                                            }
                                            continue;
                                        }
                                        let preflight_inputs: Vec<(
                                            AppCallCtx,
                                            super::app_port::AppMethod,
                                            Value,
                                        )> = resolved
                                            .iter()
                                            .map(|item| {
                                                (item.ctx.clone(), item.method, item.args.clone())
                                            })
                                            .collect();
                                        if let Some(refusals) =
                                            engine.preflight_batch(&preflight_inputs).await
                                        {
                                            for item in resolved {
                                                let resp = refusals
                                                    .iter()
                                                    .find(|(id, _)| *id == item.ctx.call_id)
                                                    .map(|(_, err)| serialize_app_error(err))
                                                    .unwrap_or_else(|| {
                                                        not_run_response(item.ctx.call_id)
                                                    });
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    item.started,
                                                );
                                            }
                                            continue;
                                        }
                                        let mut batch_halted_by: Option<u64> = cell_halted_by;
                                        // C3 fast-path: a preflighted same-target `Promise.all`
                                        // group of >= 2 `press_key` calls dispatches as a single
                                        // `run_steps` driver RPC when the engine supports it.
                                        let press_key_batch_target = if batch_halted_by.is_none()
                                            && resolved.len() >= 2
                                            && resolved.iter().all(|item| {
                                                item.method == super::app_port::AppMethod::PressKey
                                            }) {
                                            let first = resolved[0].ctx.binding;
                                            first.filter(|b| {
                                                b.pid > 0
                                                    && b.window_id > 0
                                                    && resolved
                                                        .iter()
                                                        .all(|item| item.ctx.binding == first)
                                            })
                                        } else {
                                            None
                                        };
                                        let batched_outcomes = if press_key_batch_target.is_some() {
                                            for item in &resolved {
                                                landed.lock().unwrap().insert(item.ctx.call_id);
                                            }
                                            let batch_inputs: Vec<(AppCallCtx, Value)> = resolved
                                                .iter()
                                                .map(|item| (item.ctx.clone(), item.args.clone()))
                                                .collect();
                                            let batch_started = std::time::Instant::now();
                                            match engine.call_press_key_batch(&batch_inputs).await {
                                                Some(outcomes)
                                                    if outcomes.len() == resolved.len() =>
                                                {
                                                    Some((outcomes, batch_started))
                                                }
                                                _ => {
                                                    // Engine fell back to sequential dispatch:
                                                    // unmark speculative landed flags before running
                                                    // steps individually.
                                                    let mut landed_guard = landed.lock().unwrap();
                                                    for item in &resolved {
                                                        landed_guard.remove(&item.ctx.call_id);
                                                    }
                                                    None
                                                }
                                            }
                                        } else {
                                            None
                                        };
                                        if let Some((outcomes, batch_started)) = batched_outcomes {
                                            for (item, result) in resolved.into_iter().zip(outcomes)
                                            {
                                                let step_started = batch_started;
                                                let call_id = item.ctx.call_id;
                                                let effect = match &result {
                                                    Ok(reply) => reply.effect,
                                                    Err(error) => error.effect(),
                                                };
                                                if effect.may_have_landed() {
                                                    landed.lock().unwrap().insert(call_id);
                                                } else {
                                                    landed.lock().unwrap().remove(&call_id);
                                                }
                                                let response = match result {
                                                    Ok(mut reply) => {
                                                        windows_opened.collect(&reply.value);
                                                        bindings.lock().unwrap().learn(
                                                            item.accepted.as_ref(),
                                                            &reply.value,
                                                        );
                                                        let formatted = format_app_reply_response(
                                                            item.method,
                                                            &mut reply,
                                                        );
                                                        if formatted.halts_batch {
                                                            batch_halted_by = Some(call_id);
                                                        }
                                                        if formatted.halts_cell {
                                                            cell_halted_by = Some(call_id);
                                                        }
                                                        let size =
                                                            serde_json::to_vec(&formatted.response)
                                                                .map_or(usize::MAX, |bytes| {
                                                                    bytes.len()
                                                                });
                                                        if size > app_limits.return_bytes as usize {
                                                            let landed =
                                                                reply.effect.may_have_landed();
                                                            json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                        } else {
                                                            formatted.response
                                                        }
                                                    }
                                                    Err(error) => {
                                                        if error.code() == PERMISSION_PENDING {
                                                            actions
                                                                .lock()
                                                                .unwrap()
                                                                .permission_pending = true;
                                                        }
                                                        if batch_halted_by.is_none() {
                                                            batch_halted_by = Some(call_id);
                                                        }
                                                        if error.effect().may_have_landed() {
                                                            cell_halted_by = Some(call_id);
                                                        }
                                                        serialize_app_error(&error)
                                                    }
                                                };
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(response.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &response,
                                                    step_started,
                                                );
                                            }
                                            continue;
                                        }
                                        for item in resolved {
                                            if let Some(halted_id) = batch_halted_by {
                                                let resp = not_run_response(halted_id);
                                                let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                                reply
                                                    .as_object_mut()
                                                    .unwrap()
                                                    .extend(resp.as_object().unwrap().clone());
                                                send_frame(input, &reply).await?;
                                                record_screen_call(
                                                    &actions,
                                                    &item.frame,
                                                    &resp,
                                                    std::time::Instant::now(),
                                                );
                                                continue;
                                            }
                                            let step_started = std::time::Instant::now();
                                            let call_id = item.ctx.call_id;
                                            if item.method.is_effecting() {
                                                landed.lock().unwrap().insert(call_id);
                                            }
                                            let result =
                                                engine.call(item.ctx, item.method, item.args).await;
                                            let effect = match &result {
                                                Ok(reply) => reply.effect,
                                                Err(error) => error.effect(),
                                            };
                                            if effect.may_have_landed() {
                                                landed.lock().unwrap().insert(call_id);
                                            } else {
                                                landed.lock().unwrap().remove(&call_id);
                                            }
                                            let response = match result {
                                                Ok(mut reply) => {
                                                    windows_opened.collect(&reply.value);
                                                    bindings.lock().unwrap().learn(
                                                        item.accepted.as_ref(),
                                                        &reply.value,
                                                    );
                                                    let formatted = format_app_reply_response(
                                                        item.method,
                                                        &mut reply,
                                                    );
                                                    if formatted.halts_batch {
                                                        batch_halted_by = Some(call_id);
                                                    }
                                                    if formatted.halts_cell {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    let size =
                                                        serde_json::to_vec(&formatted.response)
                                                            .map_or(usize::MAX, |bytes| {
                                                                bytes.len()
                                                            });
                                                    if size > app_limits.return_bytes as usize {
                                                        let landed = reply.effect.may_have_landed();
                                                        json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                    } else {
                                                        formatted.response
                                                    }
                                                }
                                                Err(error) => {
                                                    if error.code() == PERMISSION_PENDING {
                                                        actions
                                                            .lock()
                                                            .unwrap()
                                                            .permission_pending = true;
                                                    }
                                                    batch_halted_by = Some(call_id);
                                                    if error.effect().may_have_landed() {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    serialize_app_error(&error)
                                                }
                                            };
                                            let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":item.frame["callId"]});
                                            reply
                                                .as_object_mut()
                                                .unwrap()
                                                .extend(response.as_object().unwrap().clone());
                                            send_frame(input, &reply).await?;
                                            record_screen_call(
                                                &actions,
                                                &item.frame,
                                                &response,
                                                step_started,
                                            );
                                        }
                                        continue;
                                    }

                                    actions.lock().unwrap().note_app(method);
                                    if method.is_effecting()
                                        && let Some(halted_id) = cell_halted_by
                                    {
                                        let response = not_run_response(halted_id);
                                        let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                        reply
                                            .as_object_mut()
                                            .unwrap()
                                            .extend(response.as_object().unwrap().clone());
                                        send_frame(input, &reply).await?;
                                        record_screen_call(
                                            &actions,
                                            &frame,
                                            &response,
                                            call_started,
                                        );
                                        continue;
                                    }
                                    use super::app_port::{AppCallCtx, AppReadiness};
                                    let thread_id = goat2_contracts::ThreadId::new(thread);
                                    let ready = match &readiness {
                                        Some(value) => value.clone(),
                                        None => {
                                            let value = engine.readiness(&thread_id).await;
                                            readiness = Some(value.clone());
                                            value
                                        }
                                    };
                                    let response = match ready {
                                        AppReadiness::NotReady { code, next_step } => {
                                            json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false}})
                                        }
                                        AppReadiness::Ready => {
                                            let mut args = frame["args"]
                                                .as_array()
                                                .and_then(|a| a.first())
                                                .cloned()
                                                .unwrap_or_else(|| json!({}));
                                            let target = frame.get("targetRef");
                                            let argument_target = args.get("targetRef");
                                            let binding = bindings.lock().unwrap().resolve(
                                                turn_id,
                                                target,
                                                argument_target,
                                            );
                                            let targetless = matches!(
                                                method,
                                                super::app_port::AppMethod::ListApps
                                                    | super::app_port::AppMethod::ListWindows
                                                    | super::app_port::AppMethod::ListMenuBarExtras
                                                    | super::app_port::AppMethod::BindApp
                                                    | super::app_port::AppMethod::LaunchApp
                                            );
                                            if ((target.is_some() || argument_target.is_some())
                                                && binding.is_none())
                                                || (target.is_none() && !targetless)
                                            {
                                                record_screen_call(
                                                    &actions,
                                                    &frame,
                                                    &json!({"error":{"code":"stale_reference","effectStarted":false}}),
                                                    call_started,
                                                );
                                                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"stale_reference","message":"The app target is no longer valid.","effectStarted":false}})).await?;
                                                continue;
                                            }
                                            if let Some(args) = args.as_object_mut() {
                                                args.remove("targetRef");
                                                args.remove("debug");
                                            }
                                            let needs_binding = matches!(
                                                method,
                                                super::app_port::AppMethod::BindApp
                                            ) || (matches!(
                                                method,
                                                super::app_port::AppMethod::LaunchApp
                                            ) && args["bind"] == true);
                                            // The ref the host accepted for this call, if any: the
                                            // engine's label and the only ref this reply may raise.
                                            let accepted = binding.and(target.cloned());
                                            if let Some(ref accepted_ref) = accepted
                                                && let Some(target_id) =
                                                    accepted_ref.get("id").and_then(Value::as_str)
                                            {
                                                let target_gen = accepted_ref
                                                    .get("generation")
                                                    .and_then(Value::as_u64)
                                                    .unwrap_or(1)
                                                    .max(1);
                                                let env_id = accepted_ref
                                                    .get("environmentId")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or(thread)
                                                    .to_owned();
                                                bindings.lock().unwrap().record_cursor_target(
                                                    crate::cursor::ScreenTargetRef {
                                                        thread_id: thread_id.clone(),
                                                        id: target_id.to_owned(),
                                                        kind: crate::cursor::ScreenTargetKind::App,
                                                        environment_id: env_id,
                                                        run_id: run_id.to_owned(),
                                                        turn_id: turn_id.to_owned(),
                                                        generation: target_gen,
                                                    },
                                                );
                                            }
                                            let ctx = AppCallCtx {
                                                thread: thread_id,
                                                run_id: goat2_contracts::RunId::new(run_id),
                                                turn_id: turn_id.into(),
                                                cell_id: cell_id.into(),
                                                call_id: frame["callId"]
                                                    .as_u64()
                                                    .ok_or(ChildError::Protocol)?,
                                                binding,
                                                deadline,
                                                target_ref: accepted.clone(),
                                                limits: app_limits,
                                                binding_hints: binding_hints.clone(),
                                            };
                                            let (req_app_name, req_bundle_id) = if matches!(
                                                method,
                                                super::app_port::AppMethod::BindApp
                                                    | super::app_port::AppMethod::LaunchApp
                                            ) {
                                                (
                                                    args.get("name")
                                                        .or_else(|| args.get("appName"))
                                                        .and_then(Value::as_str)
                                                        .map(str::to_owned),
                                                    args.get("bundle_id")
                                                        .or_else(|| args.get("bundleId"))
                                                        .and_then(Value::as_str)
                                                        .map(str::to_owned),
                                                )
                                            } else {
                                                (None, None)
                                            };
                                            let call_id = ctx.call_id;
                                            // Only a call that can change the app can have landed;
                                            // a read-only call (e.g. WaitFor) cancelled mid-await
                                            // must never report possibleCommit.
                                            if method.is_effecting() {
                                                landed.lock().unwrap().insert(call_id);
                                            }
                                            let result = engine.call(ctx, method, args).await;
                                            let effect = match &result {
                                                Ok(reply) => reply.effect,
                                                Err(error) => error.effect(),
                                            };
                                            if effect.may_have_landed() {
                                                landed.lock().unwrap().insert(call_id);
                                            } else {
                                                landed.lock().unwrap().remove(&call_id);
                                            }
                                            match result {
                                                Ok(mut reply) => {
                                                    windows_opened.collect(&reply.value);
                                                    bindings
                                                        .lock()
                                                        .unwrap()
                                                        .learn(accepted.as_ref(), &reply.value);
                                                    // Only record app display labels on successful
                                                    // bind/launch replies (GOAT 1 parity: never
                                                    // read window or element names from other app
                                                    // replies, and never record failed binds).
                                                    if matches!(
                                                        method,
                                                        super::app_port::AppMethod::BindApp
                                                            | super::app_port::AppMethod::LaunchApp
                                                    ) {
                                                        let reply_app_name = reply
                                                            .value
                                                            .get("appName")
                                                            // A bind's reply is the driver's window
                                                            // row, which names its app app_name.
                                                            .or_else(|| reply.value.get("app_name"))
                                                            .or_else(|| reply.value.get("name"))
                                                            .or_else(|| {
                                                                reply
                                                                    .value
                                                                    .get("app")
                                                                    .and_then(|a| a.get("name"))
                                                            })
                                                            .or_else(|| {
                                                                reply
                                                                    .value
                                                                    .get("app")
                                                                    .and_then(|a| a.get("appName"))
                                                            })
                                                            .and_then(Value::as_str);
                                                        let reply_bundle_id = reply
                                                            .value
                                                            .get("bundleId")
                                                            .or_else(|| {
                                                                reply.value.get("bundle_id")
                                                            })
                                                            .or_else(|| {
                                                                reply
                                                                    .value
                                                                    .get("app")
                                                                    .and_then(|a| a.get("bundleId"))
                                                            })
                                                            .or_else(|| {
                                                                reply.value.get("app").and_then(
                                                                    |a| a.get("bundle_id"),
                                                                )
                                                            })
                                                            .and_then(Value::as_str);
                                                        let target_name = reply_app_name
                                                            .or(req_app_name.as_deref());
                                                        let target_bundle = reply_bundle_id
                                                            .or(req_bundle_id.as_deref());
                                                        if target_name.is_some() {
                                                            actions
                                                                .lock()
                                                                .unwrap()
                                                                .note_app_target(
                                                                    target_name,
                                                                    target_bundle,
                                                                );
                                                        }
                                                    }
                                                    if needs_binding {
                                                        let parsed = serde_json::from_value::<
                                                            super::app_port::AppBinding,
                                                        >(
                                                            reply
                                                                .value
                                                                .get("binding")
                                                                .unwrap_or(&reply.value)
                                                                .clone(),
                                                        );
                                                        match parsed {
                                                            Ok(binding) => {
                                                                let id =
                                                                    crate::util::new_id("target");
                                                                let reference = json!({"kind":"app","environmentId":thread,"runId":run_id,"turnId":turn_id,"id":id,"generation":1});
                                                                bindings.lock().unwrap().mint(
                                                                    id,
                                                                    reference.clone(),
                                                                    binding,
                                                                );
                                                                if let Some(object) =
                                                                    reply.value.as_object_mut()
                                                                {
                                                                    object.insert(
                                                                        "targetRef".into(),
                                                                        reference,
                                                                    );
                                                                }
                                                            }
                                                            Err(_) => {
                                                                record_screen_call(
                                                                    &actions,
                                                                    &frame,
                                                                    &json!({"error":{"code":"invalid_binding","effectStarted":reply.effect.may_have_landed()}}),
                                                                    call_started,
                                                                );
                                                                send_frame(input, &json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"invalid_binding","message":"The app engine returned an invalid binding.","effectStarted":reply.effect.may_have_landed()}})).await?;
                                                                continue;
                                                            }
                                                        }
                                                    }
                                                    let formatted = format_app_reply_response(
                                                        method, &mut reply,
                                                    );
                                                    if formatted.halts_cell {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    // Host backstop (owner ruling): a reply larger than
                                                    // the cell's return limit is refused with a typed
                                                    // error, never truncated; the effect still counts.
                                                    let size =
                                                        serde_json::to_vec(&formatted.response)
                                                            .map_or(usize::MAX, |bytes| {
                                                                bytes.len()
                                                            });
                                                    if size > app_limits.return_bytes as usize {
                                                        let landed = reply.effect.may_have_landed();
                                                        json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                    } else if let Some(image) = reply.image.take() {
                                                        // A screenshot travels beside the value (v1
                                                        // reply.image). It must name itself as the
                                                        // value's imageRef, be png/jpeg, be new in this
                                                        // cell and fit the cell's image budget; a refusal
                                                        // keeps the call's effect.
                                                        let landed = reply.effect.may_have_landed();
                                                        let mut held = images.lock().unwrap();
                                                        let total: usize = held
                                                            .iter()
                                                            .map(|i| i.bytes.len())
                                                            .sum();
                                                        let named = reply
                                                            .value
                                                            .get("imageRef")
                                                            .and_then(Value::as_str)
                                                            == Some(image.image_ref.as_str());
                                                        let repeated = held.iter().any(|i| {
                                                            i.image_ref == image.image_ref
                                                        });
                                                        if !image.well_formed()
                                                            || !named
                                                            || repeated
                                                        {
                                                            json!({"error":{"code":"invalid_image","message":"The app engine returned an image that does not match its reply.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                        } else if total
                                                            .saturating_add(image.bytes.len())
                                                            > app_limits.image_bytes as usize
                                                        {
                                                            json!({"error":{"code":"image_too_large","message":"The screenshot exceeded the cell's image limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                        } else {
                                                            held.push(image);
                                                            formatted.response
                                                        }
                                                    } else {
                                                        formatted.response
                                                    }
                                                }
                                                Err(error) => {
                                                    if error.code() == PERMISSION_PENDING {
                                                        actions
                                                            .lock()
                                                            .unwrap()
                                                            .permission_pending = true;
                                                    }
                                                    if method.is_effecting()
                                                        && error.effect().may_have_landed()
                                                    {
                                                        cell_halted_by = Some(call_id);
                                                    }
                                                    serialize_app_error(&error)
                                                }
                                            }
                                        }
                                    };
                                    let mut reply = json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                                    reply
                                        .as_object_mut()
                                        .unwrap()
                                        .extend(response.as_object().unwrap().clone());
                                    send_frame(input, &reply).await?;
                                    record_screen_call(&actions, &frame, &response, call_started);
                                    continue;
                                }
                                let error = if app.is_some() {
                                    json!({"code":"computer_use_unavailable", "message":"Computer use is not available on this device yet", "effectStarted":false, "nextStep":"Computer use is not available on this device yet"})
                                } else {
                                    json!({"code":"unavailable", "message":"screen targets are not connected yet", "effectStarted":false, "nextStep":"Connect a screen target."})
                                };
                                let response = json!({"error":error});
                                send_frame(input, &json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":error})).await?;
                                record_screen_call(&actions, &frame, &response, call_started);
                                None
                            }
                            _ => {
                                read_set.abort_all();
                                if let Some(w) = write_inflight.take() {
                                    w.handle.abort();
                                }
                                return Err(ChildError::Protocol);
                            }
                        }
                    }
                };

                if let Some(done) = completed_goat {
                    let ctx = code_ctx
                        .as_ref()
                        .expect("code_ctx present for goat.* completions");
                    match done.outcome {
                        super::goat_port::GoatCallOutcome::Ok { value } => {
                            match prepare_code_tool_reply(
                                value,
                                done.is_read,
                                code_limits.return_bytes,
                            ) {
                                PreparedCodeReply::Value(bounded) => {
                                    if let (Some(step), Some(fp), Some(key)) =
                                        (done.step_index, done.fingerprint, done.key)
                                        && ctx
                                            .journal
                                            .record_completed(
                                                thread,
                                                &ctx.lineage_id,
                                                step,
                                                &done.path,
                                                fp,
                                                key,
                                                bounded.clone(),
                                            )
                                            .is_err()
                                    {
                                        return Err(ChildError::Protocol);
                                    }
                                    send_frame(
                                        input,
                                        &json!({
                                            "t": "reply",
                                            "cellId": cell_id,
                                            "callId": done.call_id,
                                            "result": {"v": bounded}
                                        }),
                                    )
                                    .await?;
                                }
                                PreparedCodeReply::Error { error, original } => {
                                    if let (Some(step), Some(fp), Some(key)) =
                                        (done.step_index, done.fingerprint, done.key)
                                        && ctx
                                            .journal
                                            .record_completed(
                                                thread,
                                                &ctx.lineage_id,
                                                step,
                                                &done.path,
                                                fp,
                                                key,
                                                original,
                                            )
                                            .is_err()
                                    {
                                        return Err(ChildError::Protocol);
                                    }
                                    send_frame(
                                        input,
                                        &json!({
                                            "t": "reply",
                                            "cellId": cell_id,
                                            "callId": done.call_id,
                                            "error": error
                                        }),
                                    )
                                    .await?;
                                }
                            }
                            if !done.is_read
                                && write_inflight.is_none()
                                && let Some(next_write) = write_queue.pop_front()
                            {
                                write_inflight = Some(spawn_write_task(
                                    next_write,
                                    thread,
                                    &ctx.lineage_id,
                                    ctx.journal.clone(),
                                    ctx.port.clone(),
                                    landed.clone(),
                                ));
                            }
                        }
                        super::goat_port::GoatCallOutcome::Error {
                            code,
                            reason,
                            message,
                            retryable,
                            effect_started,
                        } => {
                            if effect_started
                                && let (Some(step), Some(fp), Some(key)) =
                                    (done.step_index, done.fingerprint, done.key)
                                && ctx
                                    .journal
                                    .record_unknown_outcome(
                                        thread,
                                        &ctx.lineage_id,
                                        step,
                                        &done.path,
                                        fp,
                                        key,
                                    )
                                    .is_err()
                            {
                                return Err(ChildError::Protocol);
                            }
                            send_frame(
                                input,
                                &json!({
                                    "t": "reply",
                                    "cellId": cell_id,
                                    "callId": done.call_id,
                                    "error": {
                                        "code": code,
                                        "reason": reason,
                                        "message": message,
                                        "retryable": retryable,
                                        "effectStarted": effect_started,
                                        "safety": {"possibleCommit": effect_started}
                                    }
                                }),
                            )
                            .await?;
                            if !done.is_read
                                && write_inflight.is_none()
                                && let Some(next_write) = write_queue.pop_front()
                            {
                                write_inflight = Some(spawn_write_task(
                                    next_write,
                                    thread,
                                    &ctx.lineage_id,
                                    ctx.journal.clone(),
                                    ctx.port.clone(),
                                    landed.clone(),
                                ));
                            }
                        }
                        super::goat_port::GoatCallOutcome::NeedsHuman { handoff, next } => {
                            // Triple-guard abort:
                            // 1. Immediately cancel all in-flight reads & stop admitting new writes.
                            read_set.abort_all();
                            write_queue.clear();

                            // 2. Immediately send uncatchable `abort` frame to child and wait
                            //    briefly (<= 500ms) for its `result` frame.
                            let _ = send_frame(
                                input,
                                &json!({
                                    "t": "abort",
                                    "cellId": cell_id,
                                    "callId": done.call_id,
                                    "reason": "needs_human"
                                }),
                            )
                            .await;
                            let mut abort_frame = timeout(NEEDS_HUMAN_ABORT_WAIT, async {
                                loop {
                                    let f = read_frame_cancel_safe(output, &mut read_buf).await?;
                                    if f["cellId"] == cell_id && f["t"] == "result" {
                                        return Ok::<Value, ChildError>(f);
                                    }
                                }
                            })
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or_else(|| {
                                json!({
                                    "t": "result",
                                    "cellId": cell_id,
                                    "status": "aborted",
                                    "console": []
                                })
                            });
                            if notifications_truncated {
                                abort_frame["notificationsTruncated"] = json!(true);
                            }

                            // 3. If a write was ALREADY in flight when a concurrent read triggered
                            //    `NeedsHuman`, NEVER abort it blindly: await it bounded by the
                            //    remaining cell wall clock so its outcome is journaled accurately
                            //    (completed -> replayable without double execution; effect_started
                            //    error / timeout -> marked `unknown_outcome` so resume fails closed).
                            if let Some(mut inflight) = write_inflight.take() {
                                let wait_left =
                                    deadline.saturating_duration_since(tokio::time::Instant::now());
                                if let Ok(Ok(write_done)) =
                                    timeout(wait_left, &mut inflight.handle).await
                                {
                                    inflight.mark_settled();
                                    match write_done.outcome {
                                        super::goat_port::GoatCallOutcome::Ok { value } => {
                                            if ctx
                                                .journal
                                                .record_completed(
                                                    thread,
                                                    &ctx.lineage_id,
                                                    inflight.step_index,
                                                    &inflight.path,
                                                    inflight.fingerprint.clone(),
                                                    inflight.key.clone(),
                                                    value,
                                                )
                                                .is_err()
                                            {
                                                return Err(ChildError::Protocol);
                                            }
                                        }
                                        super::goat_port::GoatCallOutcome::Error {
                                            effect_started: false,
                                            ..
                                        }
                                        | super::goat_port::GoatCallOutcome::NeedsHuman {
                                            ..
                                        } => {
                                            landed.lock().unwrap().remove(&inflight.call_id);
                                        }
                                        super::goat_port::GoatCallOutcome::Error {
                                            effect_started: true,
                                            ..
                                        } => {
                                            if ctx
                                                .journal
                                                .record_unknown_outcome(
                                                    thread,
                                                    &ctx.lineage_id,
                                                    inflight.step_index,
                                                    &inflight.path,
                                                    inflight.fingerprint.clone(),
                                                    inflight.key.clone(),
                                                )
                                                .is_err()
                                            {
                                                return Err(ChildError::Protocol);
                                            }
                                            landed.lock().unwrap().insert(inflight.call_id);
                                        }
                                    }
                                }
                                // On timeout or JoinError, `inflight` drops with `settled == false`:
                                // `InFlightWrite::drop` aborts the handle, marks `landed`, and
                                // durably records `unknown_outcome` in the SQLite journal.
                            }

                            let possibly_landed_call_ids: Vec<u64> =
                                landed.lock().unwrap().iter().copied().collect();
                            let blocked_step = done.step_index.unwrap_or(0);
                            let raw_args_summary = super::journal::canonical_json(&done.args);
                            let cell_abort = ctx.journal.abort_summary(
                                thread,
                                &ctx.lineage_id,
                                blocked_step,
                                &done.path,
                                done.line,
                                Some(&raw_args_summary),
                                possibly_landed_call_ids,
                                |s| ctx.port.redact_text(s),
                            );
                            if let (Some(fp), Some(key)) = (done.fingerprint, done.key) {
                                ctx.journal.record_blocked(
                                    thread,
                                    &ctx.lineage_id,
                                    blocked_step,
                                    &done.path,
                                    fp,
                                    key,
                                    handoff.handoff_id.clone(),
                                    done.line,
                                    cell_abort.blocked_call.args_summary.clone(),
                                );
                            }
                            let completed_steps =
                                ctx.journal.completed_steps_meta(thread, &ctx.lineage_id);
                            return Ok(ChildRunOutput {
                                frame: abort_frame,
                                needs_human: Some(Box::new(
                                    super::goat_port::CellNeedsHumanAbort {
                                        handoff,
                                        next,
                                        blocked_step,
                                        blocked_path: done.path,
                                        blocked_line: done.line,
                                        blocked_args: done.args,
                                        cell_abort,
                                        completed_steps,
                                    },
                                )),
                                unknown_outcome: None,
                                poisoned: true,
                            });
                        }
                    }
                }
            }
        };
        match timeout(remaining, work).await {
            Ok(Ok(result)) => {
                if result.poisoned || result.needs_human.is_some() {
                    self.kill().await;
                }
                Ok(result)
            }
            Ok(Err(e)) => {
                self.kill().await;
                Err(e)
            }
            Err(_) => {
                self.kill().await;
                Err(ChildError::Deadline)
            }
        }
    }
}

impl Drop for ScreenChild {
    fn drop(&mut self) {
        self.kill_group();
    }
}

#[cfg(test)]
mod receipt_tests;

#[cfg(all(test, target_os = "linux"))]
mod tests;

/// The cell's priority is lowered from the host after the spawn on every Unix (the Linux-only
/// module above also checks it with the real cell): a protocol-speaking fake runs 10 below the
/// spawning thread, in its own process group. std starts the real cell without forking.
#[cfg(all(test, unix))]
mod spawn_priority_tests;

#[cfg(all(test, unix))]
mod site_note_delivery_tests;
