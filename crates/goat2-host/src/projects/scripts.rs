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

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{ProjectScript, RunId, SettledOverride, ThreadId};
use serde::{Deserialize, Serialize};

use super::paths;
use crate::core::Host;
use crate::util::now_rfc3339;
use crate::worktree::setup_script::default_shell;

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
#[cfg(unix)]
const PARTIAL_LINE_MAX: usize = 4_096;
#[cfg(unix)]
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
    _sandbox_temp_dir: Option<crate::sandbox::SandboxTempDir>,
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
        reap_if_exited(&self.child, &self.reaped).is_some()
    }
}

/// Reaps the child in `slot` if it has exited: `None` while it runs, else its exit code (`None`
/// when another caller reaped it, or the code could not be read).
fn reap_if_exited(
    slot: &Mutex<Option<tokio::process::Child>>,
    reaped: &AtomicBool,
) -> Option<Option<i32>> {
    if reaped.load(Ordering::SeqCst) {
        return Some(None);
    }
    let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
    let code = match guard.as_mut().map(tokio::process::Child::try_wait) {
        Some(Ok(None)) => return None,
        Some(Ok(Some(status))) => status.code(),
        Some(Err(_)) | None => None,
    };
    *guard = None;
    reaped.store(true, Ordering::SeqCst);
    Some(code)
}

/// A tracked child taken out of the registry to be stopped: its slot, group id and reaped flag.
type TrackedChildTarget = (
    Arc<Mutex<Option<tokio::process::Child>>>,
    u32,
    Arc<AtomicBool>,
);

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
    #[cfg(all(test, unix))]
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
    /// How often each thread's scripts were stopped (stop, delete) or settled. Changed and read
    /// under `running_scripts` (lock order: `running_scripts`, then this); kept after a delete.
    script_epochs: Mutex<HashMap<ThreadId, ScriptEpochs>>,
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
            script_epochs: Mutex::new(HashMap::new()),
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
        let epochs = self.script_epochs.lock().unwrap_or_else(|p| p.into_inner());
        epochs.get(thread_id).copied().unwrap_or_default()
    }

    /// Count a stop (`settle` false) or a settlement of the thread's scripts; called with
    /// `running_scripts` held.
    fn bump_script_epochs(&self, thread_id: &ThreadId, settle: bool) {
        let mut epochs = self.script_epochs.lock().unwrap_or_else(|p| p.into_inner());
        let entry = epochs.entry(thread_id.clone()).or_default();
        if settle {
            entry.settles += 1;
        } else {
            entry.stops += 1;
        }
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
        self.bump_script_epochs(thread_id, false);
        let (mut taken, mut remaining) = (Vec::new(), Vec::with_capacity(guard.len()));
        for entry in guard.drain(..) {
            if &entry.thread_id != thread_id {
                if !entry.try_reap_if_exited() {
                    remaining.push(entry);
                }
                continue;
            }
            entry.stopped.store(true, Ordering::SeqCst);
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
    #[allow(clippy::too_many_arguments)]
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
        let worktree_path = worktree_path.into();
        let script_id = script_id.into();
        let wt_path = PathBuf::from(&worktree_path);

        let home = std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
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
        let env_overrides = crate::worktree::setup_script::setup_script_env_with_options(
            project_root,
            Some(&wt_path),
            &env_opts,
        );
        let mut sandbox_cfg = match &self.sandbox {
            Some(config) => config.clone(),
            None => crate::sandbox::HostSandboxConfig::from_env()
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?,
        };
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
            let prepared = crate::sandbox::prepare_sandboxed_tokio_command(
                shell,
                ["-c", command],
                &wt_path,
                &env_overrides,
                &policy,
                sandbox_cfg.launcher_bin.as_deref(),
            )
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
            prepared.command_mut()
        } else {
            plain_cmd = tokio::process::Command::new(shell);
            plain_cmd
                .arg("-c")
                .arg(command)
                .current_dir(&wt_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            for (k, v) in env_overrides {
                plain_cmd.env(k, v);
            }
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
        let (child_arc, reaped, stopped, handle, pgid) = {
            let mut guard = self
                .running_scripts
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let now = self.script_epochs(&thread_id);
            if now.stops != since.stops || (stop_on_settle && now.settles != since.settles) {
                return Err(std::io::Error::other(
                    "its thread was stopped, deleted or settled while it was starting",
                ));
            }
            let child = cmd.spawn()?;
            // The parent's copies of the launcher's descriptors close here (sandboxed scripts).
            #[cfg(unix)]
            {
                launch = sandboxed.take().map(|p| p.into_launch_status());
            }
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
                _sandbox_temp_dir: sandbox_temp_dir,
            });
            (child_arc, reaped, stopped, handle, pgid)
        };
        #[cfg(unix)]
        if let Some(launch) = launch {
            // Dropped armed (start failed, stopped, or cancelled while waiting): killed if still
            // unreaped, and forgotten.
            let mut pending = PendingStart {
                scripts: self,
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

    /// Removes a tracked project script process from the registry and reaps any exited children.
    pub fn unregister_running_script(&self, thread_id: &ThreadId, script_id: &str, pid: u32) {
        let mut guard = self
            .running_scripts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.retain(|entry| {
            let matches =
                &entry.thread_id == thread_id && entry.script_id == script_id && entry.pgid == pid;
            if matches {
                let _ = entry.try_reap_if_exited();
                false
            } else {
                !entry.try_reap_if_exited()
            }
        });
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
    fn has_stop_on_settle_candidates(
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
            self.bump_script_epochs(thread_id, true);
            for entry in guard.drain(..) {
                let belongs = &entry.thread_id == thread_id
                    || paths::same_folder(&entry.worktree_path, worktree_path);
                let should_stop =
                    entry.stop_on_settle || stop_script_ids.contains(&entry.script_id);
                if belongs && should_stop {
                    entry.stopped.store(true, Ordering::SeqCst);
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

    /// Read observed check state for `(thread_id, run_id)` (v1 `readObservedCheckState`).
    pub fn read_observed_check_state(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> ObservedCheckState {
        let guard = self.checks.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = guard
            .file
            .entries
            .iter()
            .rev()
            .find(|e| &e.thread_id == thread_id && &e.run_id == run_id)
        else {
            return ObservedCheckState {
                check: None,
                pending: guard
                    .in_flight
                    .contains(&(thread_id.clone(), run_id.clone())),
            };
        };
        if entry.check.status == ObservedCheckStatus::NotRun {
            return ObservedCheckState {
                check: None,
                pending: false,
            };
        }
        ObservedCheckState {
            pending: entry.check.status == ObservedCheckStatus::Running,
            check: Some(entry.check.clone()),
        }
    }

    /// Mark `(thread_id, run_id)` as having an observed-check worker queued BEFORE `run.finished`
    /// is appended, so a reader woken by `run.finished` never observes a premature `pending: false`.
    pub(crate) fn mark_in_flight(&self, thread_id: &ThreadId, run_id: &RunId) {
        self.checks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .in_flight
            .insert((thread_id.clone(), run_id.clone()));
    }

    pub(crate) fn clear_in_flight(&self, thread_id: &ThreadId, run_id: &RunId) {
        self.checks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .in_flight
            .remove(&(thread_id.clone(), run_id.clone()));
    }

    /// Atomically claim `(thread_id, run_id)` if not yet present (v1 `INSERT ... ON CONFLICT DO NOTHING`).
    /// Returns `true` if this call inserted the row, `false` if already claimed.
    fn claim(&self, thread_id: &ThreadId, run_id: &RunId, check: ObservedCheck) -> bool {
        let mut guard = self.checks.lock().unwrap_or_else(|p| p.into_inner());
        guard.in_flight.remove(&(thread_id.clone(), run_id.clone()));
        if guard
            .file
            .entries
            .iter()
            .any(|e| &e.thread_id == thread_id && &e.run_id == run_id)
        {
            return false;
        }
        guard.file.entries.push(ObservedCheckEntry {
            thread_id: thread_id.clone(),
            run_id: run_id.clone(),
            check,
        });
        if guard.file.entries.len() > OBSERVED_CHECKS_MAX {
            let extra = guard.file.entries.len() - OBSERVED_CHECKS_MAX;
            guard.file.entries.drain(..extra);
        }
        self.persist_locked(&guard.file);
        true
    }

    /// Update an existing `Running` row to its final state (or `NotRun` / `Interrupted`).
    fn finish(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        status: ObservedCheckStatus,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
        output_tail: Option<String>,
    ) {
        let mut guard = self.checks.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = guard
            .file
            .entries
            .iter_mut()
            .rev()
            .find(|e| &e.thread_id == thread_id && &e.run_id == run_id)
        else {
            return;
        };
        if entry.check.status != ObservedCheckStatus::Running {
            return;
        }
        entry.check.status = status;
        entry.check.exit_code = exit_code;
        entry.check.duration_ms = duration_ms;
        entry.check.output_tail = output_tail;
        self.persist_locked(&guard.file);
    }

    fn persist_locked(&self, file: &ObservedChecksFile) {
        let Some(dir) = self.checks_path.parent() else {
            return;
        };
        if let Err(err) = fs::create_dir_all(dir) {
            tracing::warn!(path = %self.checks_path.display(), %err, "failed to create observed-checks dir");
            return;
        }
        let Ok(mut bytes) = serde_json::to_vec_pretty(file) else {
            return;
        };
        bytes.push(b'\n');
        let tmp = dir.join(format!(
            ".{OBSERVED_CHECKS_FILE_NAME}.tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let staged = (|| {
            let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            f.write_all(&bytes)?;
            drop(f);
            fs::rename(&tmp, &self.checks_path)
        })();
        if let Err(err) = staged {
            let _ = fs::remove_file(&tmp);
            tracing::warn!(
                path = %self.checks_path.display(),
                %err,
                "failed to persist observed-checks.json"
            );
        }
    }
}

/// A sandboxed start waiting for its launcher; dropped armed (the start failed, was stopped or was
/// cancelled), it kills the script if it is still unreaped and forgets it.
#[cfg(unix)]
struct PendingStart<'a> {
    scripts: &'a ProjectScripts,
    child: Arc<Mutex<Option<tokio::process::Child>>>,
    reaped: Arc<AtomicBool>,
    pgid: u32,
    armed: bool,
}

#[cfg(unix)]
impl Drop for PendingStart<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // Registry, then child slot (the order every reap takes). A stop, delete or natural exit may
        // have taken or reaped the child already; then its group id may belong to someone else and
        // nothing is signalled.
        let mut guard = self
            .scripts
            .running_scripts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        {
            let mut slot = self.child.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(child) = slot.as_mut() {
                if matches!(child.try_wait(), Ok(None)) {
                    // SAFETY: the leader is unreaped (still in its slot, try_wait saw it running)
                    // and the slot stays locked, so the group id is still this script's.
                    unsafe { libc::kill(-(self.pgid as libc::pid_t), libc::SIGKILL) };
                    let _ = child.start_kill();
                } else {
                    *slot = None;
                    self.reaped.store(true, Ordering::SeqCst);
                }
            }
        }
        // Dropping the entry drops the child (kill_on_drop); tokio reaps it in the background.
        guard.retain(|entry| !Arc::ptr_eq(&entry.child, &self.child));
    }
}

/// How often a thread's scripts were stopped (stop, delete) and settled, so a start authorized
/// before one of those can tell ([ProjectScripts::spawn_tracked_script]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScriptEpochs {
    stops: u64,
    settles: u64,
}

/// Safely stops and reaps an owned tracked child process without any PID-reuse risk.
///
/// Because the host owns the unreaped `Child`, the OS cannot reuse its PID before `try_wait`
/// or `wait` reaps it. If the child has already exited, it is reaped without sending any signal
/// and this returns `false`.
async fn stop_tracked_child(
    child_slot: &Arc<Mutex<Option<tokio::process::Child>>>,
    pgid: u32,
    reaped: &Arc<AtomicBool>,
) -> bool {
    let mut child = {
        let mut guard = child_slot.lock().unwrap_or_else(|p| p.into_inner());
        if reaped.load(Ordering::SeqCst) {
            return false;
        }
        let Some(mut child) = guard.take() else {
            reaped.store(true, Ordering::SeqCst);
            return false;
        };
        match child.try_wait() {
            Ok(Some(_)) => {
                // Already exited: reaped by try_wait; never send any signal.
                reaped.store(true, Ordering::SeqCst);
                return false;
            }
            Ok(None) => child,
            Err(_) => {
                reaped.store(true, Ordering::SeqCst);
                return false;
            }
        }
    };

    #[cfg(unix)]
    {
        if pgid > 0 && pgid != std::process::id() {
            let neg_pgid = -(pgid as libc::pid_t);
            // SAFETY: `child` is still unreaped, so its process group ID cannot have been reused.
            let _ = unsafe { libc::kill(neg_pgid, libc::SIGTERM) };
        }
        let deadline = Instant::now() + Duration::from_millis(400);
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(_)) => {
                    reaped.store(true, Ordering::SeqCst);
                    return true;
                }
                Ok(None) => tokio::time::sleep(Duration::from_millis(20)).await,
                Err(_) => {
                    reaped.store(true, Ordering::SeqCst);
                    return true;
                }
            }
        }
        if pgid > 0 && pgid != std::process::id() {
            let neg_pgid = -(pgid as libc::pid_t);
            // SAFETY: `child` is still unreaped; escalate to SIGKILL on its process group.
            let _ = unsafe { libc::kill(neg_pgid, libc::SIGKILL) };
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
        reaped.store(true, Ordering::SeqCst);
        true
    }

    #[cfg(not(unix))]
    {
        let _ = pgid;
        let _ = child.kill().await;
        let _ = child.wait().await;
        reaped.store(true, Ordering::SeqCst);
        true
    }
}

impl Host {
    /// Starts a configured project script for `thread_id`, tracking its owned child handle in
    /// [`ProjectScripts`] so scripts with `stop_on_settle == Some(true)` are terminated and
    /// reaped cleanly when the thread settles.
    pub async fn run_project_script(
        &self,
        thread_id: &ThreadId,
        script_id: &str,
    ) -> Result<TrackedScriptHandle, crate::core::actor::Refusal> {
        use crate::api::Reason;
        use crate::core::actor::Refusal;

        // Before the checks below: a stop, delete or settle after them refuses the start.
        let since = self.inner.project_scripts.script_epochs(thread_id);
        let card = self
            .inner
            .store
            .card(thread_id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if card.archived_at.is_some() {
            return Err(Refusal::new(
                Reason::NotAllowed,
                format!("Thread {thread_id} is archived."),
            ));
        }
        let project_id = card.project_id.as_ref().ok_or_else(|| {
            Refusal::new(
                Reason::NotAllowed,
                format!("Thread {thread_id} does not belong to a project."),
            )
        })?;
        let projects = self.inner.projects.as_ref().map_err(|err| {
            Refusal::new(
                Reason::NotAvailable,
                format!("Projects are unavailable: {err}"),
            )
        })?;
        let project = projects.get(project_id, false).ok_or_else(|| {
            Refusal::new(
                Reason::InvalidRequest,
                format!("Project {project_id} was not found."),
            )
        })?;
        let script = project
            .scripts
            .iter()
            .find(|s| s.id.as_str() == script_id)
            .ok_or_else(|| {
                Refusal::new(
                    Reason::InvalidRequest,
                    format!("Project {project_id} has no script \"{script_id}\"."),
                )
            })?;

        let project_root = PathBuf::from(project.workspace_root.as_str());
        let cwd = card
            .workspace
            .as_ref()
            .and_then(|w| w.worktree_path.as_deref())
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| project.workspace_root.as_str().to_owned());
        if !Path::new(&cwd).is_dir() {
            return Err(Refusal::new(
                Reason::NotAvailable,
                format!("Script working directory {cwd} does not exist."),
            ));
        }
        let shell = self
            .inner
            .opts
            .project_script_shell
            .clone()
            .unwrap_or_else(default_shell);

        self.inner
            .project_scripts
            .spawn_tracked_script(
                since,
                thread_id.clone(),
                cwd,
                script.id.as_str(),
                &shell,
                script.command.as_str(),
                &project_root,
                script.stop_on_settle.unwrap_or(false),
            )
            .await
            .map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("Could not start project script \"{script_id}\": {err}"),
                )
            })
    }
}

/// Spawn settlement lifecycle actions (`stop_on_settle` and `runOnSettle`) for a thread that just
/// settled (manual or automatic). Non-blocking: never holds up settlement or rolls it back.
pub(crate) fn on_thread_settled(host: &Host, thread_id: ThreadId) {
    let host_clone = host.clone();
    let handle = tokio::spawn(async move {
        run_settle_script_for_thread(&host_clone, &thread_id).await;
    });
    host.track(&handle);
}

pub(crate) async fn run_settle_script_for_thread(host: &Host, thread_id: &ThreadId) {
    let Some(settled) = host.inner.store.card(thread_id) else {
        return;
    };
    if settled.settled_override != Some(SettledOverride::Settled) {
        return;
    }
    let Some(worktree_path) = settled
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.as_deref())
        .filter(|p| !p.trim().is_empty())
        .map(str::to_owned)
    else {
        // Shared checkout skips settle actions.
        return;
    };
    let Some(project_id) = settled.project_id.clone() else {
        return;
    };
    let Ok(projects) = &host.inner.projects else {
        return;
    };
    let Some(project) = projects.get(&project_id, false) else {
        return;
    };
    let stop_script_ids: HashSet<String> = stop_on_settle_scripts(&project.scripts)
        .into_iter()
        .map(|s| s.id.as_str().to_owned())
        .collect();
    let has_tracked_stop = host.inner.project_scripts.has_stop_on_settle_candidates(
        thread_id,
        &worktree_path,
        &stop_script_ids,
    );
    let settle_script = settle_project_script(&project.scripts).cloned();
    if !has_tracked_stop && stop_script_ids.is_empty() && settle_script.is_none() {
        return;
    }

    let worktree_exists = Path::new(&worktree_path).exists();

    // Recheck after filesystem I/O: re-engaged threads must not be cleaned up.
    let Some(thread) = host.inner.store.card(thread_id) else {
        return;
    };
    if thread.settled_override != Some(SettledOverride::Settled) {
        return;
    }
    let Some(settled_at) = thread.settled_at.clone() else {
        return;
    };

    // Worktree sharing guard: do not stop shared scripts or run settle cleanup while another
    // unsettled thread shares this worktree (and subagents skip when any sharer exists).
    let sharers: Vec<_> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter(|other| {
            other.id != *thread_id
                && other
                    .workspace
                    .as_ref()
                    .and_then(|w| w.worktree_path.as_deref())
                    .is_some_and(|p| paths::same_folder(p, &worktree_path))
        })
        .collect();
    if thread.parent.is_some() && !sharers.is_empty() {
        return;
    }
    if sharers.iter().any(|other| {
        other.archived_at.is_none() && other.settled_override != Some(SettledOverride::Settled)
    }) {
        return;
    }

    // Per-settlement dedupe.
    {
        let mut seen = host
            .inner
            .project_scripts
            .settle_action_run_at
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if seen.get(thread_id).map(String::as_str) == Some(settled_at.as_str()) {
            return;
        }
        seen.insert(thread_id.clone(), settled_at);
    }

    // Stop any tracked running scripts configured with `stop_on_settle`.
    if has_tracked_stop || !stop_script_ids.is_empty() {
        let stopped = host
            .inner
            .project_scripts
            .stop_scripts_on_settle(thread_id, &worktree_path, &stop_script_ids)
            .await;
        if stopped > 0 {
            tracing::info!(
                thread = %thread_id,
                project = %project_id,
                stopped,
                "stopped running scripts on thread settlement"
            );
        }
    }

    let Some(script) = settle_script else {
        return;
    };
    if !worktree_exists {
        tracing::warn!(
            thread = %thread_id,
            project = %project_id,
            script_id = %script.id.as_str(),
            worktree_path = %worktree_path,
            "settle script skipped: the thread's worktree no longer exists"
        );
        return;
    }

    let shell = host
        .inner
        .opts
        .project_script_shell
        .clone()
        .unwrap_or_else(default_shell);
    let project_root = PathBuf::from(project.workspace_root.as_str());
    let wt_path = PathBuf::from(&worktree_path);
    match run_shell_script(
        &shell,
        script.command.as_str(),
        &project_root,
        Some(&wt_path),
        &wt_path,
        &host.inner.opts.data_dir,
        None,
        None,
        false,
    )
    .await
    {
        Ok(ScriptOutcome::Completed {
            exit_code: Some(0), ..
        }) => {}
        Ok(ScriptOutcome::Completed { exit_code, .. }) => {
            tracing::warn!(
                thread = %thread_id,
                project = %project_id,
                script_id = %script.id.as_str(),
                ?exit_code,
                "runOnSettle script exited with non-zero status"
            );
        }
        Ok(ScriptOutcome::TimedOut { .. }) => {}
        Err(err) => {
            tracing::warn!(
                thread = %thread_id,
                project = %project_id,
                script_id = %script.id.as_str(),
                %err,
                "cleaning up a settled thread failed"
            );
        }
    }
}

/// Spawn `runAsCheck` observation for a run that just completed (`RunOutcome::Completed`).
/// Non-blocking: never holds the run open, and a failing check is recorded as evidence only.
pub(crate) fn on_run_completed(host: &Host, thread_id: ThreadId, run_id: RunId) {
    host.inner
        .project_scripts
        .mark_in_flight(&thread_id, &run_id);
    let host_clone = host.clone();
    let handle = tokio::spawn(async move {
        struct InFlightGuard {
            scripts: Arc<ProjectScripts>,
            thread_id: ThreadId,
            run_id: RunId,
        }
        impl Drop for InFlightGuard {
            fn drop(&mut self) {
                self.scripts.clear_in_flight(&self.thread_id, &self.run_id);
            }
        }
        let _guard = InFlightGuard {
            scripts: host_clone.inner.project_scripts.clone(),
            thread_id: thread_id.clone(),
            run_id: run_id.clone(),
        };
        observe_completed_run(&host_clone, &thread_id, &run_id).await;
    });
    host.track(&handle);
}

struct InterruptOnDrop {
    scripts: Arc<ProjectScripts>,
    thread_id: ThreadId,
    run_id: RunId,
    armed: bool,
}

impl InterruptOnDrop {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InterruptOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.scripts.finish(
                &self.thread_id,
                &self.run_id,
                ObservedCheckStatus::Interrupted,
                None,
                None,
                None,
            );
        }
    }
}

async fn observe_completed_run(host: &Host, thread_id: &ThreadId, run_id: &RunId) {
    let scripts = host.inner.project_scripts.clone();
    let claim_not_run = || {
        scripts.claim(
            thread_id,
            run_id,
            ObservedCheck {
                status: ObservedCheckStatus::NotRun,
                skip_reason: None,
                command: String::new(),
                exit_code: None,
                duration_ms: None,
                at: now_rfc3339(),
                output_tail: None,
            },
        );
    };

    let Some(card) = host.inner.store.card(thread_id) else {
        claim_not_run();
        return;
    };
    let has_active_run = host
        .runtime_of(thread_id)
        .and_then(|rt| rt.active_run)
        .is_some();
    let latest_run_matches = host
        .inner
        .store
        .latest_run_started(thread_id)
        .ok()
        .flatten()
        .as_ref()
        == Some(run_id);
    if has_active_run || !latest_run_matches {
        claim_not_run();
        return;
    }

    let Some(project_id) = card.project_id.as_ref() else {
        claim_not_run();
        return;
    };
    let Ok(projects) = &host.inner.projects else {
        claim_not_run();
        return;
    };
    let Some(project) = projects.get(project_id, false) else {
        claim_not_run();
        return;
    };
    let Some(script) = check_project_script(&project.scripts).cloned() else {
        claim_not_run();
        return;
    };

    let worktree_path = card
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.as_deref())
        .filter(|p| !p.trim().is_empty())
        .map(str::to_owned);

    let skip_reason = match worktree_path.as_deref() {
        None => {
            if script.check_in_shared_checkout == Some(true) {
                None
            } else {
                Some(ObservedCheckSkipReason::SharedCheckout)
            }
        }
        Some(wt) => {
            if Path::new(wt).exists() {
                None
            } else {
                Some(ObservedCheckSkipReason::WorktreeMissing)
            }
        }
    };
    if let Some(reason) = skip_reason {
        scripts.claim(
            thread_id,
            run_id,
            ObservedCheck {
                status: ObservedCheckStatus::Skipped,
                skip_reason: Some(reason),
                command: script.command.as_str().to_owned(),
                exit_code: None,
                duration_ms: None,
                at: now_rfc3339(),
                output_tail: None,
            },
        );
        return;
    }

    let claimed = scripts.claim(
        thread_id,
        run_id,
        ObservedCheck {
            status: ObservedCheckStatus::Running,
            skip_reason: None,
            command: script.command.as_str().to_owned(),
            exit_code: None,
            duration_ms: None,
            at: now_rfc3339(),
            output_tail: None,
        },
    );
    if !claimed {
        return;
    }

    let mut interrupt_guard = InterruptOnDrop {
        scripts: scripts.clone(),
        thread_id: thread_id.clone(),
        run_id: run_id.clone(),
        armed: true,
    };

    let tail = Arc::new(Mutex::new(Vec::<String>::new()));
    let tail_sink = tail.clone();
    let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |line: &str| {
        let mut guard = tail_sink.lock().unwrap_or_else(|p| p.into_inner());
        append_output_tail(&mut guard, line.to_owned());
    });

    let project_root = PathBuf::from(project.workspace_root.as_str());
    let env_worktree = worktree_path.as_deref().map(PathBuf::from);
    let cwd = env_worktree.clone().unwrap_or_else(|| project_root.clone());
    let shell = host
        .inner
        .opts
        .project_script_shell
        .clone()
        .unwrap_or_else(default_shell);
    let timeout = host.inner.opts.observed_check_timeout;
    let timeout_after_output = host.inner.opts.observed_check_timeout_after_output;

    let outcome = run_shell_script(
        &shell,
        script.command.as_str(),
        &project_root,
        env_worktree.as_deref(),
        &cwd,
        &host.inner.opts.data_dir,
        Some(on_line),
        Some(timeout),
        timeout_after_output,
    )
    .await;

    let output_tail = {
        let lines = tail.lock().unwrap_or_else(|p| p.into_inner());
        let joined = lines.join("\n");
        (!joined.is_empty()).then_some(joined)
    };

    interrupt_guard.disarm();
    match outcome {
        Ok(ScriptOutcome::Completed {
            exit_code,
            duration,
        }) => {
            scripts.finish(
                thread_id,
                run_id,
                ObservedCheckStatus::Completed,
                exit_code,
                Some(duration.as_millis() as u64),
                output_tail,
            );
        }
        Ok(ScriptOutcome::TimedOut { duration }) => {
            scripts.finish(
                thread_id,
                run_id,
                ObservedCheckStatus::TimedOut,
                None,
                Some(duration.as_millis() as u64),
                output_tail,
            );
        }
        Err(err) => {
            tracing::warn!(
                thread = %thread_id,
                run = %run_id,
                script_id = %script.id.as_str(),
                %err,
                "observed check failed to run"
            );
            scripts.finish(
                thread_id,
                run_id,
                ObservedCheckStatus::Interrupted,
                None,
                None,
                output_tail,
            );
        }
    }
}

type LineSink = Arc<dyn Fn(&str) + Send + Sync>;

enum ScriptOutcome {
    Completed {
        exit_code: Option<i32>,
        duration: Duration,
    },
    TimedOut {
        duration: Duration,
    },
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
async fn run_shell_script(
    shell: &Path,
    command: &str,
    project_root: &Path,
    worktree: Option<&Path>,
    cwd: &Path,
    data_dir: &Path,
    on_line: Option<LineSink>,
    timeout: Option<Duration>,
    timeout_after_output: bool,
) -> std::io::Result<ScriptOutcome> {
    use tokio::io::AsyncReadExt;

    let started = Instant::now();
    let mut cmd = tokio::process::Command::new(shell);
    cmd.arg("-l").arg("-c").arg(command).current_dir(cwd);
    let home = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let scratch_target = worktree.unwrap_or(cwd);
    let scratch_dir = crate::worktree::directory::resolve_worktree_scratch_dir(
        home.as_deref(),
        &data_dir.join("worktrees"),
        scratch_target,
    )
    .ok();
    if let Some(scratch) = &scratch_dir {
        let _ = fs::create_dir_all(scratch);
    }
    let env_opts = crate::worktree::setup_script::SetupScriptEnvOptions {
        scratch_dir: scratch_dir.as_deref(),
        home: home.as_deref(),
    };
    for (k, v) in crate::worktree::setup_script::setup_script_env_with_options(
        project_root,
        worktree,
        &env_opts,
    ) {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    let (merged, writer) = std::io::pipe()?;
    cmd.stdout(Stdio::from(writer.try_clone()?))
        .stderr(Stdio::from(writer));
    cmd.process_group(0);
    goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);
    let mut child = cmd.spawn()?;
    drop(cmd);

    let mut group_guard = crate::worktree::git::GroupGuard::new(child.id());
    let forward = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let state = Arc::new(Mutex::new(crate::worktree::redact::LineState::default()));
    // Oneshot signal cannot lose a wakeup between read_task emitting the first line and wait_res polling.
    let (first_output_tx, first_output_rx) = tokio::sync::oneshot::channel::<()>();
    let mut reader =
        tokio::net::unix::pipe::Receiver::from_owned_fd(std::os::fd::OwnedFd::from(merged))?;
    let forward_reader = forward.clone();
    let state_reader = state.clone();
    let read_task = tokio::spawn(async move {
        let mut first_output_tx = Some(first_output_tx);
        let mut lines = crate::worktree::git::LineSplitter::new(PARTIAL_LINE_MAX);
        let mut buf = vec![0u8; 8192];
        let mut sink = |raw: &str, cut: bool| {
            if let Some(tx) = first_output_tx.take() {
                let _ = tx.send(());
            }
            let Some(cb) = &on_line else {
                return;
            };
            let mut st = state_reader.lock().unwrap_or_else(|p| p.into_inner());
            let line = crate::worktree::redact::redact_log_line(raw, &mut st);
            if cut {
                st.hide_rest();
            }
            if !line.trim().is_empty() && forward_reader.load(std::sync::atomic::Ordering::SeqCst) {
                cb(&line);
            }
        };
        loop {
            match reader.read(&mut buf).await {
                Ok(0) => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
                Ok(n) => {
                    lines.push(&buf[..n], &mut sink);
                    if lines.partial_names_credential() {
                        state_reader
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .hide_rest();
                    }
                }
            }
        }
        lines.emit(&mut sink);
        if let Some(tx) = first_output_tx.take() {
            let _ = tx.send(());
        }
    });

    let wait_res = match timeout {
        Some(limit) if timeout_after_output => {
            // Wait (bounded to 10s) for the child to prove it started via its first output line,
            // then arm the short deadline (AGENTS.md fake-child deadline rule).
            let ready = async {
                let _ = tokio::time::timeout(Duration::from_secs(10), first_output_rx).await;
            };
            tokio::select! {
                res = child.wait() => Ok(res?),
                () = ready => {
                    match tokio::time::timeout(limit, child.wait()).await {
                        Ok(res) => Ok(res?),
                        Err(_) => Err(limit),
                    }
                }
            }
        }
        Some(limit) => match tokio::time::timeout(limit, child.wait()).await {
            Ok(res) => Ok(res?),
            Err(_) => Err(limit),
        },
        None => Ok(child.wait().await?),
    };

    match wait_res {
        Ok(status) => {
            group_guard.disarm();
            let _ = tokio::time::timeout(EXIT_DRAIN, read_task).await;
            {
                let _st = state.lock().unwrap_or_else(|p| p.into_inner());
                forward.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(ScriptOutcome::Completed {
                exit_code: status.code(),
                duration: started.elapsed(),
            })
        }
        Err(limit) => {
            // Drop group_guard to kill the entire process group, then reap the shell child.
            drop(group_guard);
            let _ = child.wait().await;
            let _ = tokio::time::timeout(EXIT_DRAIN, read_task).await;
            {
                let _st = state.lock().unwrap_or_else(|p| p.into_inner());
                forward.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(ScriptOutcome::TimedOut { duration: limit })
        }
    }
}

#[cfg(not(unix))]
#[allow(clippy::too_many_arguments)]
async fn run_shell_script(
    _shell: &Path,
    _command: &str,
    _project_root: &Path,
    _worktree: Option<&Path>,
    _cwd: &Path,
    _data_dir: &Path,
    _on_line: Option<LineSink>,
    _timeout: Option<Duration>,
    _timeout_after_output: bool,
) -> std::io::Result<ScriptOutcome> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Project lifecycle scripts run on macOS and Linux for now; this host cannot run them yet.",
    ))
}
