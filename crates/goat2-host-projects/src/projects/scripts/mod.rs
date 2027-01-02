//! Project lifecycle scripts (`runOnSettle` and `runAsCheck`, lane P5-P).
//!
//! Lifted from GOAT v1 at `916b5ccc1b2` (zero overlap with `worktree/setup_script.rs` `P5-W`):
//! - Role selectors & env: `packages/shared/src/projectScripts.ts:96-138` (`settleProjectScript`,
//!   `checkProjectScript`, `projectScriptRuntimeEnv`).
//! - `runOnSettle`: `apps/server/src/orchestration-v2/ThreadSettlementService.ts:829-879` and
//!   `apps/server/src/orchestration-v2/settlementMissingWorktree.ts:7-22`.
//!   Runs after manual or automatic thread settlement, only for worktree threads (shared checkouts
//!   skip it), skips if worktree is missing or shared with an unsettled thread (or any thread when
//!   the settling thread is a subagent/worker), deduped per `(threadId, settledAt)`, non-blocking,
//!   and never rolls back settlement on failure.
//! - `runAsCheck`: `apps/server/src/threadResults/ObservedCheckService.ts:29-310` and
//!   `packages/contracts/src/threadResultEvidence.ts:19-31`.
//!   Runs automatically after a run completes (`RunOutcome::Completed`), at most once per
//!   `(threadId, runId)`, skips shared checkouts unless `checkInSharedCheckout == true`, skips
//!   missing worktrees, records bounded redacted output tail (40 lines / 4,000 UTF-16 code units),
//!   enforces a 10-minute timeout, and marks stale `running` entries `interrupted` on restart.

//!
//! Moved out of goat2-host-core (Wave B); the glue that takes the running host (`impl Host`,
//! `on_thread_settled`, `on_run_completed`) stays there at `goat2_host_core::projects::scripts`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(any(unix, windows))]
use std::time::Instant;

use goat2_contracts::{ProjectScript, RunId, ThreadId};
use serde::{Deserialize, Serialize};

use super::paths;
pub use super::script_lifecycle::ScriptEpochs;
use super::script_lifecycle::{ScriptEpochTable, TrackedChildTarget, reap_if_exited};

// The observed-checks ledger and the script runner, split out of this file (Wave B).
#[cfg(unix)]
mod fenced;
mod ledger;
mod runner;

use runner::stop_tracked_child;
pub use runner::{LineSink, ScriptOutcome, run_shell_script, run_shell_script_with_env};

/// v1 `OBSERVED_CHECK_TIMEOUT_MS` (`ObservedCheckService.ts:30`): 10 minutes.
pub const OBSERVED_CHECK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// v1 `OBSERVED_CHECK_OUTPUT_TAIL_LINES` (`ObservedCheckService.ts:31`).
pub const OBSERVED_CHECK_OUTPUT_TAIL_LINES: usize = 40;
/// v1 `OBSERVED_CHECK_OUTPUT_TAIL_CHARS` (`ObservedCheckService.ts:32`).
pub const OBSERVED_CHECK_OUTPUT_TAIL_CHARS: usize = 4_000;
/// File storing observed check records under `<dataDir>`.
pub const OBSERVED_CHECKS_FILE_NAME: &str = "observed-checks.json";

const OBSERVED_CHECKS_FILE_VERSION: u32 = 1;
const OBSERVED_CHECKS_MAX: usize = 2_000;
#[cfg(any(unix, windows))]
const PARTIAL_LINE_MAX: usize = 4_096;
#[cfg(any(unix, windows))]
const EXIT_DRAIN: Duration = Duration::from_secs(1);
/// How long a sandboxed script's launcher may take to exec the program (it reads the policy and
/// applies the sandbox: milliseconds) before the start is reported as failed.
#[cfg(unix)]
const SANDBOX_LAUNCH_WAIT: Duration = Duration::from_secs(10);

/// v1 `settleProjectScript` (`packages/shared/src/projectScripts.ts:123-125`).
pub fn settle_project_script(scripts: &[ProjectScript]) -> Option<&ProjectScript> {
    scripts.iter().find(|s| s.run_on_settle == Some(true))
}

/// v1 `checkProjectScript` (`packages/shared/src/projectScripts.ts:136-138`).
pub fn check_project_script(scripts: &[ProjectScript]) -> Option<&ProjectScript> {
    scripts.iter().find(|s| s.run_as_check == Some(true))
}

/// Returns every project script configured with `stop_on_settle == Some(true)`.
pub fn stop_on_settle_scripts(scripts: &[ProjectScript]) -> Vec<&ProjectScript> {
    scripts
        .iter()
        .filter(|s| s.stop_on_settle == Some(true))
        .collect()
}

/// Snapshot of a tracked project script process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningScriptProcess {
    pub thread_id: ThreadId,
    pub worktree_path: String,
    pub script_id: String,
    pub pid: u32,
    pub stop_on_settle: bool,
}

/// Owned live child process tracked by the host so settlement can stop and reap it safely
/// without any PID-reuse race.
pub struct TrackedScriptProcess {
    pub thread_id: ThreadId,
    pub worktree_path: String,
    pub script_id: String,
    pub pgid: u32,
    pub stop_on_settle: bool,
    pub child: Arc<Mutex<Option<tokio::process::Child>>>,
    pub reaped: Arc<AtomicBool>,
    /// Set by the stops (thread stop, delete, settle), unlike [Self::reaped] after a natural exit.
    pub stopped: Arc<AtomicBool>,
    /// For a start behind the Vault fence.
    #[cfg(unix)]
    launching: Option<Arc<fenced::Launching>>,
    _sandbox_temp_dir: Option<crate::sandbox::SandboxTempDir>,
    #[cfg(windows)]
    _windows_job_guard: Option<goat2_sandbox::WindowsJobGuard>,
    /// The project secrets this script got, redacted from stored text while it is tracked (P15-PR5).
    _live_secrets: goat2_host_secrets::LiveSecrets,
}

impl TrackedScriptProcess {
    fn snapshot(&self) -> RunningScriptProcess {
        RunningScriptProcess {
            thread_id: self.thread_id.clone(),
            worktree_path: self.worktree_path.clone(),
            script_id: self.script_id.clone(),
            pid: self.pgid,
            stop_on_settle: self.stop_on_settle,
        }
    }

    fn try_reap_if_exited(&self) -> bool {
        #[cfg(unix)]
        if (self.launching.as_ref()).is_some_and(|launching| !launching.is_over()) {
            return false;
        }
        reap_if_exited(&self.child, &self.reaped).is_some()
    }

    /// A stop of the thread took it out of the registry.
    fn mark_stopped(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        if let Some(launching) = &self.launching {
            launching.stop();
        }
    }
}

/// Handle returned by [`ProjectScripts::spawn_tracked_script`] for observing or stopping a
/// tracked child process.
#[derive(Clone)]
pub struct TrackedScriptHandle {
    pub pid: u32,
    pub pgid: u32,
    child: Arc<Mutex<Option<tokio::process::Child>>>,
    reaped: Arc<AtomicBool>,
}

impl TrackedScriptHandle {
    /// Returns `true` if the child has already exited and been reaped (polling `try_wait` once
    /// if still held).
    pub fn is_reaped(&self) -> bool {
        reap_if_exited(&self.child, &self.reaped).is_some()
    }

    /// Terminates (if still alive) and reaps this child process safely without PID reuse risk.
    pub async fn stop_and_reap(&self) -> bool {
        stop_tracked_child(&self.child, self.pgid, &self.reaped).await
    }

    /// Waits cooperatively until the tracked child exits (or is stopped and reaped by
    /// `stop_and_reap`), returning its exit code if observed before external reaping.
    pub async fn wait_exit(&self) -> Option<i32> {
        loop {
            if let Some(code) = reap_if_exited(&self.child, &self.reaped) {
                return code;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Waits (bounded by `timeout`) for this child to reach the exited-unreaped state using
    /// POSIX `waitid(..., WEXITED | WNOHANG | WNOWAIT)` so tests on both Linux and macOS can
    /// prove exit without reaping the child or relying on fixed sleeps.
    #[cfg(all(any(test, feature = "test-support"), unix))]
    pub async fn wait_exited_unreaped(&self, timeout: Duration) {
        let start = Instant::now();
        while start.elapsed() < timeout {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let rc = unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if rc == 0 {
                // On POSIX, waitid with WNOHANG leaves si_pid == 0 when the child has not exited yet.
                let exited_pid = unsafe { info.si_pid() };
                if exited_pid == self.pid as libc::pid_t {
                    return;
                }
            } else {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::ECHILD) {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "tracked child pid {} did not exit within {:?}",
            self.pid, timeout
        );
    }
}

/// v1 `appendOutputTail` (`ObservedCheckService.ts:83-90`): keeps the last lines a check printed,
/// bounded in both line count (40) and UTF-16 code units (4,000, matching JS `.length`).
/// A script's environment overrides whose entries from `from` on are secret values: those are zeroed
/// when this drops (the child and the OS keep their own copies).
struct ZeroSecretVars {
    vars: Vec<(String, String)>,
    from: usize,
}

impl Drop for ZeroSecretVars {
    fn drop(&mut self) {
        for (_, value) in self.vars.iter_mut().skip(self.from) {
            let mut bytes = std::mem::take(value).into_bytes();
            bytes.fill(0);
            std::hint::black_box(&mut bytes);
        }
    }
}

pub fn append_output_tail(lines: &mut Vec<String>, line: String) {
    lines.push(line);
    if lines.len() > OBSERVED_CHECK_OUTPUT_TAIL_LINES {
        lines.remove(0);
    }
    let mut total: usize = lines
        .iter()
        .map(|entry| entry.encode_utf16().count() + 1)
        .sum();
    while lines.len() > 1 && total > OBSERVED_CHECK_OUTPUT_TAIL_CHARS {
        let removed = lines.remove(0);
        total = total.saturating_sub(removed.encode_utf16().count() + 1);
    }
}

/// Status of an observed check row (v1 `ObservedCheckService.ts:34-43`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedCheckStatus {
    Running,
    Completed,
    TimedOut,
    Interrupted,
    Skipped,
    /// Internal disposition: no script ran and no pass is implied.
    NotRun,
}

/// Why an observed check was skipped (v1 `threadResultEvidence.ts:24`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObservedCheckSkipReason {
    SharedCheckout,
    WorktreeMissing,
}

/// Observed check evidence for one run (v1 `ThreadResultObservedCheck`, `threadResultEvidence.ts:19-31`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedCheck {
    pub status: ObservedCheckStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<ObservedCheckSkipReason>,
    pub command: String,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tail: Option<String>,
}

/// Result of reading a run's observed check state (v1 `readObservedCheckState`, `ObservedCheckService.ts:55-76`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedCheckState {
    pub check: Option<ObservedCheck>,
    pub pending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObservedCheckEntry {
    thread_id: ThreadId,
    run_id: RunId,
    check: ObservedCheck,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObservedChecksFile {
    version: u32,
    entries: Vec<ObservedCheckEntry>,
}

impl Default for ObservedChecksFile {
    fn default() -> Self {
        Self {
            version: OBSERVED_CHECKS_FILE_VERSION,
            entries: Vec::new(),
        }
    }
}

struct ChecksState {
    file: ObservedChecksFile,
    /// `(thread_id, run_id)` pairs whose `on_run_completed` task has been spawned but has not
    /// claimed its row yet. Absent entries outside `in_flight` report `pending: false` immediately
    /// (covering crash-before-claim, evicted entries, and non-completed runs).
    in_flight: HashSet<(ThreadId, RunId)>,
}

/// Host state for project lifecycle scripts (`runOnSettle` dedupe + `stop_on_settle` process
/// tracking + `runAsCheck` durable ledger).
pub struct ProjectScripts {
    /// Per-thread `settledAt` timestamp of the last settlement script execution.
    settle_action_run_at: Mutex<HashMap<ThreadId, String>>,
    /// Owned live script child handles eligible for `stop_on_settle` termination.
    running_scripts: Mutex<Vec<TrackedScriptProcess>>,
    /// Bumped and read under `running_scripts` (lock order: `running_scripts`, then this).
    script_epochs: ScriptEpochTable,
    checks_path: PathBuf,
    checks: Mutex<ChecksState>,
    /// The sandbox for scripts; None reads it from the environment at each start.
    sandbox: Option<crate::sandbox::HostSandboxConfig>,
}

impl ProjectScripts {
    /// Open the observed-checks ledger under `data_dir`. Any stale `running` entries left by a
    /// previous host process are marked `interrupted` (v1 `ObservedCheckService.ts:285-290`).
    /// Never fails host startup: a missing or corrupt file logs a warning and starts empty.
    pub fn open(data_dir: &Path) -> Self {
        let checks_path = data_dir.join(OBSERVED_CHECKS_FILE_NAME);
        let mut file = match fs::read(&checks_path) {
            Ok(bytes) => match serde_json::from_slice::<ObservedChecksFile>(&bytes) {
                Ok(parsed) if parsed.version == OBSERVED_CHECKS_FILE_VERSION => parsed,
                Ok(parsed) => {
                    tracing::warn!(
                        path = %checks_path.display(),
                        version = parsed.version,
                        "unsupported observed-checks.json version; starting empty"
                    );
                    ObservedChecksFile::default()
                }
                Err(err) => {
                    tracing::warn!(
                        path = %checks_path.display(),
                        %err,
                        "failed to parse observed-checks.json; starting empty"
                    );
                    ObservedChecksFile::default()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => ObservedChecksFile::default(),
            Err(err) => {
                tracing::warn!(
                    path = %checks_path.display(),
                    %err,
                    "failed to read observed-checks.json; starting empty"
                );
                ObservedChecksFile::default()
            }
        };
        let mut dirty = false;
        for entry in &mut file.entries {
            if entry.check.status == ObservedCheckStatus::Running {
                entry.check.status = ObservedCheckStatus::Interrupted;
                dirty = true;
            }
        }
        let this = Self {
            settle_action_run_at: Mutex::new(HashMap::new()),
            running_scripts: Mutex::new(Vec::new()),
            script_epochs: ScriptEpochTable::default(),
            checks_path,
            checks: Mutex::new(ChecksState {
                file,
                in_flight: HashSet::new(),
            }),
            sandbox: None,
        };
        if dirty {
            let guard = this.checks.lock().unwrap_or_else(|p| p.into_inner());
            this.persist_locked(&guard.file);
        }
        this
    }

    /// Run scripts under `sandbox` instead of the configuration in the environment.
    pub fn with_sandbox(mut self, sandbox: crate::sandbox::HostSandboxConfig) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    /// The thread's [ScriptEpochs] now: read it before checking that a script may start (the
    /// thread exists, is not archived) and pass it to [Self::spawn_tracked_script].
    pub fn script_epochs(&self, thread_id: &ThreadId) -> ScriptEpochs {
        self.script_epochs.get(thread_id)
    }

    /// Terminates and reaps every tracked running script owned by `thread_id` (used during thread
    /// deletion so held [`TrackedScriptHandle`] waiters exit immediately and release worktree
    /// leases).
    pub async fn stop_all_for_thread(&self, thread_id: &ThreadId) -> usize {
        let mut stopped = 0usize;
        for (child, pgid, reaped) in self.take_thread_scripts(thread_id, false) {
            if stop_tracked_child(&child, pgid, &reaped).await {
                stopped += 1;
            }
        }
        stopped
    }

    /// Takes `thread_id`'s tracked scripts out of the registry, marked stopped (all of them, or
    /// with `skip_exited` only those still running), reaps other exited ones and counts a stop.
    fn take_thread_scripts(
        &self,
        thread_id: &ThreadId,
        skip_exited: bool,
    ) -> Vec<TrackedChildTarget> {
        let mut guard = self
            .running_scripts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.script_epochs.bump(thread_id, false);
        let (mut taken, mut remaining) = (Vec::new(), Vec::with_capacity(guard.len()));
        for entry in guard.drain(..) {
            if &entry.thread_id != thread_id {
                if !entry.try_reap_if_exited() {
                    remaining.push(entry);
                }
                continue;
            }
            entry.mark_stopped();
            if !(skip_exited && entry.try_reap_if_exited()) {
                taken.push((entry.child, entry.pgid, entry.reaped));
            }
        }
        *guard = remaining;
        taken
    }

    /// Clear in-memory settle dedupe and tracked script entries when a thread is deleted.
    /// Any remaining tracked child for `thread_id` is terminated so no untracked process or
    /// worktree lease outlives thread deletion.
    pub fn forget_thread(&self, thread_id: &ThreadId) {
        self.settle_action_run_at
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(thread_id);
        let doomed = self.take_thread_scripts(thread_id, true);
        if doomed.is_empty() {
            return;
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                for (child, pgid, reaped) in doomed {
                    let _ = stop_tracked_child(&child, pgid, &reaped).await;
                }
            });
        } else {
            for (child, pgid, reaped) in doomed {
                #[cfg(not(unix))]
                let _ = pgid;
                let mut slot = child.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(mut c) = slot.take() {
                    #[cfg(unix)]
                    if pgid > 0 && pgid != std::process::id() {
                        let _ = unsafe { libc::kill(-(pgid as libc::pid_t), libc::SIGKILL) };
                    }
                    let _ = c.start_kill();
                }
                reaped.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Spawns a project script command in its own process group, stores its owned
    /// `tokio::process::Child` handle in the registry (preventing OS PID reuse while tracked),
    /// and returns a [`TrackedScriptHandle`]. `since` is [Self::script_epochs] from before the
    /// caller checked the thread: a stop or delete of the thread since then (or a settlement, for a
    /// `stop_on_settle` script) refuses the start.
    #[allow(clippy::too_many_arguments)] // reason: the thread, paths, command and settle flag are separate inputs of one spawn
    pub async fn spawn_tracked_script(
        &self,
        since: ScriptEpochs,
        thread_id: ThreadId,
        worktree_path: impl Into<String>,
        script_id: impl Into<String>,
        shell: &Path,
        command: &str,
        project_root: &Path,
        stop_on_settle: bool,
    ) -> std::io::Result<TrackedScriptHandle> {
        self.spawn_tracked_script_with_env(
            since,
            thread_id,
            worktree_path,
            script_id,
            shell,
            command,
            project_root,
            stop_on_settle,
            goat2_host_secrets::ProjectSecretEnv::default(),
        )
        .await
    }

    /// [Self::spawn_tracked_script] with the project's secrets (P15-PR5): their values reach the child
    /// only through its environment (never a file), the override list built here is zeroed after the
    /// spawn (the `Command`'s own env copy and the OS's are not), and they stay registered for
    /// redaction while the script is tracked.
    #[allow(clippy::too_many_arguments)] // reason: the spawn's separate inputs plus the secrets it gets
    pub async fn spawn_tracked_script_with_env(
        &self,
        since: ScriptEpochs,
        thread_id: ThreadId,
        worktree_path: impl Into<String>,
        script_id: impl Into<String>,
        shell: &Path,
        command: &str,
        project_root: &Path,
        stop_on_settle: bool,
        secret_env: goat2_host_secrets::ProjectSecretEnv,
    ) -> std::io::Result<TrackedScriptHandle> {
        self.spawn_tracked(
            since,
            thread_id,
            worktree_path.into(),
            script_id.into(),
            (shell, command),
            project_root,
            stop_on_settle,
            None,
            secret_env,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)] // reason: the thread, paths, command and settle flag are separate inputs of one spawn
    pub async fn spawn_tracked_setup_script(
        &self,
        since: ScriptEpochs,
        thread_id: ThreadId,
        worktree_path: impl Into<String>,
        script_id: impl Into<String>,
        shell: &Path,
        command: &str,
        project_root: &Path,
        stop_on_settle: bool,
        file_script: Option<&crate::worktree::setup_script::ProjectScriptSpec>,
    ) -> std::io::Result<TrackedScriptHandle> {
        self.spawn_tracked(
            since,
            thread_id,
            worktree_path.into(),
            script_id.into(),
            (shell, command),
            project_root,
            stop_on_settle,
            file_script,
            goat2_host_secrets::ProjectSecretEnv::default(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)] // reason: the thread, paths, command, settle flag, file script and secrets are separate inputs of one spawn
    async fn spawn_tracked(
        &self,
        since: ScriptEpochs,
        thread_id: ThreadId,
        worktree_path: String,
        script_id: String,
        (shell, command): (&Path, &str),
        project_root: &Path,
        stop_on_settle: bool,
        file_script: Option<&crate::worktree::setup_script::ProjectScriptSpec>,
        secret_env: goat2_host_secrets::ProjectSecretEnv,
    ) -> std::io::Result<TrackedScriptHandle> {
        let wt_path = PathBuf::from(&worktree_path);
        let request = goat2_host_kit::fenced_start::work_request(&wt_path)
            .await
            .inspect_err(|error| {
                goat2_host_kit::fenced_start::log_refusal("project script", error);
            })?;

        let home = goat2_engine_api::home::home_dir();
        let data_dir = self.checks_path.parent().unwrap_or(project_root);
        let scratch_dir = crate::worktree::directory::resolve_worktree_scratch_dir(
            home.as_deref(),
            &data_dir.join("worktrees"),
            &wt_path,
        )
        .ok();
        if let Some(scratch) = &scratch_dir {
            let _ = fs::create_dir_all(scratch);
        }
        let env_opts = crate::worktree::setup_script::SetupScriptEnvOptions {
            scratch_dir: scratch_dir.as_deref(),
            home: home.as_deref(),
        };
        let mut env_overrides = crate::worktree::setup_script::setup_script_env_off_runtime(
            project_root,
            Some(&wt_path),
            &env_opts,
        )
        .await?;
        // Secrets last, so the project's own variables cannot replace them; zeroed after the spawn.
        let plain_vars = env_overrides.len();
        env_overrides.extend(secret_env.vars().map(|(k, v)| (k.to_owned(), v.to_owned())));
        let live_secrets = secret_env.register_live();
        drop(secret_env);
        let env_overrides = ZeroSecretVars {
            vars: env_overrides,
            from: plain_vars,
        };
        let mut sandbox_cfg = match &self.sandbox {
            Some(config) => config.clone(),
            None => crate::sandbox::HostSandboxConfig::from_env()
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?,
        };
        if let Some(request) = request {
            // One of the two would be left out: macOS puts up no second sandbox inside the first.
            if sandbox_cfg.mode.is_enabled() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "GOAT2_SANDBOX_MODE and the Vault fence do not work together, so the script was not started; turn one of them off",
                ));
            }
            #[cfg(unix)]
            return self
                .spawn_behind_the_fence(fenced::FencedScript {
                    request,
                    since,
                    thread_id,
                    worktree_path,
                    script_id,
                    shell,
                    command,
                    project_root,
                    data_dir,
                    stop_on_settle,
                    file_script,
                    vars: env_overrides,
                    live_secrets,
                })
                .await;
            #[cfg(not(unix))]
            {
                drop(request);
                return Err(std::io::Error::other(
                    "this system has no Vault fence, so the script was not started",
                ));
            }
        }
        #[cfg(windows)]
        let resolved_shell = crate::windows_shell::resolve_windows_shell(shell)?;
        #[cfg(windows)]
        let shell = resolved_shell.as_path();
        let mut sandbox_temp_dir = None;
        let mut sandboxed = if sandbox_cfg.mode.is_enabled() {
            let temp_dir = crate::sandbox::SandboxTempDir::create()
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::PermissionDenied, err))?;
            sandbox_cfg.sandbox_temp_dir = Some(temp_dir.path().to_path_buf());
            sandbox_cfg.trusted_repo_root = Some(project_root.to_path_buf());
            let policy = crate::sandbox::build_workspace_policy(
                &wt_path,
                &[project_root.to_path_buf()],
                &[],
                &sandbox_cfg,
            )
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::PermissionDenied, err))?;
            let prepared = {
                #[cfg(windows)]
                {
                    let inv =
                        crate::windows_shell::windows_shell_args_and_env(shell, command, false)?;
                    let mut extra_vars = env_overrides.vars.clone();
                    if let Some((k, v)) = inv.env_var {
                        extra_vars.push((k.to_owned(), v));
                    }
                    crate::sandbox::prepare_sandboxed_tokio_command(
                        shell,
                        &inv.args,
                        &wt_path,
                        &extra_vars,
                        &policy,
                        sandbox_cfg.launcher_bin.as_deref(),
                    )
                }
                #[cfg(not(windows))]
                {
                    crate::sandbox::prepare_sandboxed_tokio_command(
                        shell,
                        ["-c", command],
                        &wt_path,
                        &env_overrides.vars,
                        &policy,
                        sandbox_cfg.launcher_bin.as_deref(),
                    )
                }
            }
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::PermissionDenied, err))?;
            sandbox_temp_dir = Some(temp_dir);
            Some(prepared)
        } else {
            None
        };

        let mut plain_cmd;
        let cmd = if let Some(prepared) = sandboxed.as_mut() {
            // Its stdin and stdout carry the policy and the launcher status; the program gets
            // /dev/null on both (crate::sandbox::prepare_sandboxed_std_command).
            #[cfg(windows)]
            prepared.prepare_windows_suspended_launch();
            prepared.command_mut()
        } else {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            plain_cmd = tokio::process::Command::new(shell);
            plain_cmd.no_console_window();
            // As in runner.rs. The sandbox passes only an allow list of variables.
            goat2_engine_api::process::scrub_host_runtime_env(plain_cmd.as_std_mut());
            for (k, v) in &env_overrides.vars {
                plain_cmd.env(k, v);
            }
            #[cfg(windows)]
            crate::windows_shell::apply_windows_shell_invocation(
                plain_cmd.as_std_mut(),
                shell,
                command,
                false,
            )?;
            #[cfg(not(windows))]
            plain_cmd.arg("-c").arg(command);
            plain_cmd
                .current_dir(&wt_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            &mut plain_cmd
        };
        cmd.stderr(Stdio::null()).kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);

        // Spawned and registered under the registry lock, so a stop, delete or settle of the thread
        // either finds the script or comes before; then `since` is stale and the start is refused.
        #[cfg(unix)]
        let launch;
        #[cfg(unix)]
        let log_id = script_id.clone();
        // Only the Unix sandbox launch wait below reads the tracked parts.
        #[cfg_attr(not(unix), allow(unused_variables))]
        let (child_arc, reaped, stopped, handle, pgid) = {
            let mut guard = self
                .running_scripts
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !since.still_valid(self.script_epochs(&thread_id), stop_on_settle) {
                return Err(std::io::Error::other(
                    "its thread was stopped, deleted or settled while it was starting",
                ));
            }
            // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard); it never
            // takes running_scripts, so holding that here cannot deadlock.
            let mut spawn = || goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut child = if let Some(script) = file_script {
                crate::worktree::setup_script::with_repository_action_spawn(
                    data_dir,
                    project_root,
                    &wt_path,
                    script,
                    spawn,
                )?
            } else {
                spawn()?
            };
            // The parent's copies of the launcher's descriptors close here (sandboxed scripts).
            #[cfg(unix)]
            {
                launch = sandboxed.take().map(|p| p.into_launch_status());
            }
            #[cfg(windows)]
            let windows_job_guard = if let Some(prepared) = sandboxed.as_ref() {
                let Some(raw_handle) = child.raw_handle() else {
                    let _ = child.start_kill();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "Windows Job Object attachment failed: child process handle unavailable",
                    ));
                };
                let Some(child_pid) = child.id() else {
                    let _ = child.start_kill();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "Windows Job Object attachment failed: child PID unavailable",
                    ));
                };
                Some(
                    prepared
                        .attach_windows_job_and_resume(raw_handle, child_pid)
                        .map_err(|err| {
                            let _ = child.start_kill();
                            std::io::Error::new(std::io::ErrorKind::PermissionDenied, err)
                        })?,
                )
            } else {
                None
            };
            drop(sandboxed);
            let pid = child.id().ok_or_else(|| {
                std::io::Error::other("spawned script child exited before reporting a PID")
            })?;
            let pgid = pid;
            let child_arc = Arc::new(Mutex::new(Some(child)));
            let (reaped, stopped) = (
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            let handle = TrackedScriptHandle {
                pid,
                pgid,
                child: child_arc.clone(),
                reaped: reaped.clone(),
            };
            guard.retain(|entry| !entry.try_reap_if_exited());
            guard.push(TrackedScriptProcess {
                thread_id,
                worktree_path,
                script_id,
                pgid,
                stop_on_settle,
                child: child_arc.clone(),
                reaped: reaped.clone(),
                stopped: stopped.clone(),
                #[cfg(unix)]
                launching: None,
                _sandbox_temp_dir: sandbox_temp_dir,
                #[cfg(windows)]
                _windows_job_guard: windows_job_guard,
                _live_secrets: live_secrets,
            });
            (child_arc, reaped, stopped, handle, pgid)
        };
        #[cfg(unix)]
        if let Some(launch) = launch {
            // Dropped armed (start failed, stopped, or cancelled while waiting): killed if still
            // unreaped, and forgotten.
            let mut pending = super::script_lifecycle::PendingStart {
                registry: &self.running_scripts,
                entry_child: |entry: &TrackedScriptProcess| &entry.child,
                child: child_arc.clone(),
                reaped: reaped.clone(),
                pgid,
                armed: true,
            };
            let answer = crate::sandbox::wait_for_launch(launch, SANDBOX_LAUNCH_WAIT).await;
            if answer.is_err() || stopped.load(Ordering::SeqCst) {
                let reason = answer
                    .err()
                    .unwrap_or_else(|| "it was stopped while starting".to_owned());
                drop(pending);
                tracing::warn!(script = %log_id, %reason, "sandboxed project script did not start");
                return Err(std::io::Error::other(format!(
                    "the sandbox did not start the script: {reason}"
                )));
            }
            pending.armed = false;
        }
        Ok(handle)
    }

    /// Reaps any exited tracked child processes so they never accumulate as zombies, removing
    /// finished entries from the registry. Returns the number of finished scripts reaped.
    pub fn reap_finished_scripts(&self) -> usize {
        let mut guard = self
            .running_scripts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let before = guard.len();
        guard.retain(|entry| !entry.try_reap_if_exited());
        before - guard.len()
    }

    /// Snapshot of currently tracked running script processes.
    pub fn running_scripts(&self) -> Vec<RunningScriptProcess> {
        let mut guard = self
            .running_scripts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.retain(|entry| !entry.try_reap_if_exited());
        guard.iter().map(TrackedScriptProcess::snapshot).collect()
    }

    /// Returns whether any tracked running script matches `(thread_id, worktree_path)` with
    /// `stop_on_settle` enabled.
    pub fn has_stop_on_settle_candidates(
        &self,
        thread_id: &ThreadId,
        worktree_path: &str,
        stop_script_ids: &HashSet<String>,
    ) -> bool {
        let guard = self
            .running_scripts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.iter().any(|entry| {
            let belongs = &entry.thread_id == thread_id
                || paths::same_folder(&entry.worktree_path, worktree_path);
            let should_stop = entry.stop_on_settle || stop_script_ids.contains(&entry.script_id);
            belongs && should_stop
        })
    }

    /// Terminates tracked processes matching `(thread_id, worktree_path)` that are marked
    /// `stop_on_settle` (either at spawn time or in `stop_script_ids`), reaping them and removing
    /// them from the registry. Already-exited children are reaped without sending any signal.
    /// Returns the number of live processes actually signaled and stopped.
    pub async fn stop_scripts_on_settle(
        &self,
        thread_id: &ThreadId,
        worktree_path: &str,
        stop_script_ids: &HashSet<String>,
    ) -> usize {
        let targets: Vec<TrackedScriptProcess> = {
            let mut guard = self
                .running_scripts
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut matched = Vec::new();
            let mut remaining = Vec::with_capacity(guard.len());
            self.script_epochs.bump(thread_id, true);
            for entry in guard.drain(..) {
                let belongs = &entry.thread_id == thread_id
                    || paths::same_folder(&entry.worktree_path, worktree_path);
                let should_stop =
                    entry.stop_on_settle || stop_script_ids.contains(&entry.script_id);
                if belongs && should_stop {
                    entry.mark_stopped();
                    matched.push(entry);
                } else {
                    remaining.push(entry);
                }
            }
            *guard = remaining;
            matched
        };

        let mut stopped = 0usize;
        for entry in targets {
            if stop_tracked_child(&entry.child, entry.pgid, &entry.reaped).await {
                stopped += 1;
            }
        }
        stopped
    }

    /// Per-settlement dedupe of the settle actions: records `settled_at` as the thread's last
    /// handled settlement and returns false when this settlement already ran them.
    pub fn begin_settle_actions(&self, thread_id: &ThreadId, settled_at: String) -> bool {
        let mut seen = self
            .settle_action_run_at
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if seen.get(thread_id).map(String::as_str) == Some(settled_at.as_str()) {
            return false;
        }
        seen.insert(thread_id.clone(), settled_at);
        true
    }
}
