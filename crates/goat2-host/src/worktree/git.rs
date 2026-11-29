//! Running `git` for the worktree module.
//!
//! Ported from v1 `apps/server/src/vcs/VcsProcess.ts:100-181` (environment) and the
//! `executeGit` options used by `GitVcsDriverCore.ts` (stall and total timeouts, per-line
//! progress callbacks, allow-non-zero-exit). Output is read as it arrives; a stall timeout counts
//! silence, so a long checkout or fetch that keeps printing progress is never cut off
//! (`gitOperationTimeouts.ts:3-8`).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::mpsc;

/// v1 `WORKTREE_ADD_STALL_TIMEOUT_MS` (`gitOperationTimeouts.ts:5`).
pub const WORKTREE_ADD_STALL: Duration = Duration::from_secs(120);
/// v1 `WORKTREE_BASE_FETCH_STALL_TIMEOUT_MS` (`gitOperationTimeouts.ts:8`).
pub const WORKTREE_BASE_FETCH_STALL: Duration = Duration::from_secs(120);
/// v1 `WORKTREE_REMOVE_TIMEOUT_MS` (`gitOperationTimeouts.ts:10`).
pub const WORKTREE_REMOVE_TIMEOUT: Duration = Duration::from_secs(300);
/// Total limit for short read-only commands (rev-parse, config, for-each-ref).
pub const QUICK_TIMEOUT: Duration = Duration::from_secs(30);

/// Kept output per stream; the tail is what explains a failure.
const OUTPUT_CAP: usize = 1 << 20;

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

/// Receives each output line (stdout and stderr, split on `\n` and `\r`).
pub type LineSink<'a> = &'a (dyn Fn(&str) + Send + Sync);

#[derive(Default)]
pub struct GitOptions<'a> {
    pub env: Vec<(String, String)>,
    pub allow_non_zero_exit: bool,
    /// Stop when neither stream printed anything for this long.
    pub stall: Option<Duration>,
    /// Stop after this long in total. `None` with no stall means [`QUICK_TIMEOUT`].
    pub timeout: Option<Duration>,
    pub on_line: Option<LineSink<'a>>,
    pub stdin: Option<String>,
    /// Failure text when git exits non-zero, before the end of its stderr.
    pub fallback_detail: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct GitOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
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
    /// A branch a new worktree should create already exists.
    BranchAlreadyExists,
    InvalidInput,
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

impl Git {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    /// Runs git and returns its output. Non-zero exit is an error unless
    /// `allow_non_zero_exit`; a stall or timeout kills git's whole process group.
    pub async fn run<S: AsRef<str>>(
        &self,
        operation: &'static str,
        cwd: &Path,
        args: &[S],
        opts: GitOptions<'_>,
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
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn().map_err(|e| {
            fail(
                GitFailureReason::Spawn,
                format!("Failed to spawn Git process: {e}"),
                None,
            )
        })?;
        if let Some(input) = opts.stdin.clone()
            && let Some(mut stdin) = child.stdin.take()
        {
            tokio::spawn(async move {
                let _ = stdin.write_all(input.as_bytes()).await;
            });
        }
        let (tx, mut rx) = mpsc::channel::<(bool, Vec<u8>)>(64);
        if let Some(mut out) = child.stdout.take() {
            let tx = tx.clone();
            tokio::spawn(async move { pump(&mut out, false, tx).await });
        }
        if let Some(mut err) = child.stderr.take() {
            let tx = tx.clone();
            tokio::spawn(async move { pump(&mut err, true, tx).await });
        }
        drop(tx);

        let start = Instant::now();
        let total = match (opts.timeout, opts.stall) {
            (Some(t), _) => Some(t),
            (None, None) => Some(QUICK_TIMEOUT),
            (None, Some(_)) => None,
        };
        let mut last = start;
        let mut streams = [Stream::default(), Stream::default()];
        loop {
            let stall_at = opts.stall.map(|s| last + s);
            let total_at = total.map(|t| start + t);
            let deadline = [stall_at, total_at].into_iter().flatten().min();
            let next = match deadline {
                Some(at) => match tokio::time::timeout_at(at.into(), rx.recv()).await {
                    Ok(next) => next,
                    Err(_) => {
                        kill_group(&mut child);
                        let stalled = match (stall_at, total_at) {
                            (Some(s), Some(t)) => s < t,
                            (Some(_), None) => true,
                            _ => false,
                        };
                        let (reason, detail) = if stalled {
                            (
                                GitFailureReason::Stalled,
                                format!(
                                    "{command} printed nothing for {} s and was stopped.",
                                    opts.stall.unwrap_or_default().as_secs()
                                ),
                            )
                        } else {
                            (
                                GitFailureReason::TimedOut,
                                format!(
                                    "{command} did not finish within {} s and was stopped.",
                                    total.unwrap_or_default().as_secs()
                                ),
                            )
                        };
                        return Err(fail(reason, detail, None));
                    }
                },
                None => rx.recv().await,
            };
            let Some((is_err, chunk)) = next else { break };
            last = Instant::now();
            streams[usize::from(is_err)].push(&chunk, opts.on_line);
        }
        for s in &mut streams {
            s.finish(opts.on_line);
        }
        let status = child.wait().await.map_err(|e| {
            fail(
                GitFailureReason::Spawn,
                format!("Git did not exit: {e}"),
                None,
            )
        })?;
        let [out, err] = streams;
        let output = GitOutput {
            exit_code: status.code(),
            stdout: String::from_utf8_lossy(&out.buf).into_owned(),
            stderr: String::from_utf8_lossy(&err.buf).into_owned(),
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

    /// Trimmed stdout of a command that must succeed, with the quick timeout.
    pub async fn stdout<S: AsRef<str>>(
        &self,
        operation: &'static str,
        cwd: &Path,
        args: &[S],
    ) -> Result<String, GitCommandError> {
        let out = self
            .run(operation, cwd, args, GitOptions::default())
            .await?;
        Ok(out.stdout.trim().to_string())
    }

    /// Trimmed stdout, or empty when git exits non-zero (v1's lenient reads).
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
        Ok(out.ok_stdout().to_string())
    }
}

/// v1 `gitConfigEnv` (`VcsProcess.ts:100-134`): append GOAT's settings after any inherited
/// `GIT_CONFIG_COUNT` entries; an inherited count git would reject leaves the env alone.
pub(crate) fn server_git_config_env(inherited: Option<String>) -> Vec<(String, String)> {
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

async fn pump(
    reader: &mut (impl AsyncReadExt + Unpin),
    is_err: bool,
    tx: mpsc::Sender<(bool, Vec<u8>)>,
) {
    let mut buf = vec![0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if tx.send((is_err, buf[..n].to_vec())).await.is_err() {
                    return;
                }
            }
        }
    }
}

#[derive(Default)]
struct Stream {
    buf: Vec<u8>,
    partial: Vec<u8>,
}

impl Stream {
    fn push(&mut self, chunk: &[u8], sink: Option<LineSink<'_>>) {
        self.buf.extend_from_slice(chunk);
        if self.buf.len() > 2 * OUTPUT_CAP {
            let cut = self.buf.len() - OUTPUT_CAP;
            self.buf.drain(..cut);
        }
        let Some(sink) = sink else { return };
        for &b in chunk {
            if b == b'\n' || b == b'\r' {
                if !self.partial.is_empty() {
                    sink(&String::from_utf8_lossy(&self.partial));
                    self.partial.clear();
                }
            } else if self.partial.len() < 64 * 1024 {
                self.partial.push(b);
            }
        }
    }
    fn finish(&mut self, sink: Option<LineSink<'_>>) {
        if let Some(sink) = sink
            && !self.partial.is_empty()
        {
            sink(&String::from_utf8_lossy(&self.partial));
            self.partial.clear();
        }
    }
}

fn kill_group(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: signals the process group git was started in (process_group(0)).
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    let _ = child.start_kill();
}

/// The last meaningful stderr lines, for a failure message.
pub(crate) fn stderr_summary(stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr
        .split(['\n', '\r'])
        .map(str::trim)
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
