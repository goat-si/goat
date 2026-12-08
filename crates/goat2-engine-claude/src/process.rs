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

use goat2_engine_api::spawn_guard::ProcessTree;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// Environment marker injected into tracked Claude CLI launches (`#49350` parity) so detached
/// background jobs (`nohup ... &`, `setsid`) that leave the CLI process group are still swept
/// when the CLI exits or shuts down.
pub const CLAUDE_CLI_MARKER_ENV: &str = "GOAT2_CLAUDE_CLI_MARKER";

/// How to start a child.
#[derive(Debug, Clone)]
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
    /// Memory limit placement (PERF-P1-07): agent sessions ask for their own scope, processes of
    /// a session for its scope; everything else stays where the host is (the default).
    pub memory_limit: goat2_engine_api::agent_memory_limit::MemoryLimit,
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

    /// The `PATH` the child will see: `env_set`'s, else the inherited one unless it is removed
    /// (None: no `PATH`, which `execvp` searches as `/usr/bin:/bin`).
    fn child_path(&self) -> Option<OsString> {
        if let Some((_, value)) = self.env_set.iter().rev().find(|(name, _)| name == "PATH") {
            return Some(value.clone());
        }
        let removed = self.env_remove.iter().any(|name| name == "PATH")
            || self
                .env_remove_prefixes
                .iter()
                .any(|prefix| "PATH".starts_with(prefix.as_str()));
        if removed {
            None
        } else {
            std::env::var_os("PATH")
        }
    }

    /// The host's own agent identity and runtime wiring must not leak into a Claude child.
    pub fn without_host_identity(mut self) -> Self {
        self.env_remove_prefixes
            .extend(["GOAT_".to_string(), "T3CODE_".to_string()]);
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
}

/// The program to hand to std, always absolute on Unix: a name with a path separator joined to the
/// child's working directory, a bare name resolved the way `execvp` would in the child, against
/// `child_path` (None = `/usr/bin:/bin`) with relative entries joined to the child's working
/// directory. Keeps std on `posix_spawn`, which forks never (module docs): on macOS std declines
/// `posix_spawn` for a relative program when a cwd is set (Rust 1.95 `sys/process/unix/unix.rs`),
/// and joining a relative cwd here as well as in the child's chdir would apply it twice. A name found
/// nowhere is the ENOENT error std's own spawn returns, without spawning anything.
pub fn resolve_program(
    program: &Path,
    child_path: Option<&std::ffi::OsStr>,
    cwd: Option<&Path>,
) -> io::Result<PathBuf> {
    let text = program.as_os_str();
    // Windows: an npm install leaves only shims and the native installer stays off PATH, so a
    // bare `claude` is found the way crate::windows_program describes; anything else as before.
    if cfg!(windows)
        && text == "claude"
        && let Some(found) = crate::windows_program::resolve_on_host(child_path)
    {
        return Ok(found);
    }
    if !cfg!(unix) || program.is_absolute() || text.is_empty() {
        return Ok(program.to_path_buf());
    }
    // The directory the child runs in, absolute: a relative cwd is taken from the host's.
    let child_cwd = || -> io::Result<PathBuf> {
        match cwd {
            Some(dir) if dir.is_absolute() => Ok(dir.to_path_buf()),
            Some(dir) => Ok(std::env::current_dir()?.join(dir)),
            None => std::env::current_dir(),
        }
    };
    if text.to_string_lossy().contains('/') {
        return Ok(child_cwd()?.join(program));
    }
    let default = std::ffi::OsString::from("/usr/bin:/bin");
    let search = child_path.unwrap_or(&default);
    // execvp: an entry that exists but cannot be executed is skipped and remembered, so the
    // search ends in EACCES rather than ENOENT (final review 9 finding 1).
    let mut denied = false;
    for entry in goat2_engine_api::path_env::split_paths(search) {
        // An empty entry is the current directory, as in execvp.
        let dir = if entry.as_os_str().is_empty() {
            child_cwd()?
        } else if entry.is_relative() {
            child_cwd()?.join(entry)
        } else {
            entry
        };
        let candidate = dir.join(program);
        match executable(&candidate) {
            Candidate::Runs => return Ok(candidate),
            Candidate::Denied => denied = true,
            Candidate::Missing => {}
        }
    }
    Err(io::Error::from_raw_os_error(spawn_errno(denied)))
}

/// ENOENT, or EACCES when a candidate existed but could not be executed.
fn spawn_errno(denied: bool) -> i32 {
    #[cfg(unix)]
    {
        if denied { libc::EACCES } else { libc::ENOENT }
    }
    #[cfg(not(unix))]
    {
        if denied { 13 } else { 2 }
    }
}

enum Candidate {
    Runs,
    /// Exists, but this process may not execute it (or it is a directory).
    Denied,
    Missing,
}

/// Whether this process may execute the path as execvp decides it: access(X_OK) with the
/// process's own ids, on a regular file.
fn executable(path: &Path) -> Candidate {
    // A directory on the way that cannot be searched is EACCES to execvp, as is the file.
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Candidate::Denied,
        Err(_) => return Candidate::Missing,
    };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return Candidate::Missing;
        };
        // SAFETY: plain syscall on a NUL-terminated path.
        let may_run = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0;
        if meta.is_file() && may_run {
            Candidate::Runs
        } else {
            Candidate::Denied
        }
    }
    #[cfg(not(unix))]
    {
        if meta.is_file() {
            Candidate::Runs
        } else {
            Candidate::Denied
        }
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
    /// Exact `GOAT2_CLAUDE_CLI_MARKER=<id>` entry injected into this child's environment.
    #[cfg(unix)]
    detached_marker: Option<String>,
}

impl ChildProcess {
    /// Start the child with piped stdio in a new process group, `nice` lower than the host.
    pub fn spawn(launch: &Launch) -> io::Result<Self> {
        goat2_engine_api::process::check_working_folder(launch.cwd.as_deref())?;
        let program = resolve_program(
            &launch.program,
            launch.child_path().as_deref(),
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
        command
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &launch.cwd {
            command.current_dir(cwd);
        }
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            let prefix_match = launch
                .env_remove_prefixes
                .iter()
                .any(|prefix| text.starts_with(prefix.as_str()));
            let host_runtime_ci_match = (goat2_engine_api::process::is_host_runtime_env_key(&text)
                || text.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE"))
                && launch.env_remove.iter().any(|removed| {
                    removed
                        .to_str()
                        .is_some_and(|key| key.eq_ignore_ascii_case(&text))
                });
            if prefix_match || host_runtime_ci_match {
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
        #[cfg(unix)]
        let detached_marker = marker.map(|marker| format!("{CLAUDE_CLI_MARKER_ENV}={marker}"));
        goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
        #[cfg(unix)]
        command.process_group(0);
        let (mut child, tree) = ProcessTree::spawn(&mut command, spawn_retrying_text_busy)?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("child exited before its pid was read"))?;
        #[cfg(unix)]
        {
            let target = unix::target_priority(launch.nice);
            // SAFETY: plain syscall on the child just spawned; it may already have exited.
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, target);
            }
        }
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
            detached_marker,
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
        self.signal_group(Signal::Kill);
        self.tree.kill(&mut self.child);
        #[cfg(unix)]
        if let Some(marker) = self.detached_marker.clone() {
            spawn_detached_kill(marker);
        }
    }

    /// Same as [Self::kill_group].
    pub fn kill_now(&mut self) {
        self.kill_group();
    }

    /// Sum of the resident memory of every live member of the group, in bytes. 0 when the group
    /// is gone. Uses `/bin/ps -A -o pgid=,rss=` (KiB on macOS and Linux).
    pub fn group_rss_bytes(&self) -> io::Result<u64> {
        #[cfg(unix)]
        {
            unix::group_rss_bytes(self.pid)
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "group memory is measured on unix only",
            ))
        }
    }

    /// Whether any member of the group is still alive.
    pub fn group_alive(&self) -> bool {
        #[cfg(unix)]
        {
            !self.group_gone && unix::group_alive(self.pid)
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
            self.signal_group(Signal::Term);
            while self.group_alive() && tokio::time::Instant::now() < deadline {
                if self.reaped.is_none()
                    && let Ok(Some(status)) = self.child.try_wait()
                {
                    self.reaped = Some(status);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if self.group_alive() {
                self.signal_group(Signal::Kill);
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
        // `#49350` parity: sweep any detached background jobs (`nohup`/`setsid`) that escaped the
        // CLI's process group while still carrying this launch's unique marker.
        #[cfg(unix)]
        if let Some(marker) = self.detached_marker.as_deref() {
            if unix::sweep_detached_marked(marker).await {
                signalled = true;
            }
            self.detached_marker = None;
        }
        ExitSummary {
            status: self.reaped,
            signalled,
        }
    }

    fn signal_group(&mut self, signal: Signal) {
        if self.group_gone {
            return;
        }
        #[cfg(unix)]
        {
            if !unix::signal_group(self.pid, signal) {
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

#[cfg(unix)]
fn spawn_detached_kill(marker: String) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(move || unix::kill_detached_marked_now(&marker));
    } else {
        let _ = std::thread::Builder::new()
            .name("claude-detached-sweep".into())
            .spawn(move || unix::kill_detached_marked_now(&marker));
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.signal_group(Signal::Kill);
        self.group_gone = true;
        #[cfg(unix)]
        if let Some(marker) = self.detached_marker.take() {
            spawn_detached_kill(marker);
        }
    }
}

/// [ChildProcess::group_rss_bytes] for a process group id held elsewhere.
pub fn group_rss_bytes_of(pgid: u32) -> io::Result<u64> {
    #[cfg(unix)]
    {
        unix::group_rss_bytes(pgid)
    }
    #[cfg(not(unix))]
    {
        let _ = pgid;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "group memory is measured on unix only",
        ))
    }
}

#[derive(Debug, Clone, Copy)]
enum Signal {
    Term,
    Kill,
}

#[cfg(unix)]
mod unix {
    use super::Signal;
    use std::io;
    use std::process::Command;

    /// The host's priority plus `nice`, capped at 19.
    pub fn target_priority(nice: i32) -> i32 {
        // SAFETY: plain syscall. getpriority can legitimately return -1, so errno is cleared first.
        let current = unsafe {
            *errno_location() = 0;
            libc::getpriority(libc::PRIO_PROCESS, 0)
        };
        (current + nice).clamp(-20, 19)
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    unsafe fn errno_location() -> *mut libc::c_int {
        unsafe { libc::__error() }
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    unsafe fn errno_location() -> *mut libc::c_int {
        unsafe { libc::__errno_location() }
    }

    /// Returns false when the group no longer exists.
    pub fn signal_group(pgid: u32, signal: Signal) -> bool {
        let sig = match signal {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: plain syscall on our own child's group id.
        let rc = unsafe { libc::kill(-(pgid as libc::pid_t), sig) };
        rc == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }

    pub fn group_alive(pgid: u32) -> bool {
        // SAFETY: signal 0 only checks existence.
        let rc = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
        rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    pub fn group_rss_bytes(pgid: u32) -> io::Result<u64> {
        // std output()'s stdio, spawned under the host's spawn lock (goat2_engine_api::spawn_guard);
        // the wait runs outside it.
        let mut ps = Command::new("/bin/ps");
        ps.args(["-A", "-o", "pgid=,rss="])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let output =
            goat2_engine_api::spawn_guard::spawn_locked(|| ps.spawn())?.wait_with_output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!("ps failed: {}", output.status)));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut total_kib: u64 = 0;
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let (Some(group), Some(rss)) = (fields.next(), fields.next()) else {
                continue;
            };
            if group.parse::<u32>().ok() == Some(pgid) {
                total_kib += rss.parse::<u64>().unwrap_or(0);
            }
        }
        Ok(total_kib * 1024)
    }

    #[derive(Debug, Clone, Copy)]
    pub(super) struct MarkedProc {
        pub(super) pid: u32,
        pub(super) pgid: u32,
    }

    fn pid_alive(pid: u32) -> bool {
        // SAFETY: signal 0 only probes process existence.
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    fn signal_marked(proc: MarkedProc, host_pgid: u32, sig: libc::c_int) {
        if proc.pgid > 1 && proc.pgid != host_pgid {
            // SAFETY: signaling a detached descendant's own process group (never host's pgid).
            unsafe {
                libc::kill(-(proc.pgid as libc::pid_t), sig);
            }
        }
        // SAFETY: signaling the matched detached descendant directly.
        unsafe {
            libc::kill(proc.pid as libc::pid_t, sig);
        }
    }

    /// Parses `ps axeww -o pid=,uid=,pgid=,command=` output, keeping only processes owned by
    /// `my_uid` (never PID 0/1, `self_pid`, or `parent_pid`) carrying exact `marker`.
    #[cfg(any(not(target_os = "linux"), test))]
    pub(super) fn parse_marked_ps_output(
        text: &str,
        marker: &str,
        my_uid: u32,
        self_pid: u32,
        parent_pid: u32,
    ) -> Vec<MarkedProc> {
        let mut found = Vec::new();
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let (Some(pid_str), Some(uid_str), Some(pgid_str)) =
                (words.next(), words.next(), words.next())
            else {
                continue;
            };
            let (Ok(pid), Ok(uid), Ok(pgid)) = (
                pid_str.parse::<u32>(),
                uid_str.parse::<u32>(),
                pgid_str.parse::<u32>(),
            ) else {
                continue;
            };
            if pid <= 1 || pid == self_pid || pid == parent_pid || uid != my_uid {
                continue;
            }
            if words.any(|word| word == marker) {
                found.push(MarkedProc { pid, pgid });
            }
        }
        found
    }

    fn find_marked_processes(marker: &str) -> Vec<MarkedProc> {
        let self_pid = std::process::id();
        // SAFETY: geteuid and getppid have no side effects.
        let my_uid = unsafe { libc::geteuid() };
        let parent_pid = unsafe { libc::getppid() }.max(0) as u32;
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let Ok(entries) = std::fs::read_dir("/proc") else {
                return Vec::new();
            };
            let needle = marker.as_bytes();
            let mut found = Vec::new();
            for entry in entries.flatten() {
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let Ok(pid) = name.parse::<u32>() else {
                    continue;
                };
                if pid <= 1 || pid == self_pid || pid == parent_pid {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.uid() != my_uid {
                    continue;
                }
                let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) else {
                    continue;
                };
                if environ.split(|b| *b == 0).any(|kv| kv == needle) {
                    // SAFETY: plain syscall querying pgid of matched process.
                    let pgid = unsafe { libc::getpgid(pid as libc::pid_t) };
                    found.push(MarkedProc {
                        pid,
                        pgid: if pgid > 0 { pgid as u32 } else { 0 },
                    });
                }
            }
            found
        }
        #[cfg(not(target_os = "linux"))]
        {
            // macOS BSD `ps axeww` appends each process's launch environment to `command`
            // (immune to COMMAND_MODE=unix2003; output is parsed in-memory and never logged).
            let mut ps = Command::new("/bin/ps");
            ps.args(["axeww", "-o", "pid=,uid=,pgid=,command="])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null());
            let Ok(child) = goat2_engine_api::spawn_guard::spawn_locked(|| ps.spawn()) else {
                return Vec::new();
            };
            let Ok(output) = child.wait_with_output() else {
                return Vec::new();
            };
            if !output.status.success() {
                return Vec::new();
            }
            let text = String::from_utf8_lossy(&output.stdout);
            parse_marked_ps_output(&text, marker, my_uid, self_pid, parent_pid)
        }
    }

    pub fn kill_detached_marked_now(marker: &str) {
        // SAFETY: getpgrp has no side effects.
        let host_pgid = unsafe { libc::getpgrp() }.max(0) as u32;
        for proc in find_marked_processes(marker) {
            signal_marked(proc, host_pgid, libc::SIGKILL);
        }
    }

    pub async fn sweep_detached_marked(marker: &str) -> bool {
        let marker_owned = marker.to_owned();
        let found = tokio::task::spawn_blocking(move || find_marked_processes(&marker_owned))
            .await
            .unwrap_or_default();
        if found.is_empty() {
            return false;
        }
        // SAFETY: getpgrp has no side effects.
        let host_pgid = unsafe { libc::getpgrp() }.max(0) as u32;
        for &proc in &found {
            signal_marked(proc, host_pgid, libc::SIGTERM);
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(200);
        while tokio::time::Instant::now() < deadline && found.iter().any(|proc| pid_alive(proc.pid))
        {
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
        for &proc in &found {
            if pid_alive(proc.pid) {
                signal_marked(proc, host_pgid, libc::SIGKILL);
            }
        }
        true
    }
}

/// Pauses before each retry of a spawn that failed with ETXTBSY. [retry_text_busy] makes at most
/// `TEXT_BUSY_PAUSES.len() + 1` attempts.
const TEXT_BUSY_PAUSES: [Duration; 2] = [Duration::ZERO, Duration::from_millis(5)];

/// Linux `ETXTBSY` ("Text file busy") can occur when tests or installs and wrappers write
/// an executable in the host process. Even after the writer closes its handle, a child forked
/// by another host thread while the file was open can retain the write fd until it execs.
/// The race cannot be closed in-process without a lock taken by every spawner (tokio, std,
/// and other crates). Retry after a yield and then a short pause; return other errors at once.
/// Only Linux refuses exec of a file open for writing; elsewhere the first result is final.
pub(crate) fn retry_text_busy<T>(
    mut attempt: impl FnMut() -> io::Result<T>,
    mut pause: impl FnMut(Duration),
) -> io::Result<T> {
    for wait in TEXT_BUSY_PAUSES {
        match attempt() {
            Err(error) if is_text_busy(&error) => pause(wait),
            done => return done,
        }
    }
    attempt()
}

fn pause_for_text_busy(wait: Duration) {
    if wait.is_zero() {
        std::thread::yield_now();
    } else {
        std::thread::sleep(wait);
    }
}

/// Spawn `command` with [retry_text_busy].
pub(crate) fn spawn_retrying_text_busy(command: &mut Command) -> io::Result<Child> {
    retry_text_busy(|| spawn_once(command), pause_for_text_busy)
}

/// One spawn attempt. Tests can make it fail with ETXTBSY ([text_busy_seam]) without a real
/// fork race.
fn spawn_once(command: &mut Command) -> io::Result<Child> {
    #[cfg(all(test, unix))]
    if text_busy_seam::take() {
        return Err(io::Error::from_raw_os_error(libc::ETXTBSY));
    }
    // Under the host's spawn lock (goat2_engine_api::spawn_guard): the agent's stdio pipes are made here,
    // so no guarded spawn on another thread inherits them. Each retry attempt takes the lock on its own.
    goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
}

/// Test seam: the next `count` spawn attempts on this thread ([spawn_once]) fail with ETXTBSY.
#[cfg(all(test, unix))]
pub(crate) mod text_busy_seam {
    use std::cell::Cell;

    thread_local! {
        static REMAINING: Cell<u32> = const { Cell::new(0) };
        static ATTEMPTS: Cell<u32> = const { Cell::new(0) };
    }

    /// Fail the next `count` attempts (`u32::MAX`: every one) and reset the attempt count.
    pub(crate) fn fail_next(count: u32) {
        REMAINING.with(|r| r.set(count));
        ATTEMPTS.with(|a| a.set(0));
    }

    /// Spawn attempts made on this thread since [fail_next].
    pub(crate) fn attempts() -> u32 {
        ATTEMPTS.with(Cell::get)
    }

    pub(super) fn take() -> bool {
        ATTEMPTS.with(|a| a.set(a.get() + 1));
        REMAINING.with(|r| {
            let left = r.get();
            if left == 0 {
                return false;
            }
            if left != u32::MAX {
                r.set(left - 1);
            }
            true
        })
    }
}

#[cfg(unix)]
fn is_text_busy(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::ETXTBSY)
}

#[cfg(not(unix))]
fn is_text_busy(_: &io::Error) -> bool {
    false
}

#[cfg(all(test, unix))]
mod spawn_safety_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn text_busy() -> io::Error {
        io::Error::from_raw_os_error(libc::ETXTBSY)
    }

    /// The seam replaces both the spawn and the pause, so no real fork races here.
    #[test]
    fn a_spawn_refused_with_text_busy_is_retried_a_bounded_number_of_times() {
        // Busy twice, then the exec goes through: the third attempt succeeds.
        let mut attempts = 0;
        let mut pauses = Vec::new();
        let result = retry_text_busy(
            || {
                attempts += 1;
                if attempts <= 2 {
                    Err(text_busy())
                } else {
                    Ok(attempts)
                }
            },
            |wait| pauses.push(wait),
        );
        assert_eq!(result.unwrap(), 3);
        assert_eq!(pauses, TEXT_BUSY_PAUSES);

        // Still busy after every retry: the ETXTBSY error comes back, no further attempt.
        let mut attempts = 0;
        let error = retry_text_busy(
            || -> io::Result<()> {
                attempts += 1;
                Err(text_busy())
            },
            |_| {},
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
        assert_eq!(attempts, TEXT_BUSY_PAUSES.len() + 1);

        // Any other error is final at once.
        let mut attempts = 0;
        let error = retry_text_busy(
            || -> io::Result<()> {
                attempts += 1;
                Err(io::Error::from(io::ErrorKind::NotFound))
            },
            |_| panic!("no pause for a missing program"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(attempts, 1);
    }

    #[tokio::test]
    async fn child_spawn_retries_text_busy() {
        let launch = Launch::new("/bin/sh").arg("-c").arg("exit 0");
        text_busy_seam::fail_next(2);
        let mut child = ChildProcess::spawn(&launch).expect("third attempt succeeds");
        assert_eq!(text_busy_seam::attempts(), 3);
        child.shutdown().await;
        text_busy_seam::fail_next(u32::MAX);
        let error = match ChildProcess::spawn(&launch) {
            Ok(mut child) => {
                child.shutdown().await;
                panic!("expected ETXTBSY");
            }
            Err(error) => error,
        };
        assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
        assert_eq!(text_busy_seam::attempts(), 3);
        text_busy_seam::fail_next(0);
    }

    #[test]
    fn resolve_relative_cwd_and_program() {
        let cwd = PathBuf::from(format!(
            "../../target/resolve-relative-claude-{}",
            std::process::id()
        ));
        let root = std::env::current_dir().unwrap().join(&cwd);
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let agent = root.join("bin/agent");
        std::fs::write(&agent, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let searched = resolve_program(Path::new("agent"), Some("bin".as_ref()), Some(&cwd));
        let explicit = resolve_program(Path::new("./bin/agent"), None, Some(&cwd));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(searched.unwrap(), agent);
        assert_eq!(explicit.unwrap(), root.join("./bin/agent"));
    }

    #[test]
    fn resolve_denied_search_directory() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("resolve-permission-claude-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("agent"), b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(root.join("agent"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = resolve_program(Path::new("agent"), Some(root.as_os_str()), None);
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        // SAFETY: geteuid has no arguments and no side effects.
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn resolve_search_skips_denied_and_reports_missing() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("resolve-claude-{}", std::process::id()));
        let first = root.join("a");
        let second = root.join("b");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let blocked = first.join("agent");
        let runs = second.join("agent");
        std::fs::write(&blocked, b"blocked").unwrap();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(&runs, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o755)).unwrap();
        let denied = std::env::join_paths([&first]).unwrap();
        assert_eq!(
            resolve_program(Path::new("agent"), Some(&denied), None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let both = std::env::join_paths([&first, &second]).unwrap();
        assert_eq!(
            resolve_program(Path::new("agent"), Some(&both), None).unwrap(),
            runs
        );
        assert_eq!(
            resolve_program(Path::new("missing"), Some(&both), None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn the_agent_runs_at_the_lowered_priority() {
        let launch = Launch::new("/bin/sh").arg("-c").arg("exec sleep 30");
        let mut child = ChildProcess::spawn(&launch).unwrap();
        let expected = unix::target_priority(launch.nice);
        // SAFETY: reading the priority of our own child.
        let got = unsafe { libc::getpriority(libc::PRIO_PROCESS, child.pid() as libc::id_t) };
        child.terminate_group().await;
        assert_eq!(got, expected);
    }

    /// `#49350` parity: a job the CLI detached into a new session (`setsid`) leaves the CLI's
    /// process group, so `kill(-pgid)` alone misses it. Tagging the launch with a unique marker
    /// sweeps the detached child when the CLI shuts down or exits.
    #[tokio::test]
    async fn shutdown_sweeps_detached_background_jobs_carrying_cli_marker() {
        struct PidCleanup(Option<i32>);
        impl Drop for PidCleanup {
            fn drop(&mut self) {
                if let Some(pid) = self.0 {
                    // SAFETY: best-effort test cleanup of a child we spawned.
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "goat2-claude-detached-{}-{}",
            std::process::id(),
            crate::util::uuid()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("detached.pid");
        let ready_file = dir.join("detached.ready");
        // Spawn a non-SIP user executable (`sys.executable`) in a detached session (`setsid`);
        // macOS SIP hides environment blocks of `/bin/*` system binaries from non-root `ps`,
        // whereas real agent background jobs (`node`/`python3`/user tools) expose their launch env.
        let child_code = format!(
            "import os, time\n\
             open({pid:?}, 'w').write(str(os.getpid()))\n\
             open({ready:?}, 'w').write('ready')\n\
             time.sleep(60)\n",
            pid = pid_file.to_string_lossy(),
            ready = ready_file.to_string_lossy(),
        );
        let script = format!(
            "import subprocess, sys\n\
             subprocess.Popen([sys.executable, '-c', {child_code:?}], start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n\
             sys.exit(0)\n",
        );
        let marker = format!("detached-test-{}", crate::util::uuid());
        let launch = Launch::new("/usr/bin/env")
            .arg("python3")
            .arg("-c")
            .arg(script)
            .with_detached_marker(marker);
        let mut child = ChildProcess::spawn(&launch).unwrap();

        // Bounded wait for the detached child's pid file before arming assertions (AGENTS.md).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !ready_file.exists() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(ready_file.exists(), "detached helper did not signal ready");
        let detached_pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut guard = PidCleanup(Some(detached_pid));

        // Wait for the parent CLI script to exit on its own while the detached child still runs.
        let _ = child.wait().await;
        // SAFETY: signal 0 checks liveness of our spawned detached child.
        assert_eq!(
            unsafe { libc::kill(detached_pid, 0) },
            0,
            "detached child should still be alive after parent exits"
        );

        // `shutdown()` (called by `reap()`) must sweep the detached job by its marker.
        child.shutdown().await;

        let gone_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut alive = true;
        while tokio::time::Instant::now() < gone_deadline {
            // SAFETY: signal 0 checks liveness.
            if unsafe { libc::kill(detached_pid, 0) } != 0 {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if !alive {
            guard.0 = None;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !alive,
            "detached job pid {detached_pid} must be terminated on shutdown"
        );
    }

    /// Round 2 P1: macOS detached-job parser must enforce `uid == my_uid` and exclude self/parent.
    #[test]
    fn parse_marked_ps_output_scopes_by_uid_and_excludes_self_and_parent() {
        let marker = "GOAT2_CLAUDE_CLI_MARKER=test-uid-marker";
        let sample = format!(
            "  100 501 100 /usr/bin/node server.js {marker}\n\
               200 501 200 /usr/bin/node parent.js {marker}\n\
               300 502 300 /usr/bin/node other-user.js {marker}\n\
               400 501 400 /usr/bin/node detached.js {marker}\n\
               401 501 401 /usr/bin/node unrelated.js OTHER=1\n"
        );
        let matched = unix::parse_marked_ps_output(&sample, marker, 501, 100, 200);
        let pids: Vec<u32> = matched.into_iter().map(|p| p.pid).collect();
        assert_eq!(pids, vec![400]);
    }

    #[tokio::test]
    async fn wait_and_shutdown_mark_group_gone_after_reap() {
        let launch = Launch::new("/bin/sh").arg("-c").arg("exit 0");
        let mut child_wait = ChildProcess::spawn(&launch).unwrap();
        let status = child_wait.wait().await;
        assert!(status.is_some_and(|s| s.success()));
        assert!(
            child_wait.group_gone,
            "wait() must mark group_gone once leader is reaped and group is empty"
        );

        let mut child_shutdown = ChildProcess::spawn(&launch).unwrap();
        let summary = child_shutdown.shutdown().await;
        assert!(summary.status.is_some_and(|s| s.success()));
        assert!(
            child_shutdown.group_gone,
            "shutdown() must mark group_gone once leader is reaped and group is empty"
        );
    }

    #[tokio::test]
    async fn drop_without_shutdown_sweeps_detached_background_jobs_carrying_cli_marker() {
        struct PidCleanup(Option<i32>);
        impl Drop for PidCleanup {
            fn drop(&mut self) {
                if let Some(pid) = self.0 {
                    // SAFETY: best-effort test cleanup of a child we spawned.
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "goat2-claude-drop-detached-{}-{}",
            std::process::id(),
            crate::util::uuid()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("detached.pid");
        let ready_file = dir.join("detached.ready");
        let child_code = format!(
            "import os, time\n\
             open({pid:?}, 'w').write(str(os.getpid()))\n\
             open({ready:?}, 'w').write('ready')\n\
             time.sleep(60)\n",
            pid = pid_file.to_string_lossy(),
            ready = ready_file.to_string_lossy(),
        );
        let script = format!(
            "import subprocess, sys\n\
             subprocess.Popen([sys.executable, '-c', {child_code:?}], start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n\
             sys.exit(0)\n",
        );
        let marker = format!("drop-detached-test-{}", crate::util::uuid());
        let launch = Launch::new("/usr/bin/env")
            .arg("python3")
            .arg("-c")
            .arg(script)
            .with_detached_marker(marker);
        let child = ChildProcess::spawn(&launch).unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !ready_file.exists() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(ready_file.exists(), "detached helper did not signal ready");
        let detached_pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut guard = PidCleanup(Some(detached_pid));

        // Drop ChildProcess directly without calling shutdown() or terminate_group().
        drop(child);

        let gone_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut alive = true;
        while tokio::time::Instant::now() < gone_deadline {
            // SAFETY: signal 0 checks liveness.
            if unsafe { libc::kill(detached_pid, 0) } != 0 {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if !alive {
            guard.0 = None;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !alive,
            "detached job pid {detached_pid} must be terminated when ChildProcess is dropped"
        );
    }
}
