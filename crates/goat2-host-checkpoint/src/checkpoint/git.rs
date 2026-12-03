//! Running the `git` program for checkpoints (port of GOAT v1 `apps/server/src/vcs/VcsProcess.ts`
//! @ 916b5ccc1b2, the parts checkpoints use).
//!
//! v1 rules kept: repository selectors the host inherited (`GIT_DIR` and friends) are unset so git
//! finds the repository from the working folder (:160-176); `LANGUAGE=C` so failures read in English
//! (:263-266); the server config `safe.bareRepository=explicit`, `maintenance.auto=false`,
//! `gc.auto=0` goes in through `GIT_CONFIG_COUNT` (:145-157); 30 s default timeout, 1,000,000 byte
//! default output cap with truncate or error behaviour (:65-66, :270-274); at most 8 git processes
//! at once (:67). The process is killed when its future is dropped or times out.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::Semaphore;

/// v1 `VcsProcess.ts:65`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// v1 `VcsProcess.ts:66`.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 1_000_000;
/// v1 `VcsProcess.ts:67` (`VCS_PROCESS_CONCURRENCY`).
const GIT_CONCURRENCY: usize = 8;

/// v1 `VcsProcess.ts:159-168` (`REPOSITORY_SELECTORS`).
const REPOSITORY_SELECTORS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_QUARANTINE_PATH",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// v1 `VcsProcess.ts:145-149` (`SERVER_GIT_CONFIG`).
const SERVER_GIT_CONFIG: [(&str, &str); 3] = [
    ("safe.bareRepository", "explicit"),
    ("maintenance.auto", "false"),
    ("gc.auto", "0"),
];

fn permits() -> &'static Semaphore {
    static PERMITS: OnceLock<Semaphore> = OnceLock::new();
    PERMITS.get_or_init(|| Semaphore::new(GIT_CONCURRENCY))
}

const FULL_FSYNC_ARG: &str = "core.fsyncMethod=fsync";
const BATCH_FSYNC_ARG: &str = "core.fsyncMethod=batch";
const WRITEOUT_ONLY_FSYNC_ARG: &str = "core.fsyncMethod=writeout-only";

/// v1 canRetryFullFsync: "fsync error on <path>: operation not supported", or a ref write's bare
/// "cannot update ref <ref>: couldn't write '<path>.lock'".
fn can_retry_full_fsync(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        let l = line.trim_end_matches('\r').to_lowercase();
        (l.contains("fsync error on ") && l.ends_with(": operation not supported"))
            || (l.starts_with("cannot update ref ")
                && l.contains(": couldn't write '")
                && l.ends_with(".lock'"))
    })
}

/// Called with each stdout chunk of [Git::scan]; false stops git.
pub type ChunkFn<'a> = dyn FnMut(&[u8]) -> bool + Send + 'a;

/// What to do when stdout passes `max_output` (v1 `outputMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    /// Keep the first `max_output` bytes, stop the process, mark the result truncated.
    Truncate,
    /// Fail the command.
    Error,
}

/// One git call.
#[derive(Debug, Clone)]
pub struct Git {
    cwd: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    stdin: Option<Vec<u8>>,
    max_output: usize,
    overflow: Overflow,
    allow_nonzero: bool,
    timeout: Duration,
}

/// A finished git call.
#[derive(Debug, Clone, Default)]
pub struct GitOutput {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub truncated: bool,
}

impl GitOutput {
    /// stdout as text (git paths are bytes; non-UTF-8 parts are replaced).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// stdout without its final newline.
    pub fn line(&self) -> String {
        let text = self.text();
        text.trim_end_matches(['\n', '\r']).to_owned()
    }

    /// NUL-separated records, empty ones dropped (v1 `splitNullSeparatedGitStdoutPaths`).
    pub fn nul_records(&self) -> Vec<String> {
        self.stdout
            .split(|b| *b == 0)
            .filter(|r| !r.is_empty())
            .map(|r| String::from_utf8_lossy(r).into_owned())
            .collect()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git could not start: {0}")]
    Spawn(std::io::Error),
    #[error("git {command} failed (exit {code}): {detail}")]
    Exit {
        command: String,
        code: i32,
        detail: String,
    },
    #[error("git {command} timed out")]
    Timeout { command: String },
    #[error("git {command} printed more than {limit} bytes")]
    OutputTooLarge { command: String, limit: usize },
    #[error("git i/o: {0}")]
    Io(#[from] std::io::Error),
}

impl GitError {
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout { .. })
    }
}

impl Git {
    pub fn new<I, S>(cwd: impl AsRef<Path>, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        Self {
            cwd: cwd.as_ref().to_path_buf(),
            args: args.into_iter().map(Into::into).collect(),
            env: Vec::new(),
            stdin: None,
            max_output: DEFAULT_MAX_OUTPUT_BYTES,
            overflow: Overflow::Truncate,
            allow_nonzero: false,
            timeout: DEFAULT_TIMEOUT,
        }
    }

    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn envs(mut self, env: &[(OsString, OsString)]) -> Self {
        self.env.extend(env.iter().cloned());
        self
    }

    pub fn stdin(mut self, input: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(input.into());
        self
    }

    pub fn max_output(mut self, bytes: usize, overflow: Overflow) -> Self {
        self.max_output = bytes;
        self.overflow = overflow;
        self
    }

    pub fn allow_nonzero(mut self) -> Self {
        self.allow_nonzero = true;
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn command_name(&self) -> String {
        // The first word that is not a -c option or its value: "diff", "add", ...
        let mut skip = false;
        for arg in &self.args {
            let arg = arg.to_string_lossy();
            if skip {
                skip = false;
                continue;
            }
            if arg == "-c" {
                skip = true;
                continue;
            }
            if arg.starts_with('-') {
                continue;
            }
            return arg.into_owned();
        }
        "git".to_owned()
    }

    pub async fn run(self) -> Result<GitOutput, GitError> {
        self.run_with(None).await
    }

    /// Stream stdout to `on_chunk` instead of keeping it (v1 `onStdoutChunk`); `on_chunk` returns
    /// false to stop git early (the result is then marked truncated).
    pub async fn scan(self, on_chunk: &mut ChunkFn<'_>) -> Result<GitOutput, GitError> {
        self.run_with(Some(on_chunk)).await
    }

    async fn run_with(self, mut on_chunk: Option<&mut ChunkFn<'_>>) -> Result<GitOutput, GitError> {
        let command = self.command_name();
        let _permit = permits().acquire().await.ok();
        let mut cmd = Command::new("git");
        cmd.args(&self.args)
            .current_dir(&self.cwd)
            .stdin(if self.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for key in REPOSITORY_SELECTORS {
            cmd.env_remove(key);
        }
        cmd.env("LANGUAGE", "C").env("GIT_TERMINAL_PROMPT", "0");
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        // GIT_CONFIG_COUNT entries go after any the host inherited (v1 gitConfigEnv).
        let inherited: usize = std::env::var("GIT_CONFIG_COUNT")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0);
        for (i, (key, value)) in SERVER_GIT_CONFIG.iter().enumerate() {
            cmd.env(format!("GIT_CONFIG_KEY_{}", inherited + i), key)
                .env(format!("GIT_CONFIG_VALUE_{}", inherited + i), value);
        }
        cmd.env(
            "GIT_CONFIG_COUNT",
            (inherited + SERVER_GIT_CONFIG.len()).to_string(),
        );
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW: no console window per git call.
            cmd.creation_flags(0x0800_0000);
        }
        goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);
        let mut child = cmd.spawn().map_err(GitError::Spawn)?;
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take().expect("piped stdout");
        let mut stderr = child.stderr.take().expect("piped stderr");
        let input = self.stdin.clone();
        let max_output = self.max_output;
        // stderr drains on its own task: once a truncated stdout read kills git it reaches EOF.
        let stderr_task = tokio::spawn(async move {
            let mut err = Vec::new();
            let _ = (&mut stderr).take(64 * 1024).read_to_end(&mut err).await;
            // Keep draining past the cap so git never blocks on a full stderr pipe.
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            err
        });
        let scanning = on_chunk.is_some();
        let work = async move {
            let feed = async move {
                if let (Some(mut pipe), Some(input)) = (stdin, input) {
                    // A git that exits early closes its stdin: that is not our error.
                    let _ = pipe.write_all(&input).await;
                    let _ = pipe.shutdown().await;
                }
            };
            let read_out = async move {
                let mut out = Vec::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = stdout.read(&mut buf).await?;
                    if n == 0 {
                        return Ok::<_, std::io::Error>((out, false));
                    }
                    if let Some(f) = on_chunk.as_mut() {
                        if !f(&buf[..n]) {
                            return Ok((out, true));
                        }
                        continue;
                    }
                    if out.len() + n > max_output {
                        let room = max_output - out.len();
                        out.extend_from_slice(&buf[..room]);
                        return Ok((out, true));
                    }
                    out.extend_from_slice(&buf[..n]);
                }
            };
            let ((), out) = tokio::join!(feed, read_out);
            out
        };
        let (stdout, truncated) = match tokio::time::timeout(self.timeout, work).await {
            Ok(result) => result?,
            Err(_) => {
                let _ = child.kill().await;
                stderr_task.abort();
                return Err(GitError::Timeout { command });
            }
        };
        if truncated {
            let _ = child.kill().await;
            if self.overflow == Overflow::Error {
                stderr_task.abort();
                return Err(GitError::OutputTooLarge {
                    command,
                    limit: self.max_output,
                });
            }
        }
        let status = match tokio::time::timeout(self.timeout, child.wait()).await {
            Ok(status) => status?,
            Err(_) => {
                let _ = child.kill().await;
                stderr_task.abort();
                return Err(GitError::Timeout { command });
            }
        };
        let stderr = stderr_task.await.unwrap_or_default();
        let stderr = String::from_utf8_lossy(&stderr).into_owned();
        // A truncated read killed git: its exit status says nothing about the command.
        let code = if truncated {
            0
        } else {
            status.code().unwrap_or(-1)
        };
        // v1 VcsProcess.ts:219-228, 336-355: on macOS network mounts can reject F_FULLFSYNC; retry a
        // durable write once with writeout-only (Linux writeout-only only starts writeback: no fallback).
        if cfg!(target_os = "macos")
            && code != 0
            && !scanning
            && can_retry_full_fsync(&stderr)
            && self
                .args
                .iter()
                .any(|a| a == FULL_FSYNC_ARG || a == BATCH_FSYNC_ARG)
        {
            drop(_permit);
            let mut retry = self.clone();
            retry.args = self
                .args
                .iter()
                .map(|a| {
                    if a == FULL_FSYNC_ARG || a == BATCH_FSYNC_ARG {
                        WRITEOUT_ONLY_FSYNC_ARG.into()
                    } else {
                        a.clone()
                    }
                })
                .collect();
            return Box::pin(retry.run_with(None)).await;
        }
        if code != 0 && !self.allow_nonzero {
            return Err(GitError::Exit {
                command,
                code,
                detail: stderr.trim().to_owned(),
            });
        }
        Ok(GitOutput {
            code,
            stdout,
            stderr,
            truncated,
        })
    }
}
