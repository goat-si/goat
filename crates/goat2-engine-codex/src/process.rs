//! Unix children run in a separate process group. Windows controls only the direct child. Avoid
//! pre_exec and use [resolve_program] with the child's PATH so std can use posix_spawn. On macOS,
//! fork during libSystem initialization can kill the child before exec. Lower priority after spawn.
//! Early Linux threads or descendants may retain host priority, whereas macOS updates the whole
//! process.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_engine_api::process::{env_name_matches, env_prefix_matches};
use goat2_engine_api::spawn_guard::{GroupSignal, ProcessTree, spawn_retrying_text_busy};
pub use goat2_engine_api::spawn_guard::{group_exists, group_rss_bytes as group_rss_bytes_of};
use goat2_engine_api::vault_fence::{self, FenceRequest, ProgramFence};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::log_files::NewLogFiles;

#[derive(Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    /// Exact variable names removed from the inherited environment.
    pub env_remove: Vec<OsString>,
    /// Prefixes: inherited variables whose names start with one of these are removed.
    pub env_remove_prefixes: Vec<String>,
    pub env_set: Vec<(OsString, OsString)>,
    /// Added to the host's own priority (higher = lower priority). 10 by default.
    pub nice: i32,
    /// How long `shutdown` and `terminate_group` wait between steps.
    pub kill_grace: Duration,
    /// Agent sessions request their own memory scope. Session children can join it. Other processes
    /// stay in the host scope.
    pub memory_limit: goat2_engine_api::agent_memory_limit::MemoryLimit,
    /// What the start is for, while a Vault fence is installed.
    pub fence: ProgramFence,
    /// The folders Codex keeps its databases and logs in: log files this process makes there are
    /// closed to other accounts.
    pub state_dirs: Vec<PathBuf>,
    /// Redirect child `stderr` directly to `/dev/null` (`Stdio::null`) so failing auth scripts or
    /// helpers never capture secrets into stderr tails or error diagnostics.
    pub stderr_null: bool,
}

impl std::fmt::Debug for Launch {
    /// Names only: variable values (API keys, CODEX_HOME), argument values (a person's launch
    /// arguments) and paths (a private home) are never printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: Vec<_> = self
            .env_set
            .iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        f.debug_struct("Launch")
            .field("program", &"<redacted>")
            .field("args", &format_args!("<{} redacted>", self.args.len()))
            .field("cwd", &self.cwd.as_ref().map(|_| "<redacted>"))
            .field("env_remove", &self.env_remove)
            .field("env_remove_prefixes", &self.env_remove_prefixes)
            .field("env_set", &env)
            .field("nice", &self.nice)
            .field("memory_limit", &self.memory_limit)
            .field("kill_grace", &self.kill_grace)
            .finish()
    }
}

pub(crate) fn path_key(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| env_name_matches(name, "PATH"))
}

impl Launch {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env_remove: Vec::new(),
            env_remove_prefixes: Vec::new(),
            env_set: Vec::new(),
            nice: 10,
            kill_grace: Duration::from_secs(2),
            memory_limit: Default::default(),
            fence: ProgramFence::default(),
            state_dirs: Vec::new(),
            stderr_null: false,
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Identify the searched PATH only for a missing bare program. Preserve later errors, including
    /// ENOENT from a missing interpreter or loader.
    pub fn spawn_error_detail(&self, error: &io::Error) -> String {
        let bare = self.program.components().count() == 1 && !self.program.is_absolute();
        let not_found_on_path = bare
            && error.kind() == io::ErrorKind::NotFound
            && error.raw_os_error().is_some()
            && resolve_program_with(
                &self.program,
                self.child_path().as_deref(),
                self.child_env("PATHEXT").as_deref(),
                self.cwd.as_deref(),
            )
            .is_err_and(|lookup| lookup.kind() == io::ErrorKind::NotFound);
        if !not_found_on_path {
            return error.to_string();
        }
        let searched = if self.env_set.iter().any(|(name, _)| path_key(name)) {
            "the provider's PATH setting"
        } else if self.child_path().is_none() {
            "the default PATH /usr/bin:/bin"
        } else {
            "this GOAT server's PATH"
        };
        format!(
            "not found on {searched}; set the provider's binary path to the program's full path ({error})"
        )
    }

    pub(crate) fn resolved_program(&self) -> io::Result<PathBuf> {
        if let Some(path) = crate::program_fallback::preferred(self) {
            return Ok(path);
        }
        resolve_program_with(
            &self.program,
            self.child_path().as_deref(),
            self.child_env("PATHEXT").as_deref(),
            self.cwd.as_deref(),
        )
    }

    /// The `PATH` the child will see (None: no `PATH`, which `execvp` searches as `/usr/bin:/bin`).
    pub(crate) fn child_path(&self) -> Option<OsString> {
        self.child_env("PATH")
    }

    /// The value of `key` the child will see: `env_set`'s last, else the inherited one unless it is
    /// removed. Names and removed prefixes match whatever their case on Windows, as the child's
    /// environment block does (`Path`, `PathExt`).
    fn child_env(&self, key: &str) -> Option<OsString> {
        let matches = |name: &OsString| {
            name.to_str()
                .is_some_and(|name| env_name_matches(name, key))
        };
        if let Some((_, value)) = self.env_set.iter().rev().find(|(name, _)| matches(name)) {
            return Some(value.clone());
        }
        let removed = self.env_remove.iter().any(matches)
            || self
                .env_remove_prefixes
                .iter()
                .any(|prefix| env_prefix_matches(key, prefix));
        if removed { None } else { std::env::var_os(key) }
    }

    /// The host's own agent identity and runtime wiring must not leak into a Codex child.
    pub fn without_host_identity(mut self) -> Self {
        self.env_remove_prefixes.extend([
            "GOAT_".to_string(),
            "T3CODE_".to_string(),
            "T3_ACP_MCP_".to_string(),
            "GOAT2_GATEWAY_".to_string(),
        ]);
        self.env_remove.extend(
            [
                "CODEX_THREAD_ID",
                "CODEX_SESSION_ID",
                "CODEX_TOOL_CALL_ID",
                "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
                "ELECTRON_RUN_AS_NODE",
            ]
            .into_iter()
            .chain(
                goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS
                    .iter()
                    .copied(),
            )
            .map(OsString::from),
        );
        self
    }

    /// Removes inherited provider authentication variables except `allow_auth_keys` (Part 9 §3.1).
    /// Explicit entries in `env_set` still apply afterwards.
    pub fn without_unrelated_provider_credentials(mut self, allow_auth_keys: &[&str]) -> Self {
        self.env_remove.extend(
            goat2_engine_api::process::unrelated_provider_auth_env_keys(allow_auth_keys)
                .map(OsString::from),
        );
        self
    }
}

/// The program to hand to std: on Unix an absolute path found as `execvp` would in the child
/// ([goat2_engine_api::path_env::resolve_program]), which keeps std on `posix_spawn` (module docs);
/// on Windows a checked native binary with this host's PATHEXT, or an error ([crate::windows_program]).
pub fn resolve_program(
    program: &Path,
    child_path: Option<&OsStr>,
    cwd: Option<&Path>,
) -> io::Result<PathBuf> {
    resolve_program_with(
        program,
        child_path,
        std::env::var_os("PATHEXT").as_deref(),
        cwd,
    )
}

/// [resolve_program] with the child's PATHEXT, which only Windows reads.
fn resolve_program_with(
    program: &Path,
    child_path: Option<&OsStr>,
    pathext: Option<&OsStr>,
    cwd: Option<&Path>,
) -> io::Result<PathBuf> {
    // std appends only .exe to a bare name there and searches host folders.
    if cfg!(windows) {
        return crate::windows_program::resolve_with(program, child_path, pathext, cwd);
    }
    goat2_engine_api::path_env::resolve_program(program, child_path, cwd)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitSummary {
    pub status: Option<ExitStatus>,
    /// True when the group had to be signalled.
    pub signalled: bool,
    /// True when the group did not exit after SIGTERM and was escalated to SIGKILL.
    pub killed: bool,
}

impl std::fmt::Display for ExitSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.status {
            Some(status) => write!(f, "{status}"),
            None => f.write_str("exit status unknown"),
        }
    }
}

#[cfg(test)]
const STDERR_TAIL_BYTES: usize = goat2_engine_api::DEFAULT_STDERR_TAIL_BYTES;
/// The shortest time a group gets between TERM and KILL on an ordinary stop.
const TERM_MIN: Duration = Duration::from_millis(100);
/// Upper bound waiting to reap the child after escalating to SIGKILL.
const SIGKILL_REAP_BOUND: Duration = Duration::from_secs(2);

pub use goat2_engine_api::StderrTail;

/// A running child that owns its process group.
pub struct ChildProcess {
    pid: u32,
    /// Where the child is placed for memory limits; dropping it stops the scope it made.
    memory_placement: goat2_engine_api::agent_memory_limit::Placement,
    child: Child,
    tree: ProcessTree,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr_tail: Arc<Mutex<StderrTail>>,
    /// The stderr reader; awaited (bounded) on stop so the last lines reach the exit reason.
    stderr_reader: Option<tokio::task::JoinHandle<()>>,
    kill_grace: Duration,
    reaped: Option<ExitStatus>,
    group_gone: bool,
    /// What it was started with, when it runs behind the Vault fence.
    fence: Option<FenceRequest>,
    new_logs: NewLogFiles,
    /// Closes log files made while the child runs; ends with it.
    logs_watch: Option<tokio::task::JoinHandle<()>>,
}

impl ChildProcess {
    /// Start the child with piped stdio in a new process group, `nice` lower than the host. While a Vault fence is
    /// installed, it starts as [Launch::fence] and the host say.
    pub async fn start(launch: &Launch) -> io::Result<Self> {
        let command = Self::command(launch)?;
        let new_logs = NewLogFiles::from_now(&launch.state_dirs);
        let started = vault_fence::start_program(&launch.fence, command, |command| {
            #[cfg(unix)]
            command.process_group(0);
            ProcessTree::spawn(command, spawn_retrying_text_busy)
        });
        let started = started.await?;
        Self::adopt(started.child, started.tree, launch, started.fence, new_logs)
    }

    /// [Self::start] for a caller that cannot wait. Refused while a Vault fence is installed, and for a session behind one.
    pub fn spawn(launch: &Launch) -> io::Result<Self> {
        vault_fence::refuse_unasked()?;
        if matches!(launch.fence, ProgramFence::Session(_)) {
            return Err(io::Error::other("a fenced session needs its launcher"));
        }
        let mut command = Self::command(launch)?;
        let new_logs = NewLogFiles::from_now(&launch.state_dirs);
        let (child, tree) = ProcessTree::spawn(&mut command, spawn_retrying_text_busy)?;
        Self::adopt(child, tree, launch, None, new_logs)
    }

    fn command(launch: &Launch) -> io::Result<Command> {
        goat2_engine_api::process::check_working_folder(launch.cwd.as_deref())?;
        let program = launch.resolved_program()?;
        // No Node inspector in a child (goat2_engine_api::node_inspector).
        let (args, _) = goat2_engine_api::node_inspector::strip_inspector_args(
            launch.program.as_os_str(),
            &launch.args,
            &launch.env_set,
            true,
            launch.cwd.as_deref(),
        );
        let mut command = Command::new(&program);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        command
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if launch.stderr_null {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .kill_on_drop(true);
        if let Some(cwd) = &launch.cwd {
            command.current_dir(cwd);
        }
        let scrub_host_secrets = launch
            .env_remove_prefixes
            .iter()
            .any(|prefix| prefix.eq_ignore_ascii_case("GOAT_"));
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            let prefix_match = launch
                .env_remove_prefixes
                .iter()
                .any(|prefix| goat2_engine_api::process::env_prefix_matches(&text, prefix));
            let remove_match = launch.env_remove.iter().any(|removed| {
                removed
                    .to_str()
                    .is_some_and(|key| goat2_engine_api::process::env_name_matches(&text, key))
            });
            let host_secret_match = scrub_host_secrets
                && (goat2_engine_api::process::is_host_secret_env_key(&text)
                    || goat2_engine_api::process::is_mcp_auth_env_key(&text));
            let host_runtime_ci_match = (goat2_engine_api::process::is_host_runtime_env_key(&text)
                || text.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE"))
                && launch.env_remove.iter().any(|removed| {
                    removed
                        .to_str()
                        .is_some_and(|key| key.eq_ignore_ascii_case(&text))
                });
            if prefix_match || remove_match || host_secret_match || host_runtime_ci_match {
                command.env_remove(&name);
            }
        }
        for name in &launch.env_remove {
            command.env_remove(name);
        }
        for (name, value) in &launch.env_set {
            command.env(name, value);
        }
        goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
        #[cfg(unix)]
        command.process_group(0);
        Ok(command)
    }

    fn adopt(
        mut child: Child,
        tree: ProcessTree,
        launch: &Launch,
        fence: Option<FenceRequest>,
        new_logs: NewLogFiles,
    ) -> io::Result<Self> {
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("child exited before its pid was read"))?;
        #[cfg(unix)]
        let _ = goat2_engine_api::process::lower_spawned_priority(pid, launch.nice);
        // Assign opted-in Linux children asynchronously so placement cannot delay or fail startup.
        let memory_placement =
            goat2_engine_api::agent_memory_limit::place(pid, &launch.memory_limit);
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr_tail = Arc::new(Mutex::new(StderrTail::default()));
        let stderr_reader = child.stderr.take().map(|mut stderr| {
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                loop {
                    match stderr.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut tail) = tail.lock() {
                                tail.push(&buffer[..n]);
                            }
                        }
                    }
                }
            })
        });
        Ok(Self {
            pid,
            memory_placement,
            child,
            tree,
            stdin,
            stdout,
            stderr_tail,
            stderr_reader,
            kill_grace: launch.kill_grace,
            reaped: None,
            group_gone: false,
            fence,
            logs_watch: new_logs.watch(),
            new_logs,
        })
    }

    /// Closes the log files the child made until now to other accounts. A slow check while it runs
    /// ([NewLogFiles::watch]) and its end do so again.
    pub(crate) async fn close_new_logs(&self) {
        self.new_logs.close_to_others().await;
    }

    /// What the child was started with, when it runs behind the Vault fence.
    pub(crate) fn fence(&self) -> Option<&FenceRequest> {
        self.fence.as_ref()
    }

    pub(crate) fn still_running(&mut self) -> bool {
        self.reaped.is_none() && matches!(self.child.try_wait(), Ok(None))
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Where this child is placed for memory limits ([Launch::memory_limit]).
    pub fn memory_placement(&self) -> &goat2_engine_api::agent_memory_limit::Placement {
        &self.memory_placement
    }

    /// Take the child's stdin (once).
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    /// Take the child's stdout (once).
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    pub fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|tail| tail.text())
            .unwrap_or_default()
    }

    /// Wait for natural exit and allow a bounded stderr drain. An unreadable status returns `None`.
    /// [Self::terminate_group] or Drop still ends the group.
    pub async fn wait(&mut self) -> Option<ExitStatus> {
        if self.reaped.is_none() {
            self.reaped = self.child.wait().await.ok();
        }
        // With the leader reaped, an empty group stays empty and its pgid is free for reuse:
        // never signal this pgid again (including in terminate_group/shutdown/Drop).
        if self.reaped.is_some() && !self.group_alive() {
            self.group_gone = true;
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = tokio::time::timeout(Duration::from_secs(1), reader).await;
        }
        self.reaped
    }

    /// Signal the group even if its leader exited. Bounds stdin EOF wait so an unresponsive
    /// process still receives SIGTERM and escalates to bounded SIGKILL reaping within `kill_grace`.
    pub async fn shutdown(&mut self) -> ExitSummary {
        let now = tokio::time::Instant::now();
        let deadline = now + self.kill_grace;
        let stdin_grace = (self.kill_grace / 2).max(TERM_MIN).min(self.kill_grace);
        let stdin_until = now + stdin_grace;
        self.stdin.take();
        if self.reaped.is_none()
            && let Ok(Ok(status)) = tokio::time::timeout_at(stdin_until, self.child.wait()).await
        {
            self.reaped = Some(status);
        }
        let term_until = deadline.max(tokio::time::Instant::now() + TERM_MIN);
        self.end_group(term_until).await
    }

    /// Stop-timer path: TERM the group, wait `kill_grace`, KILL; no stdin grace, so it returns
    /// within about one `kill_grace`.
    pub async fn terminate_group(&mut self) -> ExitSummary {
        self.stdin.take();
        let term_until = tokio::time::Instant::now() + self.kill_grace;
        self.end_group(term_until).await
    }

    /// Kill the whole group now (host memory policy, Drop).
    pub fn kill_group(&mut self) {
        self.stdin.take();
        self.signal_group(GroupSignal::Kill);
        self.tree.kill(&mut self.child);
    }

    /// Same as [Self::kill_group].
    pub fn kill_now(&mut self) {
        self.kill_group();
    }

    /// Sum of the resident memory of every live member of the group ([group_rss_bytes_of]).
    pub fn group_rss_bytes(&self) -> io::Result<u64> {
        group_rss_bytes_of(self.pid)
    }

    /// Whether any member of the group is still alive.
    pub fn group_alive(&self) -> bool {
        #[cfg(unix)]
        {
            !self.group_gone && group_exists(self.pid)
        }
        #[cfg(not(unix))]
        {
            self.tree.alive().unwrap_or(self.reaped.is_none())
        }
    }

    async fn end_group(&mut self, deadline: tokio::time::Instant) -> ExitSummary {
        let mut signalled = false;
        let mut killed = false;
        if self.reaped.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.reaped = Some(status);
        }
        if self.group_alive() || self.reaped.is_none() {
            signalled = true;
            self.signal_group(GroupSignal::Term);
            while (self.group_alive() || self.reaped.is_none())
                && tokio::time::Instant::now() < deadline
            {
                if self.reaped.is_none()
                    && let Ok(Some(status)) = self.child.try_wait()
                {
                    self.reaped = Some(status);
                }
                if !self.group_alive() && self.reaped.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if self.group_alive() || self.reaped.is_none() {
                killed = true;
                self.signal_group(GroupSignal::Kill);
                self.tree.kill(&mut self.child);
                let _ = self.child.start_kill();
            }
        }
        if self.reaped.is_none() {
            self.tree.kill(&mut self.child);
            if let Ok(Ok(status)) =
                tokio::time::timeout(SIGKILL_REAP_BOUND, self.child.wait()).await
            {
                self.reaped = Some(status);
            }
        }
        // KILLed members can linger for a moment before the system reaps them; keep polling
        // try_wait() so a zombie leader is reaped immediately rather than holding the pgid open.
        let gone_by = tokio::time::Instant::now() + SIGKILL_REAP_BOUND;
        while signalled && self.group_alive() && tokio::time::Instant::now() < gone_by {
            if self.reaped.is_none()
                && let Ok(Some(status)) = self.child.try_wait()
            {
                self.reaped = Some(status);
            }
            if !self.group_alive() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // With the leader reaped, an empty group stays empty and its pgid is free for the system
        // to hand to a new group (another session's agent): never signal it again, Drop included.
        // While the leader is unreaped (a zombie) its pid cannot be reused, so no mark is needed.
        if self.reaped.is_some() && !self.group_alive() {
            self.group_gone = true;
        }
        // With the group gone its stderr pipe closes; let the reader take the last bytes so the
        // exit reason carries them (bounded: a stray holder of the pipe must not stall a stop).
        if let Some(reader) = self.stderr_reader.take() {
            let _ = tokio::time::timeout(Duration::from_millis(500), reader).await;
        }
        self.close_new_logs().await;
        ExitSummary {
            status: self.reaped,
            signalled,
            killed,
        }
    }

    fn signal_group(&mut self, signal: GroupSignal) {
        if self.group_gone {
            return;
        }
        #[cfg(unix)]
        {
            if !goat2_engine_api::spawn_guard::signal_group(self.pid, signal) {
                // ESRCH: the group is empty; never signal this pgid again (it could be reused).
                self.group_gone = true;
            }
        }
        #[cfg(not(unix))]
        {
            let _ = signal;
            self.tree.kill(&mut self.child);
        }
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.signal_group(GroupSignal::Kill);
        self.group_gone = true;
        if let Some(watch) = &self.logs_watch {
            watch.abort();
        }
    }
}

#[cfg(all(test, unix))]
#[path = "process_spawn_safety_tests.rs"]
mod spawn_safety_tests;

#[cfg(all(test, unix))]
#[path = "process_spawn_error_tests.rs"]
mod spawn_error_detail_tests;

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
