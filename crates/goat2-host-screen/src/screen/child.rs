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

mod app_batch;
mod app_call;
mod bindings;
mod call_log;
mod cell_loop;
mod code_reply;
mod cursor_call;
mod goat_call;
mod goat_done;
mod phone_call;
mod replies;
mod shot_dedupe;
pub(super) mod tab_call;
mod wire;
mod write_task;
pub(super) use self::bindings::Bindings;
use self::bindings::*;
use self::call_log::*;
use self::cell_loop::*;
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

#[cfg(not(windows))]
type ChildInput = ChildStdin;
#[cfg(windows)]
type ChildInput = tokio::fs::File;
#[cfg(not(windows))]
type ChildOutput = ChildStdout;
#[cfg(windows)]
type ChildOutput = tokio::fs::File;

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
    /// The child's own `fatal` frame, sent before any guest code: it names the isolation step that failed.
    #[error("screen child refused to start: {0}")]
    Refused(String),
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
    browser_policy: Arc<dyn super::browser_policy::BrowserPolicySource>,
    phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
    /// The surfaces the running cell holds.
    lanes: Option<Arc<super::lanes::CellLanes>>,
    surface_policy: Option<super::supervisor::SurfacePolicy>,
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
                browser_policy: Arc::new(super::browser_policy::DenyAllBrowserPolicy),
                phone_engine: None,
                lanes: None,
                surface_policy: None,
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
                browser_policy: Arc::new(super::browser_policy::DenyAllBrowserPolicy),
                phone_engine: None,
                lanes: None,
                surface_policy: None,
            }
        };
        let handshake = async {
            let hello = session.read_frame().await?;
            if hello["t"] != "hello" || hello["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            session.send(&json!({"t":"boot", "version":1})).await?;
            let ready = session.read_frame().await?;
            if ready["t"] == "fatal"
                && let Some(message) = ready["message"].as_str()
            {
                return Err(ChildError::Refused(message.chars().take(200).collect()));
            }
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

    pub(super) fn kill_group(&self) {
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
            super::win_sandbox::platform::process_alive_from_wait(wait)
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

    /// The live agent browser policy the supervisor installs before each cell (deny-all until set).
    pub(super) fn set_browser_policy(
        &mut self,
        browser_policy: Arc<dyn super::browser_policy::BrowserPolicySource>,
    ) {
        self.browser_policy = browser_policy;
    }

    pub(super) fn set_phone_engine(
        &mut self,
        phone_engine: Option<Arc<dyn super::phone_port::PhoneEngine>>,
    ) {
        self.phone_engine = phone_engine;
    }

    pub(super) fn set_lanes(&mut self, lanes: Option<Arc<super::lanes::CellLanes>>) {
        self.lanes = lanes;
    }

    pub(super) fn set_surface_policy(&mut self, policy: Option<super::supervisor::SurfacePolicy>) {
        self.surface_policy = policy;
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
        let readiness: Option<super::app_port::AppReadiness> = None;
        let phone_readiness: Option<super::phone_port::PhoneReadiness> = None;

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
        let call_budget = CallBudget::new(effective_calls_max);

        // Read-lane concurrency semaphore (up to 32 in Code mode; wait time counts against wall_ms).
        let read_concurrency = code_limits.pending_calls as usize;
        let read_sem = Arc::new(Semaphore::new(read_concurrency));

        let per_tool_counts: HashMap<String, u32> = HashMap::new();
        let cell_task_count: u32 = 0;
        let next_step_index: u32 = 0;
        let notify_count = 0u32;
        let notify_bytes = 0usize;
        let notifications_truncated = false;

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
        let last_call_id = 0u64;
        {
            let stale_targets = {
                let mut table = bindings.lock().unwrap();
                if table.turn != turn_id {
                    table.turn = turn_id.into();
                    table.refs.clear();
                    table.phones.clear();
                    table.tabs.clear();
                    table.tab_ids.clear();
                    table.shot_hashes.clear();
                    table.shown_shots.clear();
                    table.last_shots.clear();
                    table.attached_shots.clear();
                    table.long_reads.clear();
                    table.phone_cursor_cache.clear();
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
        let browser_policy = self.browser_policy.clone();
        let phone_engine = self.phone_engine.clone();
        let lanes = self.lanes.clone();
        let surface_policy = self.surface_policy.clone();
        let env = CellEnv {
            thread,
            run_id,
            turn_id,
            cell_id,
            mode,
            code_ctx: &code_ctx,
            engine: &engine,
            tab_port: &tab_port,
            cursor_phases: &cursor_phases,
            secret_requests: &secret_requests,
            secret_policy,
            vault_policy: &vault_policy,
            emergency_stop: &emergency_stop,
            bindings: &bindings,
            landed: &landed,
            images: &images,
            actions: &actions,
            binding_hints,
            upload_roots,
            site_notes,
            browser_policy: &*browser_policy,
            phone_engine: &phone_engine,
            lanes: lanes.as_deref(),
            surface_policy: &surface_policy,
            code_limits,
            app_limits,
            read_sem: &read_sem,
            deadline,
            brain_deadline,
        };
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

            let mut state = CellState {
                cell_halted_by: None,
                halt_lift: None,
                pending_batch_size: 0,
                pending_batch: Vec::new(),
                windows_opened: OpenedWindowsTracker::default(),
                write_inflight: None,
                write_queue: VecDeque::new(),
                read_set: JoinSet::new(),
                read_buf: Vec::new(),
                input,
                output,
                call_budget,
                per_tool_counts,
                cell_task_count,
                next_step_index,
                notify_count,
                notify_bytes,
                notifications_truncated,
                last_call_id,
                readiness,
                phone_readiness,
            };
            state.run(&env).await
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

#[cfg(all(test, unix))]
mod halt_recovery_tests;

#[cfg(all(test, unix))]
mod halt_interlock_tests;
