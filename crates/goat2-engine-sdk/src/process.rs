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
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_engine_api::path_env::resolve_program;
use goat2_engine_api::spawn_guard::{GroupSignal, ProcessTree, spawn_retrying_text_busy};
pub use goat2_engine_api::spawn_guard::{
    group_exists, group_rss_bytes as group_rss_bytes_of, process_exists,
};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

#[cfg(windows)]
use goat2_engine_api::windows_shim;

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
    /// Memory limit placement (PERF-P1-07): agent sessions ask for their own scope, processes of
    /// a session for its scope; everything else stays where the host is (the default).
    pub memory_limit: goat2_engine_api::agent_memory_limit::MemoryLimit,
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
            .finish()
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
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// The `PATH` the child will see: `env_set`'s, else the inherited one unless it is removed
    /// (None: no `PATH`, which `execvp` searches as `/usr/bin:/bin`).
    fn child_path(&self) -> Option<OsString> {
        self.child_var("PATH")
    }

    /// Keep the shim path, not just its interpreter. Each spawn resolves it again
    /// with this same child environment and supplies the npm script as argv[1].
    pub fn cli_candidates(&self) -> impl Iterator<Item = PathBuf> + use<> {
        goat2_engine_api::cli::candidates_with_pathext(
            &self.program,
            self.child_path().as_deref(),
            self.child_var("PATHEXT").as_deref(),
        )
    }

    /// The value of `name` the child will see (see [Self::child_var_with]).
    fn child_var(&self, name: &str) -> Option<OsString> {
        self.child_var_with(name, cfg!(windows), |name| std::env::var_os(name))
    }

    /// The value of `name` the child will see: `env_set`'s last, else the inherited one
    /// unless it is removed. On Windows names match whatever their case, as the child's environment
    /// block does (fuck-powershell `env-path-vs-PATH-casing`): a provider setting `Path`, or
    /// removing `Path`, decides the `PATH` std hands the child, so the program is looked up there.
    fn child_var_with(
        &self,
        name: &str,
        windows: bool,
        inherited: impl Fn(&str) -> Option<OsString>,
    ) -> Option<OsString> {
        let same = |other: &std::ffi::OsStr| {
            if windows {
                other.to_str().is_some_and(|o| o.eq_ignore_ascii_case(name))
            } else {
                other == name
            }
        };
        if let Some((_, value)) = self.env_set.iter().rev().find(|(set, _)| same(set)) {
            return Some(value.clone());
        }
        let removed = self.env_remove.iter().any(|removed| same(removed))
            || self.env_remove_prefixes.iter().any(|prefix| {
                if windows {
                    name.get(..prefix.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
                } else {
                    name.starts_with(prefix.as_str())
                }
            });
        if removed { None } else { inherited(name) }
    }

    /// The program std is handed and the arguments that go before `args`. On Windows a bare name or
    /// a full shim path that is an npm cmd-shim runs what the shim runs (its native `.exe`, or
    /// `node.exe` with its script), never through `cmd.exe` ([windows_shim]), and a bare name with
    /// PATH has nothing at all for runs its official per-user install when there is one (OmO's
    /// `%USERPROFILE%\.local\bin\omo.exe`, goat2_engine_api::windows_installs); everything else
    /// is [resolve_program]'s.
    fn program_and_lead_args(&self) -> io::Result<(PathBuf, Vec<OsString>)> {
        let child_path = self.child_path();
        #[cfg(windows)]
        if let Some(found) = windows_shim::resolve_on_host(
            &self.program,
            child_path.as_deref(),
            self.child_var("PATHEXT").as_deref(),
        ) {
            return Ok(found.into_parts());
        }
        #[cfg(windows)]
        {
            // A selected npm shim can be replaced between discovery and spawn.
            // Never let std hand an unrecognized batch file to cmd.exe.
            if self
                .program
                .extension()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the command is not a supported npm shim",
                ));
            }
            // std searches the host's PATH when the child has none.
            let search = child_path.clone().or_else(|| std::env::var_os("PATH"));
            let std_folders = goat2_engine_api::windows_installs::host_std_folders();
            if let Some(installed) = goat2_engine_api::windows_installs::launch_fallback(
                &self.program,
                search.as_deref().and_then(std::ffi::OsStr::to_str),
                self.child_var("PATHEXT")
                    .as_deref()
                    .and_then(std::ffi::OsStr::to_str),
                &std_folders,
                &|name| {
                    self.child_var(name)
                        .and_then(|value| value.into_string().ok())
                },
                &|candidate| candidate.is_file(),
            ) {
                return Ok((installed, Vec::new()));
            }
        }
        let program = resolve_program(&self.program, child_path.as_deref(), self.cwd.as_deref())?;
        Ok((program, Vec::new()))
    }

    /// Direct CLI only. A command shim that supplies a script to an interpreter has two
    /// independently replaceable files, so its version cannot be cached by executable alone.
    pub fn direct_executable(&self) -> Option<PathBuf> {
        let (program, lead) = self.program_and_lead_args().ok()?;
        lead.is_empty().then_some(program)
    }

    /// The host's own agent identity and runtime wiring must not leak into an SDK child.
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

#[path = "startup_output.rs"]
mod startup_output;
pub(crate) use startup_output::StartupOutput;

#[cfg(test)]
const STDERR_TAIL_BYTES: usize = goat2_engine_api::DEFAULT_STDERR_TAIL_BYTES;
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
    /// The stderr reader; awaited (bounded) on stop so the last lines reach the exit reason.
    stderr_reader: Option<tokio::task::JoinHandle<()>>,
    kill_grace: Duration,
    reaped: Option<ExitStatus>,
    group_gone: bool,
}

impl ChildProcess {
    /// Start the child with piped stdio in a new process group, `nice` lower than the host.
    pub fn spawn(launch: &Launch) -> io::Result<Self> {
        goat2_engine_api::vault_fence::refuse_unasked()?;
        goat2_engine_api::process::check_working_folder(launch.cwd.as_deref())?;
        let (program, lead_args) = launch.program_and_lead_args()?;
        // No Node inspector in a child (goat2_engine_api::node_inspector). A followed npm shim's
        // script goes first, so the caller's arguments stay arguments of the script.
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
            .args(&lead_args)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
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

    /// Wait for the group leader to exit; its group may still hold members, which
    /// [Self::shutdown] or Drop end. Marks `group_gone` once the leader is reaped and the group is
    /// empty so Drop cannot signal a recycled pgid.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = match self.reaped {
            Some(status) => status,
            None => {
                let status = self.child.wait().await?;
                self.reaped = Some(status);
                status
            }
        };
        if !self.group_alive() {
            self.group_gone = true;
        }
        Ok(status)
    }

    pub fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|tail| tail.text())
            .unwrap_or_default()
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
            if !self.group_alive() {
                self.group_gone = true;
            }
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
        // With the group gone its stderr pipe closes; let the reader take the last bytes so the
        // exit reason carries them (bounded: a stray holder of the pipe must not stall a stop).
        if let Some(reader) = self.stderr_reader.take() {
            let _ = tokio::time::timeout(Duration::from_millis(500), reader).await;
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
    }
}

#[cfg(test)]
mod stderr_tail_tests {
    use super::{STDERR_TAIL_BYTES, StderrTail};

    /// API-key final review: once the kept stderr is cut at its front, its partial first line
    /// (which could hold the tail of a key) is left out.
    #[test]
    fn a_cut_stderr_tail_starts_at_a_whole_line() {
        let mut tail = StderrTail::default();
        tail.push(b"one\ntwo\n");
        assert_eq!(tail.text(), "one\ntwo\n");
        let mut tail = StderrTail::default();
        tail.push(b"sk-proj-SECRETPREFIX");
        tail.push(&vec![b'x'; STDERR_TAIL_BYTES - 10]);
        tail.push(b"\nlast line\n");
        assert_eq!(tail.text(), "last line\n");
    }
}

#[cfg(test)]
mod child_env_tests {
    use std::ffi::OsString;

    use super::Launch;

    #[cfg(windows)]
    #[test]
    fn cli_path_revalidates_the_node_script_at_spawn() {
        let dir = std::env::temp_dir().join(format!("sdk-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let node = dir.join("node.exe");
        let script = dir.join("cli.js");
        let shim = dir.join("sdk-cli.cmd");
        std::fs::write(&node, []).unwrap();
        std::fs::write(&script, []).unwrap();
        std::fs::write(
            &shim,
            r#"SET "_prog=node"
"%_prog%" "%dp0%\cli.js" %*
"#,
        )
        .unwrap();
        let mut launch = Launch::new("sdk-cli");
        launch.env_set.extend([
            ("Path".into(), dir.clone().into_os_string()),
            ("Pathext".into(), ".CMD".into()),
        ]);
        launch.program = launch.cli_candidates().next().unwrap();
        let resolved = launch.program_and_lead_args().unwrap();
        std::fs::write(&shim, "rem no longer an npm shim").unwrap();
        let replaced = launch.program_and_lead_args();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(resolved, (node, vec![script.into_os_string()]));
        assert_eq!(
            replaced.unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    fn inherited(name: &str) -> Option<OsString> {
        (name == "PATH").then(|| OsString::from(r"C:\inherited"))
    }

    /// fuck-powershell env-path-vs-PATH-casing: on Windows a `Path` set or removed for the child is
    /// the child's `PATH` (one environment name, whatever its case), so the program is looked up
    /// where the child will run it. Elsewhere names keep their case.
    #[test]
    fn windows_matches_path_whatever_its_case() {
        let mut set = Launch::new("pi");
        set.env_set.push(("Path".into(), r"C:\provider".into()));
        assert_eq!(
            set.child_var_with("PATH", true, inherited),
            Some(r"C:\provider".into())
        );
        assert_eq!(
            set.child_var_with("PATH", false, inherited),
            Some(r"C:\inherited".into())
        );

        let mut removed = Launch::new("pi");
        removed.env_remove.push("path".into());
        assert_eq!(removed.child_var_with("PATH", true, inherited), None);
        assert_eq!(
            removed.child_var_with("PATH", false, inherited),
            Some(r"C:\inherited".into())
        );

        // A prefix removes it whatever its case too.
        let mut prefixed = Launch::new("pi");
        prefixed.env_remove_prefixes.push("pat".into());
        assert_eq!(prefixed.child_var_with("PATH", true, inherited), None);
        assert_eq!(
            prefixed.child_var_with("PATH", false, inherited),
            Some(r"C:\inherited".into())
        );

        // The last setting wins, as in the child's environment block.
        let mut both = Launch::new("pi");
        both.env_set.push(("PATH".into(), r"C:\first".into()));
        both.env_set.push(("path".into(), r"C:\last".into()));
        assert_eq!(
            both.child_var_with("PATH", true, inherited),
            Some(r"C:\last".into())
        );
    }
}

#[cfg(all(test, unix))]
#[path = "process_spawn_safety_tests.rs"]
mod spawn_safety_tests;

#[cfg(all(test, unix))]
#[path = "cli_path_fixture.rs"]
pub(crate) mod cli_path_fixture;
