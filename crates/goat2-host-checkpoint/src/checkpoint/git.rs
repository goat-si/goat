//! Running the `git` program for checkpoints (port of GOAT v1 `apps/server/src/vcs/VcsProcess.ts`
//! @ 916b5ccc1b2, the parts checkpoints use).
//!
//! v1 rules kept: repository selectors the host inherited (`GIT_DIR` and friends) are unset so git
//! finds the repository from the working folder (:160-176); `LANGUAGE=C` so failures read in English
//! (:263-266); the server config `safe.bareRepository=explicit`, `maintenance.auto=false`,
//! `gc.auto=0`, `core.hooksPath=/dev/null` (`NUL` on Windows), and `core.fsmonitor=false` goes in
//! through `GIT_CONFIG_COUNT` (:145-157); 30 s default timeout, 1,000,000 byte default output cap
//! with truncate or error behaviour (:65-66, :270-274); at most 8 git processes at once (:67). The
//! process group is killed when its future is dropped or times out.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use goat2_engine_api::spawn_guard::ProcessTree;
use goat2_host_kit::fenced_start::{
    NEVER_RAN, fenced_command, find_for_work, log_refusal, never_ran,
};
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

/// Maximum stderr bytes retained from a git invocation.
const MAX_STDERR_BYTES: usize = 64 * 1024;
/// Maximum time to wait for `stderr` EOF after git has exited (guards against leaked grandchild FDs).
const STDERR_DRAIN_GRACE: Duration = Duration::from_millis(500);

/// Disables repository-local git hooks (`git-config(1)` `core.hooksPath`).
#[cfg(windows)]
const HOOKS_DISABLED: &str = "NUL";
#[cfg(not(windows))]
const HOOKS_DISABLED: &str = "/dev/null";

/// v1 `VcsProcess.ts:145-149` (`SERVER_GIT_CONFIG`), plus hook/fsmonitor hardening so
/// repository-controlled `.git/hooks/` and `core.fsmonitor` cannot execute code as `goat2-host`.
const SERVER_GIT_CONFIG: [(&str, &str); 5] = [
    ("safe.bareRepository", "explicit"),
    ("maintenance.auto", "false"),
    ("gc.auto", "0"),
    ("core.hooksPath", HOOKS_DISABLED),
    ("core.fsmonitor", "false"),
];

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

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
    /// Asks the folder's own git, never a private checkpoint git folder (shadow.rs).
    real_only: bool,
    /// Folders of the data folder that git behind the Vault fence sees besides that private one.
    private_folders: Vec<PathBuf>,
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
            real_only: false,
            private_folders: Vec::new(),
        }
    }

    /// Let git see `folder`, which the Vault fence hides from everything else. Without a fence this changes nothing.
    pub fn private_folder(mut self, folder: impl Into<PathBuf>) -> Self {
        self.private_folders.push(folder.into());
        self
    }

    /// Runs against the folder's own repository even when a private checkpoint git folder is attached to it.
    pub fn real_only(mut self) -> Self {
        self.real_only = true;
        self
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

    /// What a plain start and one behind the Vault fence have in common. `private` is the work folder with a private git folder.
    fn configure(&self, cmd: &mut std::process::Command, private: Option<&(PathBuf, PathBuf)>) {
        cmd.args(&self.args).current_dir(&self.cwd);
        for key in REPOSITORY_SELECTORS {
            cmd.env_remove(key);
        }
        // #5909: a folder that is no repository is checkpointed through its private git folder.
        if let Some((root, git_dir)) = private {
            cmd.env("GIT_DIR", git_dir).env("GIT_WORK_TREE", root);
        }
        // Without optional locks a read never rewrites the person's index just to refresh it. The
        // commands that must write an index (add, reset, restore, read-tree, update-index) still do.
        cmd.env("LANGUAGE", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0");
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
        goat2_engine_api::node_inspector::remove_inspector_node_options(cmd, true);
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
        #[cfg(test)]
        super::git_probe::starting(&self.cwd, &self.args).await;
        let private = if self.real_only {
            None
        } else {
            super::shadow::lookup(&self.cwd)
        };
        let configure = |cmd: &mut std::process::Command| self.configure(cmd, private.as_ref());
        // Filters of a repository run with git, so with a Vault fence git always starts behind it.
        let own: Vec<&Path> = (self.private_folders.iter())
            .chain(private.iter().map(|(_, git_dir)| git_dir))
            .map(PathBuf::as_path)
            .collect();
        let refused = |error: std::io::Error| {
            log_refusal("git", &error);
            GitError::Spawn(error)
        };
        let found = find_for_work(Path::new("git"), &self.cwd, &own)
            .await
            .map_err(refused)?;
        let is_fenced = found.fence.is_some();
        // Only now, because the search can wait for an install.
        let _permit = permits().acquire().await.ok();
        // Windows: git and all it starts share a job, which ends with this call unless git exits
        // by itself (git on PATH there is a wrapper around the real one).
        let (mut child, tree) = match found.fence {
            Some(request) => {
                let fenced = fenced_command(request, &found.path, self.stdin.is_some(), configure);
                let child = fenced.spawn().map_err(refused)?.confirm().await;
                (child.map_err(refused)?, ProcessTree::default())
            }
            None => {
                let mut cmd = std::process::Command::new(&found.path);
                goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
                configure(&mut cmd);
                let mut cmd = Command::from(cmd);
                cmd.stdin(if self.stdin.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
                #[cfg(unix)]
                {
                    // Own process group so timeout/truncation/cancellation reaps helper descendants too.
                    cmd.process_group(0);
                }
                ProcessTree::spawn(&mut cmd, |cmd| cmd.spawn()).map_err(GitError::Spawn)?
            }
        };
        let mut group = goat2_engine_api::GroupGuard::new(child.id());
        let stdin = child.stdin.take();
        let not_piped =
            |stream| GitError::Spawn(std::io::Error::other(format!("git {stream} was not piped")));
        let mut stdout = child.stdout.take().ok_or_else(|| not_piped("stdout"))?;
        let mut stderr = child.stderr.take().ok_or_else(|| not_piped("stderr"))?;
        let input = self.stdin.clone();
        let max_output = self.max_output;
        let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr_buf_writer = Arc::clone(&stderr_buf);
        // stderr drains on its own task so git never blocks on a full stderr pipe. Bounded after
        // child exit and aborted on drop so a leaked grandchild FD never wedges semaphore permits.
        let mut stderr_task = AbortOnDrop(tokio::spawn(async move {
            let mut buf = [0u8; 8 * 1024];
            loop {
                match stderr.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut collected = stderr_buf_writer
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if collected.len() < MAX_STDERR_BYTES {
                            let room = MAX_STDERR_BYTES - collected.len();
                            collected.extend_from_slice(&buf[..n.min(room)]);
                        }
                    }
                }
            }
        }));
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
                group.kill_now();
                tree.close();
                let _ = child.kill().await;
                return Err(GitError::Timeout { command });
            }
        };
        if truncated {
            group.kill_now();
            tree.close();
            let _ = child.kill().await;
            if self.overflow == Overflow::Error {
                return Err(GitError::OutputTooLarge {
                    command,
                    limit: self.max_output,
                });
            }
        }
        let status = match tokio::time::timeout(self.timeout, child.wait()).await {
            Ok(status) => {
                let status = status?;
                group.disarm();
                tree.release();
                status
            }
            Err(_) => {
                group.kill_now();
                tree.close();
                let _ = child.kill().await;
                return Err(GitError::Timeout { command });
            }
        };
        let stderr_grace = STDERR_DRAIN_GRACE.min(self.timeout);
        if tokio::time::timeout(stderr_grace, &mut stderr_task.0)
            .await
            .is_err()
        {
            stderr_task.0.abort();
        }
        let stderr = {
            let mut collected = stderr_buf
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *collected)
        };
        let stderr = String::from_utf8_lossy(&stderr).into_owned();
        if !truncated && never_ran(is_fenced, status.code()) {
            return Err(GitError::Spawn(std::io::Error::other(NEVER_RAN)));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Dropping a call ends the git the wrapper on PATH started, and everything below it.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dropped_call_leaves_no_git_running() {
        let held = goat2_host_testkit::held_git::HeldGit::waiting();
        let call = tokio::spawn(Git::new(held.dir(), held.args()).run());
        let pid = held.started();
        call.abort();
        let _ = call.await;
        assert!(held.ends(pid), "git's process outlived the dropped call");
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_git_leaves_running_goes_on_after_a_normal_exit() {
        let held = goat2_host_testkit::held_git::HeldGit::leaving(false);
        let out = Git::new(held.dir(), held.args()).run().await.unwrap();
        assert_eq!(out.code, 0);
        let pid = held.started();
        assert!(!held.ends(pid), "a normal exit ended what git left running");
    }

    #[test]
    fn server_git_config_contains_hook_and_fsmonitor_hardening() {
        assert!(
            SERVER_GIT_CONFIG.contains(&("core.hooksPath", HOOKS_DISABLED)),
            "SERVER_GIT_CONFIG must disable core.hooksPath"
        );
        assert!(
            SERVER_GIT_CONFIG.contains(&("core.fsmonitor", "false")),
            "SERVER_GIT_CONFIG must disable core.fsmonitor"
        );
    }

    #[cfg(unix)]
    struct PidCleanupGuard(PathBuf);

    #[cfg(unix)]
    impl Drop for PidCleanupGuard {
        fn drop(&mut self) {
            if let Ok(raw) = std::fs::read_to_string(&self.0) {
                let pid = raw.trim();
                if !pid.is_empty() {
                    let _ = std::process::Command::new("kill")
                        .args(["-9", pid])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            }
        }
    }

    #[cfg(unix)]
    fn write_executable_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    fn init_repo(repo: &Path) {
        let run = |args: &[&str]| {
            let out = goat2_host_testkit::git()
                .args([
                    "-c",
                    "user.name=T",
                    "-c",
                    "user.email=t@example.com",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "init.defaultBranch=main",
                ])
                .args(args)
                .current_dir(repo)
                .output()
                .expect("git runs");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-q"]);
        std::fs::write(repo.join("tracked.txt"), "hello\n").unwrap();
        run(&["add", "tracked.txt"]);
        run(&["commit", "-q", "-m", "initial"]);
    }

    /// Wave 8 P0-1: repo-local `.git/hooks/reference-transaction` and `[core] fsmonitor` must
    /// never execute when checkpoint git commands run (`update-ref`, `ls-files --deleted -z`).
    #[cfg(unix)]
    #[tokio::test]
    async fn server_git_config_disables_hooks_and_fsmonitor() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_repo(&repo);

        let hook_marker = dir.path().join("hook-rce.marker");
        let fsmonitor_marker = dir.path().join("fsmonitor-rce.marker");

        // Install a repo-local reference-transaction hook that would fire on `git update-ref`.
        write_executable_script(
            &repo.join(".git/hooks/reference-transaction"),
            &format!(
                "#!/bin/sh\nprintf 'hook-executed\\n' > '{}'\n",
                hook_marker.display()
            ),
        );

        // Install a repo-configured `core.fsmonitor` script that would fire on `git ls-files`.
        let fsmonitor_script = repo.join(".git/evil-fsmonitor.sh");
        write_executable_script(
            &fsmonitor_script,
            &format!(
                "#!/bin/sh\nprintf 'fsmonitor-executed\\n' > '{}'\nprintf '\\0'\n",
                fsmonitor_marker.display()
            ),
        );
        let cfg_status = goat2_host_testkit::git()
            .args([
                "config",
                "core.fsmonitor",
                fsmonitor_script.to_str().unwrap(),
            ])
            .current_dir(&repo)
            .status()
            .expect("git config core.fsmonitor");
        assert!(cfg_status.success());

        let head = Git::new(&repo, ["rev-parse", "HEAD"]).run().await.unwrap();
        let head_sha = head.line();
        assert!(!head_sha.is_empty());

        Git::new(&repo, ["update-ref", "refs/goat/test-rce", &head_sha])
            .run()
            .await
            .unwrap();
        Git::new(&repo, ["ls-files", "--deleted", "-z"])
            .run()
            .await
            .unwrap();

        let hook_fired = hook_marker.exists();
        let fsmonitor_fired = fsmonitor_marker.exists();
        assert!(
            !hook_fired && !fsmonitor_fired,
            "repo-local git code execution occurred (hook_fired={hook_fired}, fsmonitor_fired={fsmonitor_fired})"
        );
    }

    /// Wave 8 P2-5: a leaked grandchild holding stderr open after git exits must not wedge
    /// `stderr_task.await` indefinitely while holding a git semaphore permit.
    #[cfg(unix)]
    #[tokio::test]
    async fn leaked_grandchild_stderr_fd_does_not_hang_after_exit() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let _cleanup = PidCleanupGuard(pid_file.clone());

        let alias = format!(
            "alias.leak=!sh -c 'printf before-leak >&2; sleep 10 >/dev/null 2>&2 & echo $! > \"{}\"; exit 0'",
            pid_file.display()
        );
        let run = Git::new(dir.path(), ["-c", &alias, "leak"])
            .timeout(Duration::from_secs(3))
            .run();

        let out = tokio::time::timeout(Duration::from_secs(2), run)
            .await
            .expect("Git::run must not hang waiting on a grandchild holding stderr open")
            .expect("git alias exited cleanly");

        assert_eq!(out.code, 0);
        assert!(
            out.stderr.contains("before-leak"),
            "expected stderr written before exit to be preserved, got: {:?}",
            out.stderr
        );
    }

    /// Wave 8 P2-5: timing out a git command kills its entire process group so grandchildren do
    /// not survive or keep pipes wedged.
    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_child_process_group_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("timeout-grandchild.pid");
        let _cleanup = PidCleanupGuard(pid_file.clone());

        let alias = format!(
            "alias.hang=!sh -c 'sleep 30 >&2 & echo $! > \"{}\"; wait'",
            pid_file.display()
        );
        let err = Git::new(dir.path(), ["-c", &alias, "hang"])
            .timeout(Duration::from_millis(250))
            .run()
            .await
            .expect_err("hanging command must time out");
        assert!(err.is_timeout(), "expected Timeout error, got {err:?}");

        // Wait briefly for the kernel to tear down the killed process group.
        let pid = std::fs::read_to_string(&pid_file)
            .expect("grandchild pid recorded")
            .trim()
            .to_owned();
        assert!(!pid.is_empty());
        let mut alive = true;
        for _ in 0..20 {
            let status = std::process::Command::new("kill")
                .args(["-0", &pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("kill -0 runs");
            if !status.success() {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            !alive,
            "grandchild process {pid} survived after git command timeout"
        );
    }
}
