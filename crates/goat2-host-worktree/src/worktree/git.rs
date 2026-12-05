//! Running `git` for the worktree module.
//!
//! Ported from v1 `apps/server/src/vcs/VcsProcess.ts:100-181` (environment) and the
//! `executeGit` options used by `GitVcsDriverCore.ts` (stall and total timeouts, per-line
//! progress callbacks, allow-non-zero-exit, bounded output). Output is read as it arrives; a stall
//! timeout counts silence, so a long checkout or fetch that keeps printing progress is never cut
//! off (`gitOperationTimeouts.ts:3-8`). The deadlines cover the process itself, not only its
//! pipes: a git that closes both and keeps running is still stopped. A stopped, timed-out or
//! dropped (cancelled) run kills git's whole process group.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::mpsc;

use super::redact::mask_unfinished;

/// v1 `WORKTREE_ADD_STALL_TIMEOUT_MS` (`gitOperationTimeouts.ts:5`).
pub const WORKTREE_ADD_STALL: Duration = Duration::from_secs(120);
/// v1 `WORKTREE_BASE_FETCH_STALL_TIMEOUT_MS` (`gitOperationTimeouts.ts:8`).
pub const WORKTREE_BASE_FETCH_STALL: Duration = Duration::from_secs(120);
/// v1 `WORKTREE_REMOVE_TIMEOUT_MS` (`gitOperationTimeouts.ts:10`).
pub const WORKTREE_REMOVE_TIMEOUT: Duration = Duration::from_secs(300);
/// Total limit for short read-only commands (rev-parse, config, for-each-ref).
pub const QUICK_TIMEOUT: Duration = Duration::from_secs(30);

/// Machine-readable stdout kept whole up to v1's `INDEX_LIST_MAX_BYTES` (`worktreeRemoval.ts:10`);
/// beyond it the output is marked truncated and callers that parse it refuse it.
pub const STDOUT_CAP: usize = 64 << 20;
/// Stderr keeps its tail, which is what explains a failure.
const STDERR_CAP: usize = 1 << 20;
/// A line longer than this is cut (masking a credential the cut leaves unfinished).
const PARTIAL_LINE_CAP: usize = 64 * 1024;
/// After git exits, how long its pipes are still read: a hook may leave a descendant holding them.
const EXIT_DRAIN: Duration = Duration::from_secs(2);
/// "Text file busy" on macOS and Linux.
const ETXTBSY: i32 = 26;

/// v1 `REPOSITORY_SELECTORS` (`VcsProcess.ts:159-167`): inherited selectors such as a hook's
/// `GIT_DIR` are unset so git finds the repository from the working directory.
const REPOSITORY_SELECTORS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_QUARANTINE_PATH",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// v1 `SERVER_GIT_CONFIG` (`VcsProcess.ts:145-149`): no auto maintenance from GOAT's own git
/// calls, and bare repositories only when named explicitly.
const SERVER_GIT_CONFIG: [(&str, &str); 3] = [
    ("safe.bareRepository", "explicit"),
    ("maintenance.auto", "false"),
    ("gc.auto", "0"),
];

/// v1 `STATUS_UPSTREAM_REFRESH_ENV` (`statusRefreshEnvironment.ts:1-7`): a fetch never waits for
/// a credential prompt nobody can answer.
pub const NON_INTERACTIVE_ENV: [(&str, &str); 5] = [
    ("GCM_INTERACTIVE", "never"),
    ("GIT_ASKPASS", ""),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("SSH_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
];

/// Receives each stderr output line (split on `\n` and `\r`), after redaction.
pub type LineSink<'a> = &'a (dyn Fn(&str) + Send + Sync);

/// Receives each stdout (`is_stderr = false`) and stderr (`is_stderr = true`) output line
/// (split on `\n` and `\r`), after shared fail-closed redaction.
pub type StreamLineSink<'a> = &'a (dyn Fn(bool, &str) + Send + Sync);

#[derive(Default)]
pub struct GitOptions<'a> {
    pub env: Vec<(String, String)>,
    /// Retain stdout as bytes instead of decoding it into text.
    pub raw_stdout: bool,
    pub allow_non_zero_exit: bool,
    /// Stop when neither stream printed anything for this long.
    pub stall: Option<Duration>,
    /// Stop after this long in total. With neither this nor `stall` (and not `unbounded`) the
    /// limit is [`QUICK_TIMEOUT`].
    pub timeout: Option<Duration>,
    /// No time limit at all (v1 `timeoutMs: null`, as for submodule updates).
    pub unbounded: bool,
    pub on_line: Option<LineSink<'a>>,
    pub on_stream_line: Option<StreamLineSink<'a>>,
    pub stdin: Option<String>,
    /// Failure text when git exits non-zero, before the end of its stderr.
    pub fallback_detail: Option<&'static str>,
    /// Overrides [`STDOUT_CAP`] (tests).
    pub max_stdout: Option<usize>,
    /// Overrides the stderr capture limit.
    pub max_stderr: Option<usize>,
    /// An exact stderr line (trailing whitespace aside) looked for before redaction, so a caller
    /// can tell git's messages apart even when redaction would mask a name in them.
    pub stderr_watch: Option<&'a str>,
    /// Kept until git has exited, also when the run is cancelled: a cancelled run kills git's
    /// group and lets go of this only once git is gone (a repository's worktree admin lock,
    /// admin.rs, so the next admin command never overlaps a dying one).
    pub hold_until_exit: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
}

#[derive(Debug, Clone)]
pub struct GitOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    /// Kept raw stdout; call [`complete`] before parsing it as a complete answer.
    pub stdout_bytes: Vec<u8>,
    pub stderr: String,
    /// Stdout went past its cap; `stdout` holds only its beginning.
    pub stdout_truncated: bool,
    /// Stdout was not read to its end: something git started still held the pipe when the run
    /// stopped listening, so `stdout` may be missing its end.
    pub stdout_unfinished: bool,
    /// [`GitOptions::stderr_watch`] was printed.
    pub stderr_watch_seen: bool,
}

impl GitOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
    /// Trimmed stdout of a successful command, else empty (v1 `output`, `worktreeCheckout.ts:149`).
    pub fn ok_stdout(&self) -> &str {
        if self.success() {
            self.stdout.trim()
        } else {
            ""
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitFailureReason {
    Spawn,
    Stalled,
    TimedOut,
    NonZeroExit,
    /// Machine-readable output went past [`STDOUT_CAP`].
    OutputTooLarge,
    /// Machine-readable output was not read to its end.
    OutputIncomplete,
    /// Not enough free disk space for a new worktree.
    DiskSpace,
    /// A branch a new worktree should create already exists and cannot be reused.
    BranchAlreadyExists,
    Carry,
    InvalidInput,
    /// The checkout is being cleaned up (worktree/lease.rs exclusive holder): nothing was done.
    WorkspaceBusy,
}

/// v1 `GitCommandError` (operation, command, cwd, detail, reason, exit code).
#[derive(Debug, Clone, thiserror::Error)]
#[error("{detail}")]
pub struct GitCommandError {
    pub operation: &'static str,
    pub command: String,
    pub cwd: PathBuf,
    pub detail: String,
    pub reason: GitFailureReason,
    pub exit_code: Option<i32>,
}

impl GitCommandError {
    pub fn new(
        operation: &'static str,
        cwd: &Path,
        reason: GitFailureReason,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            operation,
            command: "git".into(),
            cwd: cwd.to_path_buf(),
            detail: detail.into(),
            reason,
            exit_code: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Git {
    program: PathBuf,
}

impl Default for Git {
    fn default() -> Self {
        Self {
            program: PathBuf::from("git"),
        }
    }
}

/// Kills a process group when dropped while armed, so a cancelled run leaves no git or hook
/// behind.
pub use goat2_engine_api::GroupGuard;

// On cancellation, closing stdin lets update-ref abort its prepared transaction and remove its
// ref locks. Only kill the process group if it fails to exit after that bounded grace period.
struct RefTransaction {
    child: Option<tokio::process::Child>,
    input: Option<tokio::process::ChildStdin>,
    guard: Option<GroupGuard>,
}

impl Drop for RefTransaction {
    fn drop(&mut self) {
        drop(self.input.take());
        let (Some(mut child), Some(mut guard)) = (self.child.take(), self.guard.take()) else {
            return;
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(5), child.wait()).await,
                    Ok(Ok(_))
                ) {
                    guard.kill();
                    let _ = child.wait().await;
                }
                guard.disarm();
            });
        }
    }
}

/// Owns the git child; dropped before git exited (a cancelled run), it kills git and keeps
/// [`GitOptions::hold_until_exit`] until git is gone.
struct ExitGate {
    child: Option<tokio::process::Child>,
    hold: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
    exited: bool,
}

impl Drop for ExitGate {
    fn drop(&mut self) {
        if self.exited {
            return;
        }
        let (Some(mut child), Some(hold)) = (self.child.take(), self.hold.take()) else {
            return;
        };
        let _ = child.start_kill();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                // No time cap: the hold goes only once git is confirmed gone (a git stuck in
                // uninterruptible I/O keeps its repository's admin commands waiting, never
                // overlapping). A wait error falls back to watching the process id.
                let pid = child.id();
                while child.wait().await.is_err() {
                    if !process_alive(pid) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                drop(hold);
            });
        }
    }
}

/// Whether a process id still names a process (zombies included).
fn process_alive(pid: Option<u32>) -> bool {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // SAFETY: signal 0 only checks that the process exists.
        return unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    }
    let _ = pid;
    false
}

impl Git {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    async fn require_files_backend(&self, cwd: &Path) -> Result<(), String> {
        let backend = self
            .run(
                "worktree.snapshot",
                cwd,
                &["config", "--get", "extensions.refStorage"],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| "cannot inspect Git ref backend")?;
        if !((backend.exit_code == Some(1) && backend.stdout.is_empty())
            || (backend.exit_code == Some(0) && backend.stdout.trim() == "files"))
        {
            return Err("unsupported Git ref backend".into());
        }
        Ok(())
    }

    /// Read-only preflight; a later removal must still check the ref under its transaction lock.
    pub(crate) async fn direct_ref_matches(
        &self,
        cwd: &Path,
        reference: &str,
        oid: &str,
    ) -> Result<bool, String> {
        self.require_files_backend(cwd).await?;
        let kind = self
            .run(
                "worktree.snapshot",
                cwd,
                &["symbolic-ref", "--quiet", "--no-recurse", reference],
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| "cannot inspect snapshot ref")?;
        if kind.exit_code == Some(0) {
            return Ok(false);
        }
        if kind.exit_code != Some(1) || !kind.stdout.is_empty() {
            return Err("cannot inspect snapshot ref".into());
        }
        let resolved = self
            .run(
                "worktree.snapshot",
                cwd,
                &["rev-parse", "--verify", "--quiet", reference],
                GitOptions {
                    allow_non_zero_exit: true,
                    max_stdout: Some(256),
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| "cannot resolve snapshot ref")?;
        match resolved.exit_code {
            Some(0) if !resolved.stdout_truncated => Ok(resolved.stdout.trim() == oid),
            Some(1) if resolved.stdout.is_empty() => Ok(false),
            _ => Err("cannot resolve snapshot ref".into()),
        }
    }

    /// Delete a direct ref while holding Git's prepared transaction lock during the type check.
    /// Restricted to the files ref backend: other backends are not covered by this proof.
    pub(crate) async fn delete_direct_ref(
        &self,
        cwd: &Path,
        reference: &str,
        oid: &str,
    ) -> Result<(), String> {
        use tokio::io::AsyncBufReadExt;
        self.require_files_backend(cwd).await?;
        let operation = async {
            let mut cmd = Command::new(&self.program);
            cmd.args(["update-ref", "--stdin"]).current_dir(cwd);
            for name in REPOSITORY_SELECTORS {
                cmd.env_remove(name);
            }
            cmd.env("GIT_OPTIONAL_LOCKS", "0");
            for (key, value) in server_git_config_env(std::env::var("GIT_CONFIG_COUNT").ok()) {
                cmd.env(key, value);
            }
            goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
            goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            #[cfg(unix)]
            cmd.process_group(0);
            let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
                .map_err(|_| "cannot start Git ref transaction")?;
            let guard = GroupGuard::new(child.id());
            let input = child.stdin.take().ok_or("missing Git transaction input")?;
            let mut output = tokio::io::BufReader::new(
                child
                    .stdout
                    .take()
                    .ok_or("missing Git transaction output")?,
            );
            let mut transaction = RefTransaction {
                child: Some(child),
                input: Some(input),
                guard: Some(guard),
            };
            let input = transaction
                .input
                .as_mut()
                .ok_or("missing Git transaction input")?;
            async fn reply(
                output: &mut tokio::io::BufReader<tokio::process::ChildStdout>,
                expected: &str,
            ) -> Result<(), &'static str> {
                let mut line = String::new();
                (&mut *output)
                    .take(256)
                    .read_line(&mut line)
                    .await
                    .map_err(|_| "cannot read Git transaction reply")?;
                if line != expected {
                    return Err("Git ref transaction refused");
                }
                Ok(())
            }
            input
                .write_all(b"start\n")
                .await
                .map_err(|_| "cannot start Git ref transaction")?;
            reply(&mut output, "start: ok\n").await?;
            input
                .write_all(
                    format!("option no-deref\ndelete {reference} {oid}\nprepare\n").as_bytes(),
                )
                .await
                .map_err(|_| "cannot prepare Git ref transaction")?;
            reply(&mut output, "prepare: ok\n").await?;
            let kind = self
                .run(
                    "worktree.snapshot",
                    cwd,
                    &["symbolic-ref", "--quiet", "--no-recurse", reference],
                    GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|_| "cannot inspect snapshot ref")?;
            if kind.exit_code != Some(1) || !kind.stdout.is_empty() {
                input
                    .write_all(b"abort\n")
                    .await
                    .map_err(|_| "cannot abort Git ref transaction")?;
                reply(&mut output, "abort: ok\n").await?;
                drop(transaction.input.take());
                transaction
                    .child
                    .as_mut()
                    .ok_or("missing Git transaction child")?
                    .wait()
                    .await
                    .map_err(|_| "cannot wait for aborted Git ref transaction")?;
                transaction
                    .guard
                    .as_mut()
                    .ok_or("missing Git transaction guard")?
                    .disarm();
                return Err("snapshot ref is symbolic or inaccessible");
            }
            input
                .write_all(b"commit\n")
                .await
                .map_err(|_| "cannot commit Git ref transaction")?;
            reply(&mut output, "commit: ok\n").await?;
            drop(transaction.input.take());
            let status = transaction
                .child
                .as_mut()
                .ok_or("missing Git transaction child")?
                .wait()
                .await
                .map_err(|_| "cannot wait for Git ref transaction")?;
            if !status.success() {
                return Err("Git ref transaction failed");
            }
            transaction
                .guard
                .as_mut()
                .ok_or("missing Git transaction guard")?
                .disarm();
            Ok(())
        };
        tokio::time::timeout(Duration::from_secs(10), operation)
            .await
            .map_err(|_| "Git ref transaction timed out".to_string())?
            .map_err(str::to_string)
    }

    /// Runs git and returns its output. Non-zero exit is an error unless
    /// `allow_non_zero_exit`; a stall, timeout or cancellation kills git's whole process group.
    pub async fn run<S: AsRef<str>>(
        &self,
        operation: &'static str,
        cwd: &Path,
        args: &[S],
        mut opts: GitOptions<'_>,
    ) -> Result<GitOutput, GitCommandError> {
        let args: Vec<String> = args.iter().map(|a| a.as_ref().to_string()).collect();
        let command = format!("git {}", args.join(" "));
        let fail = |reason, detail: String, exit_code| GitCommandError {
            operation,
            command: command.clone(),
            cwd: cwd.to_path_buf(),
            detail,
            reason,
            exit_code,
        };
        let mut cmd = Command::new(&self.program);
        cmd.args(&args).current_dir(cwd);
        for name in REPOSITORY_SELECTORS {
            cmd.env_remove(name);
        }
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
        for (key, value) in server_git_config_env(std::env::var("GIT_CONFIG_COUNT").ok()) {
            cmd.env(key, value);
        }
        for (key, value) in &opts.env {
            cmd.env(key, value);
        }
        cmd.stdin(if opts.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        #[cfg(unix)]
        cmd.process_group(0);
        goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);
        // A program written a moment ago can be "busy" (ETXTBSY) while another thread of this
        // process forks and briefly holds the writer's descriptor: retry a few times.
        let mut attempts = 0u64;
        let spawned = loop {
            match goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()) {
                Ok(child) => break child,
                Err(e) if e.raw_os_error() == Some(ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
                }
                Err(e) => {
                    return Err(fail(
                        GitFailureReason::Spawn,
                        format!("Failed to spawn Git process: {e}"),
                        None,
                    ));
                }
            }
        };
        let mut gate = ExitGate {
            child: Some(spawned),
            hold: opts.hold_until_exit.take(),
            exited: false,
        };
        let child = gate.child.as_mut().expect("just spawned");
        let mut guard = GroupGuard::new(child.id());
        if let Some(input) = opts.stdin.clone()
            && let Some(mut stdin) = child.stdin.take()
        {
            tokio::spawn(async move {
                let _ = stdin.write_all(input.as_bytes()).await;
            });
        }
        let (tx, mut rx) = mpsc::channel::<(bool, Vec<u8>)>(64);
        let mut pumps = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let tx = tx.clone();
            pumps.push(tokio::spawn(async move { pump(&mut out, false, tx).await }));
        }
        if let Some(mut err) = child.stderr.take() {
            let tx = tx.clone();
            pumps.push(tokio::spawn(async move { pump(&mut err, true, tx).await }));
        }
        drop(tx);

        let start = Instant::now();
        let total = match (opts.timeout, opts.stall, opts.unbounded) {
            (Some(t), _, _) => Some(t),
            (None, None, false) => Some(QUICK_TIMEOUT),
            _ => None,
        };
        let stdout_cap = opts.max_stdout.unwrap_or(STDOUT_CAP);
        let mut last = start;
        let mut out = Stream::new(stdout_cap, false);
        let mut err = Stream::new(opts.max_stderr.unwrap_or(STDERR_CAP), true);
        err.watch = opts.stderr_watch.map(str::to_string);
        let out_stream_fn = opts
            .on_stream_line
            .map(|s| move |line: &str| s(false, line));
        let err_stream_fn = (opts.on_line.is_some() || opts.on_stream_line.is_some()).then(|| {
            let on_line = opts.on_line;
            let on_stream = opts.on_stream_line;
            move |line: &str| {
                if let Some(f) = on_line {
                    f(line);
                }
                if let Some(f) = on_stream {
                    f(true, line);
                }
            }
        });
        let out_sink = out_stream_fn.as_ref().map(|f| f as LineSink<'_>);
        let err_sink = err_stream_fn.as_ref().map(|f| f as LineSink<'_>);
        // Both streams share one redaction state: a credential seen on stdout hides the rest
        // of stderr (fail closed). `on_line` stays stderr-only; `on_stream_line` receives both.
        let mut state = super::redact::LineState::default();
        let mut exited = None;
        let mut pipes_open = true;
        let mut drain_until: Option<Instant> = None;
        // Whether each pipe was read to its end; stdout that was not is incomplete.
        let (mut out_eof, mut err_eof) = (false, false);
        loop {
            if exited.is_some() && !pipes_open {
                break;
            }
            let stall_at = opts.stall.map(|s| last + s);
            let total_at = total.map(|t| start + t);
            let deadline = [stall_at, total_at, drain_until]
                .into_iter()
                .flatten()
                .min();
            let sleep = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                next = rx.recv(), if pipes_open => match next {
                    Some((is_err, chunk)) if chunk.is_empty() => {
                        if is_err { err_eof = true } else { out_eof = true }
                        if out_eof && err_eof {
                            pipes_open = false;
                        }
                    }
                    Some((is_err, chunk)) => {
                        last = Instant::now();
                        if is_err { err.push(&chunk, err_sink, &mut state) } else { out.push(&chunk, out_sink, &mut state) }
                    }
                    None => pipes_open = false,
                },
                status = child.wait(), if exited.is_none() => {
                    let status = status.map_err(|e| {
                        fail(GitFailureReason::Spawn, format!("Git did not exit: {e}"), None)
                    })?;
                    exited = Some(status);
                    // Reaped: its process-group id may be reused from now on, so a later
                    // cancellation must not signal it (what git left running is not GOAT's to stop).
                    guard.disarm();
                    drain_until = Some(Instant::now() + EXIT_DRAIN);
                },
                () = sleep => {
                    if exited.is_some() {
                        // Git exited; a descendant still holds its pipes. Stop reading them.
                        break;
                    }
                    guard.kill();
                    let _ = child.start_kill();
                    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                    guard.disarm();
                    let stalled = match (stall_at, total_at) {
                        (Some(s), Some(t)) => s < t,
                        (Some(_), None) => true,
                        _ => false,
                    };
                    let detail = if stalled {
                        format!(
                            "{command} printed nothing for {} s and was stopped.",
                            opts.stall.unwrap_or_default().as_secs()
                        )
                    } else {
                        format!(
                            "{command} did not finish within {} s and was stopped.",
                            total.unwrap_or_default().as_secs()
                        )
                    };
                    let reason = if stalled { GitFailureReason::Stalled } else { GitFailureReason::TimedOut };
                    return Err(fail(reason, detail, None));
                }
            }
        }
        // Git exited on its own: whatever it left running is not GOAT's to stop (v1 leaves it too).
        // The pumps go on reading (and dropping) what it writes until it closes the pipes.
        guard.disarm();
        gate.exited = true;
        drop(pumps);
        drop(rx);
        out.finish(out_sink, &mut state);
        err.finish(err_sink, &mut state);
        let status = exited.expect("loop ends after exit");
        let (stdout, stdout_bytes) = if opts.raw_stdout {
            (String::new(), out.buf)
        } else {
            (String::from_utf8_lossy(&out.buf).into_owned(), Vec::new())
        };
        let output = GitOutput {
            exit_code: status.code(),
            stdout,
            stdout_bytes,
            stderr: String::from_utf8_lossy(&err.buf).into_owned(),
            stdout_truncated: out.truncated,
            stdout_unfinished: !out_eof,
            stderr_watch_seen: err.seen,
        };
        if !output.success() && !opts.allow_non_zero_exit {
            let base = opts
                .fallback_detail
                .map(str::to_string)
                .unwrap_or_else(|| format!("{command} failed"));
            let detail = match stderr_summary(&output.stderr) {
                Some(tail) => format!("{base}: {tail}"),
                None => base,
            };
            return Err(fail(
                GitFailureReason::NonZeroExit,
                detail,
                output.exit_code,
            ));
        }
        Ok(output)
    }

    /// Trimmed stdout of a command that must succeed, with the quick timeout. Refuses output
    /// past the cap, since callers parse it.
    pub async fn stdout<S: AsRef<str>>(
        &self,
        operation: &'static str,
        cwd: &Path,
        args: &[S],
    ) -> Result<String, GitCommandError> {
        let out = self
            .run(operation, cwd, args, GitOptions::default())
            .await?;
        complete(operation, cwd, &out)?;
        Ok(out.stdout.trim().to_string())
    }

    /// Trimmed stdout, or empty when git exits non-zero (v1's lenient reads). Refuses output past
    /// the cap.
    pub async fn lenient<S: AsRef<str>>(
        &self,
        operation: &'static str,
        cwd: &Path,
        args: &[S],
    ) -> Result<String, GitCommandError> {
        let out = self
            .run(
                operation,
                cwd,
                args,
                GitOptions {
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await?;
        complete(operation, cwd, &out)?;
        Ok(out.ok_stdout().to_string())
    }
}

/// An error when the output was cut and so cannot be parsed as complete.
pub fn complete(
    operation: &'static str,
    cwd: &Path,
    out: &GitOutput,
) -> Result<(), GitCommandError> {
    if out.stdout_truncated {
        return Err(GitCommandError::new(
            operation,
            cwd,
            GitFailureReason::OutputTooLarge,
            format!(
                "Git printed more than {} MB; GOAT does not read a partial answer.",
                STDOUT_CAP >> 20
            ),
        ));
    }
    if out.stdout_unfinished {
        return Err(GitCommandError::new(
            operation,
            cwd,
            GitFailureReason::OutputIncomplete,
            "Git exited while something it started still held its output open; GOAT does not read a partial answer.",
        ));
    }
    Ok(())
}

/// v1 `gitConfigEnv` (`VcsProcess.ts:100-134`): append GOAT's settings after any inherited
/// `GIT_CONFIG_COUNT` entries; an inherited count git would reject leaves the env alone.
pub fn server_git_config_env(inherited: Option<String>) -> Vec<(String, String)> {
    let start = match inherited.as_deref().map(str::trim) {
        None | Some("") => 0,
        Some(raw) => match raw.trim_start_matches('+').parse::<usize>() {
            Ok(n) => n,
            Err(_) => return Vec::new(),
        },
    };
    let mut env = Vec::new();
    for (i, (key, value)) in SERVER_GIT_CONFIG.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{}", start + i), (*key).to_string()));
        env.push((
            format!("GIT_CONFIG_VALUE_{}", start + i),
            (*value).to_string(),
        ));
    }
    env.push((
        "GIT_CONFIG_COUNT".into(),
        (start + SERVER_GIT_CONFIG.len()).to_string(),
    ));
    env
}

/// Reads one of git's pipes into the run. An empty chunk marks a clean end of the stream; a read
/// that fails (other than an interrupted one, which is retried) ends it without that mark, so
/// the output counts as unfinished. Once the run stops listening, the pipe is still read (and
/// the bytes dropped) until every writer closes it: a hook may have started something that keeps
/// writing, and a closed pipe would kill it with SIGPIPE.
pub async fn pump(
    reader: &mut (impl AsyncReadExt + Unpin),
    is_err: bool,
    tx: mpsc::Sender<(bool, Vec<u8>)>,
) {
    let mut buf = vec![0u8; 8192];
    let mut listening = true;
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => {
                if listening {
                    let _ = tx.send((is_err, Vec::new())).await;
                }
                return;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return,
            Ok(n) => {
                if listening && tx.send((is_err, buf[..n].to_vec())).await.is_err() {
                    listening = false;
                }
            }
        }
    }
}

/// One output stream: the kept bytes (head for stdout, tail for stderr) and the line splitter.
pub struct LineSplitter {
    partial: Vec<u8>,
    overflow: bool,
    cap: usize,
    /// The end of the dropped part of an overlong line, to find a PEM opening that the cut hid.
    dropped_tail: Vec<u8>,
    dropped_key_opening: bool,
    after_cr: bool,
}

/// What a dropped part must not hide: the start of a PEM block.
const KEY_OPENING: &[u8] = b"-----BEGIN";
/// Appended to a cut line whose dropped part opened a PEM block. No END marker carries this
/// label, so the log hides everything after it (fail closed).
pub const DROPPED_KEY_MARKER: &str = " -----BEGIN DROPPED PRIVATE KEY-----";

impl LineSplitter {
    pub fn new(cap: usize) -> Self {
        Self {
            partial: Vec::new(),
            overflow: false,
            cap,
            dropped_tail: Vec::new(),
            dropped_key_opening: false,
            after_cr: false,
        }
    }
    /// Splits `chunk` into lines for `sink(line, cut)`; `cut` says the line was too long and
    /// its rest was dropped unseen, so the caller hides what follows ([`LineState::hide_rest`]).
    ///
    /// [`LineState::hide_rest`]: super::redact::LineState::hide_rest
    pub fn push(&mut self, chunk: &[u8], sink: &mut dyn FnMut(&str, bool)) {
        for &b in chunk {
            if b == b'\n' && self.after_cr {
                // CRLF is one line break.
                self.after_cr = false;
                continue;
            }
            self.after_cr = b == b'\r';
            if b == b'\n' || b == b'\r' {
                // Blank lines reach the sink too: they end a folded header for the redactor.
                self.end_line(sink);
            } else if self.partial.len() < self.cap {
                self.partial.push(b);
            } else {
                self.overflow = true;
                if !self.dropped_key_opening {
                    if self.dropped_tail.is_empty() {
                        // The kept part's end may hold the start of the marker.
                        let keep = self.partial.len().saturating_sub(KEY_OPENING.len() - 1);
                        self.dropped_tail.extend_from_slice(&self.partial[keep..]);
                    }
                    self.dropped_tail.push(b);
                    if self.dropped_tail.ends_with(KEY_OPENING) {
                        self.dropped_key_opening = true;
                    } else if self.dropped_tail.len() > 2 * KEY_OPENING.len() {
                        let cut = self.dropped_tail.len() - (KEY_OPENING.len() - 1);
                        self.dropped_tail.drain(..cut);
                    }
                }
            }
        }
    }
    /// Flushes an unterminated last line at the end of output (nothing when there is none).
    pub fn emit(&mut self, sink: &mut dyn FnMut(&str, bool)) {
        if self.partial.is_empty() {
            self.overflow = false;
            return;
        }
        self.end_line(sink);
    }
    /// The unfinished line so far names a credential (a prompt waiting for its value).
    pub fn partial_names_credential(&self) -> bool {
        !self.partial.is_empty()
            && super::redact::names_credential(&String::from_utf8_lossy(&self.partial))
    }
    fn end_line(&mut self, sink: &mut dyn FnMut(&str, bool)) {
        let text = String::from_utf8_lossy(&self.partial);
        if self.overflow {
            // Fail closed when the cut hid a PEM opening: in the dropped part, across the cut, or
            // as a header whose start was kept and whose rest was dropped.
            let marker =
                if self.dropped_key_opening || super::redact::has_unfinished_key_opening(&text) {
                    DROPPED_KEY_MARKER
                } else {
                    ""
                };
            sink(&format!("{}…{marker}", mask_unfinished(&text)), true);
        } else {
            sink(&text, false);
        }
        self.partial.clear();
        self.overflow = false;
        self.dropped_tail.clear();
        self.dropped_key_opening = false;
    }
}

struct Stream {
    buf: Vec<u8>,
    cap: usize,
    /// Stderr: keeps its tail, redacted as it streams.
    keep_tail: bool,
    truncated: bool,
    lines: LineSplitter,
    /// [`GitOptions::stderr_watch`] and whether it was seen.
    watch: Option<String>,
    seen: bool,
}

impl Stream {
    fn new(cap: usize, keep_tail: bool) -> Self {
        Self {
            buf: Vec::new(),
            cap,
            keep_tail,
            truncated: false,
            lines: LineSplitter::new(PARTIAL_LINE_CAP),
            watch: None,
            seen: false,
        }
    }
    /// `state` is the run's redaction state, shared by both streams; it carries open PEM blocks
    /// (a key whose opening scrolled out of the kept tail still has its body masked) and hiding.
    fn push(
        &mut self,
        chunk: &[u8],
        sink: Option<LineSink<'_>>,
        state: &mut super::redact::LineState,
    ) {
        if !self.keep_tail {
            // Stdout stays raw in the buffer (callers parse it); its lines are redacted below.
            let room = self.cap.saturating_sub(self.buf.len());
            if chunk.len() > room {
                self.truncated = true;
            }
            self.buf.extend_from_slice(&chunk[..chunk.len().min(room)]);
        }
        let Self {
            buf,
            cap,
            keep_tail,
            truncated,
            lines,
            watch,
            seen,
        } = self;
        lines.push(chunk, &mut |l, cut| {
            line(
                l, cut, state, watch, seen, *keep_tail, buf, *cap, truncated, sink,
            );
        });
        // A line not finished yet that names a credential hides what follows on both streams.
        if lines.partial_names_credential() {
            state.hide_rest();
        }
    }
    fn finish(&mut self, sink: Option<LineSink<'_>>, state: &mut super::redact::LineState) {
        let Self {
            buf,
            cap,
            keep_tail,
            truncated,
            lines,
            watch,
            seen,
        } = self;
        lines.emit(&mut |l, cut| {
            line(
                l, cut, state, watch, seen, *keep_tail, buf, *cap, truncated, sink,
            );
        });
    }
}

/// One output line: looked at raw for the watched line, then redacted and kept or passed on.
#[allow(clippy::too_many_arguments)]
fn line(
    raw: &str,
    cut: bool,
    state: &mut super::redact::LineState,
    watch: &Option<String>,
    seen: &mut bool,
    keep_tail: bool,
    buf: &mut Vec<u8>,
    cap: usize,
    truncated: &mut bool,
    sink: Option<LineSink<'_>>,
) {
    if !cut && watch.as_deref() == Some(raw.trim_end()) {
        *seen = true;
    }
    let redacted = super::redact::redact_log_line(raw, state);
    if cut {
        state.hide_rest();
    }
    if keep_tail {
        keep(buf, cap, truncated, &redacted);
    }
    if let Some(sink) = sink {
        sink(&redacted);
    }
}

fn keep(buf: &mut Vec<u8>, cap: usize, truncated: &mut bool, redacted: &str) {
    buf.extend_from_slice(redacted.as_bytes());
    buf.push(b'\n');
    if buf.len() > 2 * cap {
        let cut = buf.len() - cap;
        buf.drain(..cut);
        *truncated = true;
    }
}

/// The last meaningful stderr lines, for a failure message.
pub fn stderr_summary(stderr: &str) -> Option<String> {
    // Error details reach threads and reports, so they are redacted like the preparation log:
    // line by line, carrying open PEM blocks, before the last lines are kept.
    let mut open_keys = super::redact::LineState::default();
    let redacted: Vec<String> = stderr
        .split(['\n', '\r'])
        .map(|l| super::redact::redact_log_line(l, &mut open_keys))
        .collect();
    let lines: Vec<&str> = redacted
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let tail = lines[lines.len().saturating_sub(3)..].join(" ");
    Some(if tail.chars().count() > 600 {
        let cut: String = tail.chars().take(599).collect();
        format!("{cut}…")
    } else {
        tail
    })
}

#[cfg(test)]
mod tests {
    use super::{Git, GitOptions, complete};
    use std::path::Path;

    #[tokio::test]
    async fn dropped_prepared_ref_transaction_releases_its_lock() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let output = goat2_host_testkit::git()
                .current_dir(dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        run(&["init", "-q"]);
        run(&["config", "user.name", "Test"]);
        run(&["config", "user.email", "test@example.invalid"]);
        run(&["commit", "--allow-empty", "-qm", "base"]);
        let oid = run(&["rev-parse", "HEAD"]);
        let reference = "refs/goat/snapshots/thread/cancel";
        run(&["update-ref", reference, &oid]);
        let mut command = tokio::process::Command::new("git");
        command
            .current_dir(dir.path())
            .args(["update-ref", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        goat2_engine_api::process::scrub_host_runtime_env(command.as_std_mut());
        #[cfg(unix)]
        command.process_group(0);
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).unwrap();
        let guard = super::GroupGuard::new(child.id());
        let mut input = child.stdin.take().unwrap();
        let mut output = tokio::io::BufReader::new(child.stdout.take().unwrap());
        input
            .write_all(
                format!("start\noption no-deref\ndelete {reference} {oid}\nprepare\n").as_bytes(),
            )
            .await
            .unwrap();
        let mut line = String::new();
        output.read_line(&mut line).await.unwrap();
        assert_eq!(line, "start: ok\n");
        line.clear();
        output.read_line(&mut line).await.unwrap();
        assert_eq!(line, "prepare: ok\n");
        let lock = dir
            .path()
            .join(".git/refs/goat/snapshots/thread/cancel.lock");
        assert!(lock.exists());
        drop(super::RefTransaction {
            child: Some(child),
            input: Some(input),
            guard: Some(guard),
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while lock.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(run(&["rev-parse", "--verify", reference]), oid);
    }

    #[tokio::test]
    async fn stdout_bytes_preserve_invalid_utf8() {
        let cwd = Path::new(".");
        let out = Git::new("printf")
            .run(
                "test",
                cwd,
                &["valid\\377end"],
                GitOptions {
                    raw_stdout: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        complete("test", cwd, &out).unwrap();
        assert_eq!(out.stdout_bytes, b"valid\xffend");
        assert!(out.stdout.is_empty());
        let decoded = Git::new("printf")
            .run("test", cwd, &["valid\\377end"], GitOptions::default())
            .await
            .unwrap();
        assert_eq!(decoded.stdout, "valid\u{fffd}end");
        assert!(decoded.stdout_bytes.is_empty());
    }

    #[tokio::test]
    async fn normal_git_output_does_not_keep_a_second_byte_copy() {
        let cwd = Path::new(".");
        let out = Git::new("printf")
            .run("test", cwd, &["hello"], GitOptions::default())
            .await
            .unwrap();
        assert_eq!(out.stdout, "hello");
        assert!(out.stdout_bytes.is_empty());
    }
}
