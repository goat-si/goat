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

use goat2_engine_api::spawn_guard::ProcessTree;
pub use goat2_host_kit::cancel::CancellationToken;
use goat2_host_kit::fenced_start::{
    NEVER_RAN, fenced_command, find_for_work, never_ran, sign_in_hint_for,
};

mod cancel_push;
pub use cancel_push::{GIT_PUSH_TIMEOUT, GitPushRequest};
mod stream;
use stream::Stream;
pub use stream::{DROPPED_KEY_MARKER, LineSplitter, stderr_summary};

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
    /// Binary standard input (a pack for `index-pack --stdin`); written after [`Self::stdin`].
    pub stdin_bytes: Option<Vec<u8>>,
    /// Failure text when git exits non-zero, before the end of its stderr.
    pub fallback_detail: Option<&'static str>,
    /// Overrides [`STDOUT_CAP`] (tests).
    pub max_stdout: Option<usize>,
    /// Overrides the stderr capture limit.
    pub max_stderr: Option<usize>,
    /// An exact stderr line (trailing whitespace aside) looked for before redaction, so a caller
    /// can tell git's messages apart even when redaction would mask a name in them.
    pub stderr_watch: Option<&'a str>,
    /// When set, strips inherited `GIT_CONFIG_COUNT`/`GIT_CONFIG_PARAMETERS`/`GIT_CONFIG` and
    /// proxy environment variables so `opts.env` defines a completely isolated Git configuration.
    pub isolate_git_config: bool,
    /// When set, scrubs inherited GOAT host-runtime identity/secret and provider/VCS token env
    /// variables even when `isolate_git_config` is false (used by non-Unix managed bootstrap, R4 P1-4).
    pub scrub_host_env: bool,
    /// Kept until git has exited, also when the run is cancelled: a cancelled run kills git's
    /// group and lets go of this only once git is gone (a repository's worktree admin lock,
    /// admin.rs, so the next admin command never overlaps a dying one).
    pub hold_until_exit: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
    /// Cooperative cancellation token: when triggered before or during execution, kills git's
    /// entire process group, reaps the child synchronously, and returns [`GitFailureReason::Cancelled`].
    pub cancel: Option<CancellationToken>,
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
    Cancelled,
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
    /// The repository's `post-checkout` hook is unapproved or changed since its approval
    /// (`create.rs` hook digest gate): a person may review and approve it.
    HookApproval,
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
    hardening: Option<std::sync::Arc<GitHardening>>,
    bare_root: Option<PathBuf>,
    /// See [Git::with_private_folders].
    private_folders: Vec<PathBuf>,
}

impl Default for Git {
    fn default() -> Self {
        Self {
            program: PathBuf::from("git"),
            hardening: None,
            bare_root: None,
            private_folders: Vec::new(),
        }
    }
}

mod hardening;
pub use hardening::{GitHardening, NON_INTERACTIVE_ENV};
use hardening::{REPOSITORY_SELECTORS, SERVER_GIT_CONFIG};

/// Kills a process group when dropped while armed, so a cancelled run leaves no git or hook
/// behind.
pub use goat2_engine_api::GroupGuard;

/// Owns the git child; dropped before git exited (a cancelled run), it kills git and keeps
/// [`GitOptions::hold_until_exit`] until git is gone.
struct ExitGate {
    child: Option<tokio::process::Child>,
    /// Windows: git and all it starts (git on PATH there is a wrapper around the real one).
    tree: ProcessTree,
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
        self.tree.terminate();
        let _ = child.start_kill();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let tree = self.tree.clone();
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
                tree_empty(&tree).await;
                drop(hold);
            });
        }
    }
}

/// Waits until no process of a terminated tree is left (Windows; returns at once elsewhere, and
/// when Windows cannot tell).
async fn tree_empty(tree: &ProcessTree) {
    while tree.alive() == Some(true) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The error for a git command whose working folder is missing on this machine.
pub fn missing_folder_message(cwd: &Path) -> String {
    format!(
        "Project folder \"{}\" does not exist on this machine.",
        cwd.display()
    )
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

/// Never returns without a token.
async fn wait_for_cancel(cancel: Option<&CancellationToken>) {
    match cancel {
        Some(cancel) => cancel.cancelled().await,
        None => std::future::pending().await,
    }
}

impl Git {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            hardening: None,
            bare_root: None,
            private_folders: Vec::new(),
        }
    }
    /// The same git program with `hardening` applied to every run (it replaces any earlier profile).
    pub fn hardened(&self, hardening: GitHardening) -> Self {
        Self {
            program: self.program.clone(),
            hardening: Some(std::sync::Arc::new(hardening)),
            bare_root: self.bare_root.clone(),
            private_folders: self.private_folders.clone(),
        }
    }
    /// Sets an explicit `GIT_DIR` strictly when `cwd` matches `bare_root` (`safe.bareRepository=explicit`).
    pub fn for_bare_repo(&self, bare_root: &Path) -> Self {
        Self {
            program: self.program.clone(),
            hardening: self.hardening.clone(),
            bare_root: Some(bare_root.to_path_buf()),
            private_folders: self.private_folders.clone(),
        }
    }

    /// For work in folders of the data folder that the Vault fence hides from everything else. Git behind the fence sees these
    /// as well. Without a fence this changes nothing.
    pub fn with_private_folders(&self, folders: &[&Path]) -> Self {
        Self {
            private_folders: folders.iter().map(|folder| folder.to_path_buf()).collect(),
            ..self.clone()
        }
    }

    /// Whether this runner explicitly authorizes bare-repository access (`GIT_DIR`) at `cwd`.
    pub fn allows_explicit_bare_root(&self, cwd: &Path) -> bool {
        hardening::bare_git_dir_for(self.bare_root.as_deref(), cwd).is_some()
    }

    #[cfg(unix)]
    pub(crate) fn program(&self) -> &Path {
        &self.program
    }

    /// The plain runner this one was made from, without its profile.
    pub fn plain(&self) -> Self {
        Self::new(self.program.clone())
    }

    pub fn is_hardened(&self) -> bool {
        self.hardening.is_some()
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
        let mut args: Vec<String> = args.iter().map(|a| a.as_ref().to_string()).collect();
        let repack_args = args.clone();
        if matches!(
            operation,
            "capture snapshot"
                | "materialize snapshot"
                | "worktree.snapshot"
                | "pack handoff"
                | "pack handoff hardening"
        ) {
            if args.first().is_some_and(|a| a == "apply") {
                args.insert(1, "--whitespace=nowarn".into());
            }
            let fixed = [
                "core.pager=cat",
                "diff.external=",
                "diff.noprefix=false",
                "diff.mnemonicPrefix=false",
                "diff.submodule=short",
                "core.longpaths=true",
            ];
            args.splice(
                ..0,
                fixed
                    .into_iter()
                    .flat_map(|setting| ["-c".to_owned(), setting.to_owned()]),
            );
        }
        let _repack_flight = super::repack::Flight::enter();
        let command = format!("git {}", args.join(" "));
        if let Some(hardening) = &self.hardening {
            args.splice(0..0, hardening.config_args.iter().cloned());
        }
        let fail = |reason, detail: String, exit_code| GitCommandError {
            operation,
            command: command.clone(),
            cwd: cwd.to_path_buf(),
            detail,
            reason,
            exit_code,
        };
        if opts
            .cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(fail(
                GitFailureReason::Cancelled,
                format!("{command} was cancelled before starting."),
                None,
            ));
        }
        // A WSL share or drive-mount path that is malformed never reaches git.
        if let Err(error) = goat2_host_kit::wsl::classify_path_locality(cwd) {
            return Err(fail(
                GitFailureReason::Spawn,
                format!("The folder is not a valid WSL path: {error}."),
                None,
            ));
        }
        // Reject FIFOs, devices, oversized admin files, and /proc or /dev/fd symlink chains
        // before spawning host-side git.
        let matched_bare = hardening::bare_git_dir_for(self.bare_root.as_deref(), cwd);
        if let Err(error) =
            super::git_admin_guard::verify_git_admin_files(cwd, matched_bare.as_deref())
        {
            return Err(fail(
                GitFailureReason::Spawn,
                format!("Refused unsafe Git admin file: {error}"),
                None,
            ));
        }
        // The same for a plain start and one behind the Vault fence.
        let configure = |cmd: &mut std::process::Command| {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            cmd.no_console_window();
            // A canonical path is verbatim on Windows (`\\?\C:\...`); git gets the plain form of its
            // working folder too (#4158/#4174 did it for path arguments; lane WC R6).
            cmd.args(&args)
                .current_dir(goat2_engine_api::verbatim::plain_path(cwd));
            for name in REPOSITORY_SELECTORS {
                cmd.env_remove(name);
            }
            if let Some(dir) = hardening::bare_git_dir_for(self.bare_root.as_deref(), cwd) {
                cmd.env("GIT_DIR", dir);
            }
            cmd.env("GIT_OPTIONAL_LOCKS", "0");
            if opts.isolate_git_config {
                hardening::apply_isolated_env_scrub(cmd);
            } else {
                if opts.scrub_host_env {
                    hardening::apply_host_env_scrub(cmd);
                }
                for (key, value) in server_git_config_env(std::env::var("GIT_CONFIG_COUNT").ok()) {
                    cmd.env(key, value);
                }
            }
            for (key, value) in &opts.env {
                cmd.env(key, value);
            }
            if let Some(hardening) = &self.hardening {
                for name in &hardening.env_remove {
                    cmd.env_remove(name);
                }
                for (key, value) in &hardening.env {
                    cmd.env(key, value);
                }
            }
            goat2_engine_api::node_inspector::remove_inspector_node_options(cmd, true);
        };
        let cancelled = || {
            fail(
                GitFailureReason::Cancelled,
                format!("{command} was cancelled before starting."),
                None,
            )
        };
        let not_started = |error: std::io::Error| {
            goat2_host_kit::fenced_start::log_refusal("git", &error);
            fail(
                GitFailureReason::Spawn,
                format!("Failed to spawn Git process: {error}"),
                None,
            )
        };
        let has_stdin = opts.stdin.is_some() || opts.stdin_bytes.is_some();
        // Filters, hooks and settings of a repository run with git, so with a fence git always starts behind it.
        let private: Vec<&Path> = (self.private_folders.iter())
            .chain(&self.bare_root)
            .map(PathBuf::as_path)
            .collect();
        let found = find_for_work(&self.program, cwd, &private)
            .await
            .map_err(not_started)?;
        let is_fenced = found.fence.is_some();
        let fenced = match found.fence {
            None => None,
            Some(request) => {
                let start = async {
                    fenced_command(request, &found.path, has_stdin, configure)
                        .spawn()?
                        .confirm()
                        .await
                };
                let child = tokio::select! {
                    biased;
                    () = wait_for_cancel(opts.cancel.as_ref()) => return Err(cancelled()),
                    child = start => child.map_err(not_started)?,
                };
                #[cfg(any(test, feature = "test-support"))]
                spawn_log::record(operation, cwd, &args);
                Some((child, ProcessTree::default()))
            }
        };
        let mut cmd = std::process::Command::new(&found.path);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
        configure(&mut cmd);
        let mut cmd = Command::from(cmd);
        cmd.stdin(if has_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        // A program written a moment ago can be "busy" (ETXTBSY) while another thread of this
        // process forks and briefly holds the writer's descriptor: retry a few times.
        let mut attempts = 0u64;
        let spawned = loop {
            if let Some(started) = fenced {
                break started;
            }
            if opts
                .cancel
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                return Err(fail(
                    GitFailureReason::Cancelled,
                    format!("{command} was cancelled before starting."),
                    None,
                ));
            }
            match ProcessTree::spawn(&mut cmd, |cmd| cmd.spawn()) {
                Ok(spawned) => {
                    // Counts processes that started, not attempts (lane WC S2 review P2).
                    #[cfg(any(test, feature = "test-support"))]
                    spawn_log::record(operation, cwd, &args);
                    break spawned;
                }
                Err(e) if e.raw_os_error() == Some(ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
                }
                Err(e) => {
                    // `current_dir` that does not exist makes the spawn fail with ENOENT, which
                    // reads as "git is missing": name the missing folder instead.
                    if e.kind() == std::io::ErrorKind::NotFound && !cwd.is_dir() {
                        return Err(fail(
                            GitFailureReason::Spawn,
                            missing_folder_message(cwd),
                            None,
                        ));
                    }
                    return Err(not_started(e));
                }
            }
        };
        let (spawned, tree) = spawned;
        let mut gate = ExitGate {
            child: Some(spawned),
            tree: tree.clone(),
            hold: opts.hold_until_exit.take(),
            exited: false,
        };
        let child = gate.child.as_mut().ok_or_else(|| {
            fail(
                GitFailureReason::Spawn,
                "Spawned Git process is missing".into(),
                None,
            )
        })?;
        let mut guard = GroupGuard::new(child.id());
        let mut input = opts
            .stdin
            .take()
            .map(String::into_bytes)
            .unwrap_or_default();
        if let Some(bytes) = opts.stdin_bytes.take() {
            input.extend(bytes);
        }
        if let Some(mut stdin) = child.stdin.take() {
            tokio::spawn(async move {
                let _ = stdin.write_all(&input).await;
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
        let cancel_token = opts.cancel.take();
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
            let cancelled = async {
                match &cancel_token {
                    Some(token) => token.cancelled().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = cancelled, if exited.is_none() => {
                    guard.kill();
                    tree.terminate();
                    let _ = child.start_kill();
                    let reaped = tokio::time::timeout(Duration::from_secs(5), async {
                        let exited = child.wait().await.is_ok();
                        tree_empty(&tree).await;
                        exited
                    })
                    .await
                    .unwrap_or(false);
                    guard.disarm();
                    if reaped {
                        gate.exited = true;
                    }
                    drop(pumps);
                    drop(rx);
                    return Err(fail(
                        GitFailureReason::Cancelled,
                        format!("{command} was cancelled."),
                        None,
                    ));
                },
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
                    tree.release();
                    drain_until = Some(Instant::now() + EXIT_DRAIN);
                },
                () = sleep => {
                    if exited.is_some() {
                        // Git exited; a descendant still holds its pipes. Stop reading them.
                        break;
                    }
                    guard.kill();
                    tree.terminate();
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
        let status = exited.ok_or_else(|| {
            fail(
                GitFailureReason::Spawn,
                "Git exit status is missing".into(),
                None,
            )
        })?;
        if never_ran(is_fenced, status.code()) {
            return Err(fail(
                GitFailureReason::Spawn,
                format!("{command}: {NEVER_RAN}"),
                None,
            ));
        }
        let mut stderr = String::from_utf8_lossy(&err.buf).into_owned();
        stderr.push_str(sign_in_hint_for(is_fenced, &stderr));
        let (stdout, stdout_bytes) = if opts.raw_stdout {
            (String::new(), out.buf)
        } else {
            (String::from_utf8_lossy(&out.buf).into_owned(), Vec::new())
        };
        let output = GitOutput {
            exit_code: status.code(),
            stdout,
            stdout_bytes,
            stderr,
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
        super::repack::note(&self.program, cwd, &repack_args);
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

#[cfg(test)]
mod cancel_push_tests;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod windows_tree_tests;

/// Tests (`test-support`): every git this module starts, by working folder and subcommand, so a
/// test can count the git processes a step spends under its own fixture folder (lane WC A2).
#[cfg(any(test, feature = "test-support"))]
pub mod spawn_log {
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};

    /// One started git: its working folder, operation and subcommand.
    type Spawn = (PathBuf, &'static str, String);
    static SPAWNS: LazyLock<Mutex<Vec<Spawn>>> = LazyLock::new(Default::default);

    pub(super) fn record(operation: &'static str, cwd: &Path, args: &[String]) {
        let sub = args
            .iter()
            .find(|a| !a.starts_with('-'))
            .cloned()
            .unwrap_or_default();
        SPAWNS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((cwd.to_path_buf(), operation, sub));
    }

    /// The subcommands of every git started so far in a folder under `root` (either path form).
    pub fn under(root: &Path) -> Vec<String> {
        under_by(root).into_iter().map(|(_, sub)| sub).collect()
    }

    /// [under] with the operation each git was started for.
    pub fn under_by(root: &Path) -> Vec<(&'static str, String)> {
        let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        SPAWNS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(cwd, _, _)| cwd.starts_with(root) || cwd.starts_with(&real))
            .map(|(_, op, sub)| (*op, sub.clone()))
            .collect()
    }
}
