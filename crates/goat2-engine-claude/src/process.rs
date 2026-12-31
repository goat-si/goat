//! Spawning a child in its own process group at lower CPU priority, and ending the group.
//!
//! Unix: `process_group(0)` creates a group; the host lowers priority after spawn, and
//! `kill(-pgid)` ends the group. Windows controls only the direct child.
//!
//! A `pre_exec` hook forces fork+exec instead of `posix_spawn`; on macOS a fork during a
//! libSystem once-initializer can SIGKILL the child before exec. A bare program with a changed
//! child PATH also forces fork, and on macOS so does a relative program with a cwd, so
//! [resolve_program] hands std an absolute path, searching the child PATH for a bare name.
//!
//! Priority adjustment after spawn is not atomic. On Linux, threads or descendants created before
//! the adjustment can retain the host priority; on macOS priority applies to the whole process.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use goat2_engine_api::spawn_guard::group_rss_bytes as group_rss_bytes_of;
use goat2_engine_api::spawn_guard::{GroupSignal, ProcessTree, spawn_retrying_text_busy};
use goat2_engine_api::vault_fence;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

#[cfg(unix)]
mod lineage;
pub mod orphans;
mod resolve;
#[cfg(unix)]
mod scan;
pub(crate) use resolve::command_parts;
pub use resolve::resolve_program;

/// Environment marker injected into tracked Claude CLI launches (`#49350` parity) so detached
/// background jobs (`nohup ... &`, `setsid`) that leave the CLI process group are still swept
/// when the CLI exits or shuts down.
pub const CLAUDE_CLI_MARKER_ENV: &str = "GOAT2_CLAUDE_CLI_MARKER";

/// How to start a child.
#[derive(Clone)]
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
    /// Optional unique per-CLI launch marker (`#49350` parity) written to [CLAUDE_CLI_MARKER_ENV]
    /// and swept on exit/shutdown to terminate jobs that detached from the CLI's process group.
    pub detached_marker: Option<String>,
    /// The launch's record (#5694): with it, a sweep also finds the commands Claude started through the record's shell
    /// prefix, and removes the record once none is left.
    pub registry: Option<orphans::ProcessRegistry>,
    /// Memory limit placement (PERF-P1-07): agent sessions ask for their own scope, processes of
    /// a session for its scope; everything else stays where the host is (the default).
    pub memory_limit: goat2_engine_api::agent_memory_limit::MemoryLimit,
    /// How it starts while a Vault fence is installed ([crate::fence::kind]).
    pub fence: vault_fence::ProgramFence,
}

impl std::fmt::Debug for Launch {
    /// Names only: variable values (API keys, tokens), argument values and paths are never printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: Vec<_> = self
            .env_set
            .iter()
            .map(|(k, _)| k.to_string_lossy())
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
            .field("detached_marker", &self.detached_marker.is_some())
            .field("registry", &self.registry.is_some())
            .finish_non_exhaustive()
    }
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
            detached_marker: None,
            registry: None,
            fence: Default::default(),
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Tag this launch with a unique marker so detached descendants are swept on exit/shutdown.
    pub fn with_detached_marker(mut self, marker: impl Into<String>) -> Self {
        let value = marker.into();
        self.detached_marker = (!value.is_empty()).then_some(value);
        self
    }

    /// Effective PATH or PATHEXT, respecting removals and Windows key casing.
    fn child_env(&self, key: &str) -> Option<OsString> {
        let matches = |name: &OsString| {
            name.to_str()
                .is_some_and(|name| goat2_engine_api::process::env_name_matches(name, key))
        };
        if let Some((_, value)) = self.env_set.iter().rev().find(|(name, _)| matches(name)) {
            return Some(value.clone());
        }
        let removed = self.env_remove.iter().any(matches)
            || self
                .env_remove_prefixes
                .iter()
                .any(|prefix| goat2_engine_api::process::env_prefix_matches(key, prefix));
        if removed { None } else { std::env::var_os(key) }
    }

    /// The host's own agent identity and runtime wiring must not leak into a Claude child.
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
    pub fn without_unrelated_provider_credentials(mut self, allow_auth_keys: &[&str]) -> Self {
        self.env_remove.extend(
            goat2_engine_api::process::unrelated_provider_auth_env_keys(allow_auth_keys)
                .map(OsString::from),
        );
        self
    }
}

/// How the child ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitSummary {
    pub status: Option<ExitStatus>,
    /// True when the group had to be signalled.
    pub signalled: bool,
}

impl std::fmt::Display for ExitSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.status {
            Some(status) => write!(f, "{status}"),
            None => f.write_str("exit status unknown"),
        }
    }
}

pub use goat2_engine_api::StderrTail;

/// The shortest time a group gets between TERM and KILL on an ordinary stop.
const TERM_MIN: Duration = Duration::from_millis(100);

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
    /// Turns true once the child's stderr closed and its tail is complete.
    stderr_closed: tokio::sync::watch::Receiver<bool>,
    kill_grace: Duration,
    reaped: Option<ExitStatus>,
    group_gone: bool,
    /// This launch's marker and record, swept when the CLI ends.
    #[cfg(unix)]
    launch_record: Option<orphans::LaunchRecord>,
}

impl ChildProcess {
    /// Start the child with piped stdio in a new process group, `nice` lower than the host.
    pub async fn start(launch: &Launch) -> io::Result<Self> {
        Self::spawn_prepared(Self::prepare(launch).await?, launch)
    }

    /// The first half of [Self::start]. It may wait for the host while a Vault fence is installed.
    pub(crate) async fn prepare(launch: &Launch) -> io::Result<Command> {
        vault_fence::open_program(&launch.fence, Self::command(launch)?).await
    }

    /// [Self::start] for a caller that cannot wait. Refused while a Vault fence is installed.
    pub fn spawn(launch: &Launch) -> io::Result<Self> {
        vault_fence::refuse_unasked()?;
        Self::spawn_prepared(Self::command(launch)?, launch)
    }

    fn command(launch: &Launch) -> io::Result<Command> {
        goat2_engine_api::process::check_working_folder(launch.cwd.as_deref())?;
        let (program, prefix) = command_parts(
            &launch.program,
            launch.child_env("PATH").as_deref(),
            launch.child_env("PATHEXT").as_deref(),
            launch.cwd.as_deref(),
        )?;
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
        command.args(prefix).args(&args);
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
        let marker = launch.detached_marker.as_deref().filter(|m| !m.is_empty());
        if let Some(marker) = marker {
            command.env(CLAUDE_CLI_MARKER_ENV, marker);
        }
        goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
        Ok(command)
    }

    /// The second half of [Self::start]. Nothing waits here.
    pub(crate) fn spawn_prepared(mut command: Command, launch: &Launch) -> io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        let marker = launch.detached_marker.as_deref().filter(|m| !m.is_empty());
        #[cfg(unix)]
        let launch_record = marker.map(|marker| orphans::LaunchRecord {
            marker: marker.to_owned(),
            registry: launch.registry.clone(),
            scope: Default::default(),
        });
        #[cfg(unix)]
        command.process_group(0);
        let (mut child, tree) = ProcessTree::spawn(&mut command, spawn_retrying_text_busy)?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("child exited before its pid was read"))?;
        #[cfg(unix)]
        let _ = goat2_engine_api::process::lower_spawned_priority(pid, launch.nice);
        // PERF-P1-07: an agent session moves into its own memory-limited scope (Linux; nothing
        // happens elsewhere or for a child that does not opt in). Placing runs in the background
        // and never delays or fails the start.
        let memory_placement =
            goat2_engine_api::agent_memory_limit::place(pid, &launch.memory_limit);
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr_tail = Arc::new(Mutex::new(StderrTail::default()));
        let (closed_tx, stderr_closed) = tokio::sync::watch::channel(false);
        if let Some(mut stderr) = child.stderr.take() {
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
                let _ = closed_tx.send(true);
            });
        } else {
            let _ = closed_tx.send(true);
        }
        Ok(Self {
            pid,
            memory_placement,
            child,
            tree,
            stdin,
            stdout,
            stderr_tail,
            stderr_closed,
            kill_grace: launch.kill_grace,
            reaped: None,
            group_gone: false,
            #[cfg(unix)]
            launch_record,
        })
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

    /// A handle to the stderr tail that outlives a borrow of the child.
    pub fn stderr_handle(&self) -> Arc<Mutex<StderrTail>> {
        Arc::clone(&self.stderr_tail)
    }

    /// Turns true once stderr closed (the tail then holds everything the child wrote).
    pub fn stderr_closed(&self) -> tokio::sync::watch::Receiver<bool> {
        self.stderr_closed.clone()
    }

    /// Wait for the direct child to exit and record its status.
    pub async fn wait(&mut self) -> Option<ExitStatus> {
        if let Some(status) = self.reaped {
            if !self.group_alive() {
                self.group_gone = true;
            }
            return Some(status);
        }
        let status = self.child.wait().await.ok()?;
        self.reaped = Some(status);
        // With the leader reaped, an empty group stays empty and its pgid is free for reuse:
        // never signal this pgid again (including in terminate_group/shutdown/Drop).
        if !self.group_alive() {
            self.group_gone = true;
        }
        Some(status)
    }

    /// Planned reclaim of an idle engine (#8154): from here, however this child ends, only it and its descendants go.
    /// What the agent started and left running stays. Call it before the CLI can see its input close: a CLI that is
    /// gone has no descendants to tell apart. One that already exited on its own is cleaned up after as such.
    pub(crate) fn begin_idle_reclaim(&mut self) {
        #[cfg(unix)]
        {
            if self.reaped.is_none()
                && let Ok(Some(status)) = self.child.try_wait()
            {
                self.reaped = Some(status);
                self.group_gone = !self.group_alive();
            }
            if self.reaped.is_none()
                && let Some(record) = self.launch_record.as_mut()
            {
                record.begin_reclaim(self.pid);
            }
        }
    }

    /// Ordinary stop: close stdin, then always signal the group (the leader exiting does not
    /// prove its descendants did), TERM then KILL. One `kill_grace` deadline covers the whole
    /// stop, as v1 forces a kill 5 s after asking the process to stop; TERM always gets at least
    /// `TERM_MIN` before KILL.
    pub async fn shutdown(&mut self) -> ExitSummary {
        let deadline = tokio::time::Instant::now() + self.kill_grace;
        self.stdin.take();
        if self.reaped.is_none()
            && let Ok(Ok(status)) = tokio::time::timeout_at(deadline, self.child.wait()).await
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

    /// Kill the whole group now (host memory policy, Drop). Non-blocking: detached-job marker
    /// sweeping is offloaded off the caller's thread so async/tokio workers are never stalled.
    pub fn kill_group(&mut self) {
        self.stdin.take();
        self.signal_group(GroupSignal::Kill);
        self.tree.kill(&mut self.child);
        #[cfg(unix)]
        if let Some(record) = self.launch_record.take() {
            record.kill_in_background();
        }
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
            !self.group_gone && goat2_engine_api::spawn_guard::group_exists(self.pid)
        }
        #[cfg(not(unix))]
        {
            self.tree.alive().unwrap_or(self.reaped.is_none())
        }
    }

    async fn end_group(&mut self, deadline: tokio::time::Instant) -> ExitSummary {
        let mut signalled = false;
        if self.group_alive() {
            signalled = true;
            self.signal_group(GroupSignal::Term);
            while self.group_alive() && tokio::time::Instant::now() < deadline {
                if self.reaped.is_none()
                    && let Ok(Some(status)) = self.child.try_wait()
                {
                    self.reaped = Some(status);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if self.group_alive() {
                self.signal_group(GroupSignal::Kill);
            }
        }
        if self.reaped.is_none() {
            self.tree.kill(&mut self.child);
            if let Ok(Ok(status)) =
                tokio::time::timeout(Duration::from_secs(1), self.child.wait()).await
            {
                self.reaped = Some(status);
            }
        }
        // KILLed members can linger for a moment before the system reaps them; callers (and the
        // host's leftover-group check) rely on the group being gone once this returns.
        let gone_by = tokio::time::Instant::now() + Duration::from_secs(1);
        while signalled && self.group_alive() && tokio::time::Instant::now() < gone_by {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // With the leader reaped, an empty group stays empty and its pgid is free for the system
        // to hand to a new group (another session's agent): never signal it again, Drop included.
        // While the leader is unreaped (a zombie) its pid cannot be reused, so no mark is needed.
        if self.reaped.is_some() && !self.group_alive() {
            self.group_gone = true;
        }
        // `#49350` parity: sweep any detached background jobs (`nohup`/`setsid`) and the commands Claude started
        // in groups of their own (#5694) while they still carry this launch's unique marker; after
        // [Self::begin_idle_reclaim] only those that belong to the engine's tree.
        #[cfg(unix)]
        if let Some(record) = self.launch_record.take()
            && record.sweep().await
        {
            signalled = true;
        }
        ExitSummary {
            status: self.reaped,
            signalled,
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
        #[cfg(unix)]
        if let Some(record) = self.launch_record.take() {
            record.kill_in_background();
        }
    }
}

#[cfg(all(test, unix))]
mod spawn_safety_tests;
