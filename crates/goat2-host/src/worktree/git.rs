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
    /// Stop after this long in total. With neither this nor `stall` (and not `unbounded`) the
    /// limit is [`QUICK_TIMEOUT`].
    pub timeout: Option<Duration>,
    /// No time limit at all (v1 `timeoutMs: null`, as for submodule updates).
    pub unbounded: bool,
    pub on_line: Option<LineSink<'a>>,
    pub stdin: Option<String>,
    /// Failure text when git exits non-zero, before the end of its stderr.
    pub fallback_detail: Option<&'static str>,
    /// Overrides [`STDOUT_CAP`] (tests).
    pub max_stdout: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct GitOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// Stdout went past its cap; `stdout` holds only its beginning.
    pub stdout_truncated: bool,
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
    /// Not enough free disk space for a new worktree.
    DiskSpace,
    /// A branch a new worktree should create already exists and cannot be reused.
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

/// Kills a process group when dropped while armed, so a cancelled run leaves no git or hook
/// behind.
pub(crate) struct GroupGuard(Option<u32>);

impl GroupGuard {
    pub(crate) fn new(pid: Option<u32>) -> Self {
        Self(pid)
    }
    pub(crate) fn kill(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.0 {
            // SAFETY: signals the process group the child was started in (process_group(0)).
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
    pub(crate) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

impl Git {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    /// Runs git and returns its output. Non-zero exit is an error unless
    /// `allow_non_zero_exit`; a stall, timeout or cancellation kills git's whole process group.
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
        let mut err = Stream::new(STDERR_CAP, true);
        let mut exited = None;
        let mut pipes_open = true;
        let mut drain_until: Option<Instant> = None;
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
                    Some((is_err, chunk)) => {
                        last = Instant::now();
                        if is_err { err.push(&chunk, opts.on_line) } else { out.push(&chunk, opts.on_line) }
                    }
                    None => pipes_open = false,
                },
                status = child.wait(), if exited.is_none() => {
                    let status = status.map_err(|e| {
                        fail(GitFailureReason::Spawn, format!("Git did not exit: {e}"), None)
                    })?;
                    exited = Some(status);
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
        guard.disarm();
        for p in pumps {
            p.abort();
        }
        out.finish(opts.on_line);
        err.finish(opts.on_line);
        let status = exited.expect("loop ends after exit");
        let output = GitOutput {
            exit_code: status.code(),
            stdout: String::from_utf8_lossy(&out.buf).into_owned(),
            stderr: String::from_utf8_lossy(&err.buf).into_owned(),
            stdout_truncated: out.truncated,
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
    Ok(())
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

/// One output stream: the kept bytes (head for stdout, tail for stderr) and the line splitter.
pub(crate) struct LineSplitter {
    partial: Vec<u8>,
    overflow: bool,
    cap: usize,
    /// The end of the dropped part of an overlong line, to find a PEM opening that the cut hid.
    dropped_tail: Vec<u8>,
    dropped_key_opening: bool,
    /// The end of the dropped part, lowercased, to find a credential header name in it.
    dropped_words: Vec<u8>,
    dropped_credential: bool,
    after_cr: bool,
}

/// What a dropped part must not hide: the start of a PEM block.
const KEY_OPENING: &[u8] = b"-----BEGIN";
/// Nor a credential header or authorization assignment (redact.rs `CREDENTIAL_HEADER`,
/// `DANGLING_AUTHORIZATION`): its folded or pending value is on a later line.
const CREDENTIAL_WORDS: [&[u8]; 2] = [b"authorization", b"cookie"];
const LONGEST_WORD: usize = 13;
/// Appended to a cut line whose dropped part opened a PEM block. No END marker carries this
/// label, so the log hides everything after it (fail closed).
pub(crate) const DROPPED_KEY_MARKER: &str = " -----BEGIN DROPPED PRIVATE KEY-----";

impl LineSplitter {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            partial: Vec::new(),
            overflow: false,
            cap,
            dropped_tail: Vec::new(),
            dropped_key_opening: false,
            dropped_words: Vec::new(),
            dropped_credential: false,
            after_cr: false,
        }
    }
    pub(crate) fn push(&mut self, chunk: &[u8], sink: &mut dyn FnMut(&str)) {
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
                if !self.dropped_credential {
                    if self.dropped_words.is_empty() {
                        // The kept part's end may hold the start of the word.
                        let keep = self.partial.len().saturating_sub(LONGEST_WORD - 1);
                        self.dropped_words
                            .extend(self.partial[keep..].iter().map(u8::to_ascii_lowercase));
                    }
                    self.dropped_words.push(b.to_ascii_lowercase());
                    if CREDENTIAL_WORDS
                        .iter()
                        .any(|w| self.dropped_words.ends_with(w))
                    {
                        self.dropped_credential = true;
                    } else if self.dropped_words.len() > 2 * LONGEST_WORD {
                        let cut = self.dropped_words.len() - (LONGEST_WORD - 1);
                        self.dropped_words.drain(..cut);
                    }
                }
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
    pub(crate) fn emit(&mut self, sink: &mut dyn FnMut(&str)) {
        if self.partial.is_empty() {
            self.overflow = false;
            return;
        }
        self.end_line(sink);
    }
    fn end_line(&mut self, sink: &mut dyn FnMut(&str)) {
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
            // Fail closed, too, when the dropped part named a credential header: the redactor
            // then hides the lines that may continue it.
            let credential = if self.dropped_credential {
                super::redact::CUT_LINE_SUFFIX
            } else {
                ""
            };
            sink(&format!("{}…{credential}{marker}", mask_unfinished(&text)));
        } else {
            sink(&text);
        }
        self.partial.clear();
        self.overflow = false;
        self.dropped_tail.clear();
        self.dropped_key_opening = false;
        self.dropped_words.clear();
        self.dropped_credential = false;
    }
}

struct Stream {
    buf: Vec<u8>,
    cap: usize,
    /// Stderr: keeps its tail, redacted as it streams.
    keep_tail: bool,
    truncated: bool,
    lines: LineSplitter,
    /// PEM blocks open across stderr lines, so a key whose opening scrolls out of the kept tail
    /// still has its body masked.
    open_keys: super::redact::LineState,
}

impl Stream {
    fn new(cap: usize, keep_tail: bool) -> Self {
        Self {
            buf: Vec::new(),
            cap,
            keep_tail,
            truncated: false,
            lines: LineSplitter::new(PARTIAL_LINE_CAP),
            open_keys: super::redact::LineState::default(),
        }
    }
    fn push(&mut self, chunk: &[u8], sink: Option<LineSink<'_>>) {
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
            open_keys,
        } = self;
        // Each stream redacts its own lines with its own state before they reach a shared sink,
        // so lines of the other stream in between never break a fold or an open key block.
        lines.push(chunk, &mut |l| {
            let redacted = super::redact::redact_log_line(l, open_keys);
            if *keep_tail {
                keep(buf, *cap, truncated, &redacted);
            }
            if let Some(sink) = sink {
                sink(&redacted);
            }
        });
    }
    fn finish(&mut self, sink: Option<LineSink<'_>>) {
        let Self {
            buf,
            cap,
            keep_tail,
            truncated,
            lines,
            open_keys,
        } = self;
        lines.emit(&mut |l| {
            let redacted = super::redact::redact_log_line(l, open_keys);
            if *keep_tail {
                keep(buf, *cap, truncated, &redacted);
            }
            if let Some(sink) = sink {
                sink(&redacted);
            }
        });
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
pub(crate) fn stderr_summary(stderr: &str) -> Option<String> {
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
