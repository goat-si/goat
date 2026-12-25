//! Spawning an ACP agent in its own process group at lower CPU priority, and ending the whole
//! group. Same mechanics as lane B's `goat2-engine-codex/src/process.rs` (drivers do not depend on
//! each other, so the file is carried here); v1 equivalent: `packages/provider-acp/src/server/
//! posixProcessTree.ts` (ACP agents own a detached process group, TERM then KILL).
//!
//! Unix: `process_group(0)` makes the child a group leader; `setpriority` from the host right
//! after the spawn lowers it (and every descendant it spawns, such as agent tool commands) by
//! `Launch::nice`; `kill(-pgid)` ends the group. Windows: the direct child only (Job Objects are
//! Part 2).
//!
//! No `pre_exec` hook: one makes std fork and exec instead of `posix_spawn`, and on macOS a fork
//! while another host thread is inside a libSystem once-initializer (libnotify, reached through
//! `getpwuid_r` and name lookups) aborts the forked child in `_notify_fork_child`
//! (`_os_once_gate_corruption_abort`, SIGKILL) before it runs the agent. Seen as agents dying at
//! `initialize` under parallel load. std also forks when the program is a bare name and the
//! child's `PATH` differs from the host's (cleared or set environment), and on macOS when the
//! program is relative and a cwd is set, so every spawn in this crate first makes the program
//! absolute with [resolve_program], searching the child `PATH` for a bare name as `execvp` would.
//!
//! The priority is lowered just after the spawn, so it is not atomic: on macOS it applies to the
//! whole process; on Linux the nice value is per thread, so threads or children the agent makes in
//! the microseconds before the call keep the host's priority. Accepted: wrapping the launch in
//! `nice -n` would change the agent's argv and spawn errors.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_engine_api::spawn_guard::ProcessTree;
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::stderr::StderrTail;

/// Called with each stderr line, without its line ending.
pub type StderrHook = Arc<dyn Fn(&str) + Send + Sync>;

/// In a launch command's `env_remove` (see [Launch::remove_env]): a name ending in `*` removes
/// every inherited variable with that prefix, so `*` alone removes the whole inherited
/// environment and the child gets exactly the variables set for it. Registry agents use it to
/// run with the complete environment the registry resolved (v1 AcpRegistrySupport.ts:1739-1743,
/// 1840-1856; final review finding 3).
pub const REMOVE_INHERITED: &str = "*";

/// How to start a child.
#[derive(Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    /// Exact variable names removed from the inherited environment.
    pub env_remove: Vec<OsString>,
    /// Prefixes: inherited variables whose names start with one of these are removed. The empty
    /// prefix removes the whole inherited environment.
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

    /// Remove these names from the inherited environment: exact names, or prefixes written with a
    /// trailing `*` ([REMOVE_INHERITED] removes everything).
    pub fn remove_env(&mut self, names: impl IntoIterator<Item = String>) {
        for name in names {
            match name.strip_suffix('*') {
                Some(prefix) => self.env_remove_prefixes.push(prefix.to_owned()),
                None => self.env_remove.push(name.into()),
            }
        }
    }

    /// The host's own agent identity and runtime wiring must not leak into an agent child.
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

    /// What a failed spawn says after the program's name: a bare name that the PATH search
    /// finds nowhere names the PATH that was searched (the provider's own PATH, this GOAT
    /// server's PATH, or none). Any other error, including ENOENT from a program that was found
    /// but could not run (a missing interpreter or loader, a folder gone after the check), is
    /// said as is.
    pub fn spawn_error_detail(&self, error: &io::Error) -> String {
        let bare = self.program.components().count() == 1 && !self.program.is_absolute();
        let not_found_on_path = bare
            && error.kind() == io::ErrorKind::NotFound
            && error.raw_os_error().is_some()
            && resolve_program(
                &self.program,
                self.child_path().as_deref(),
                self.cwd.as_deref(),
            )
            .is_err_and(|lookup| lookup.kind() == io::ErrorKind::NotFound);
        if !not_found_on_path {
            return error.to_string();
        }
        let searched = if self
            .env_set
            .iter()
            .any(|(name, _)| same_env_name(name, "PATH", cfg!(windows)))
        {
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

    /// The engine's spawn error, `<program>: <detail>`, with a leading home folder of the program
    /// and of the working folder written as `~` (final review 7-1 finding 2; the D2 rule for probe
    /// errors).
    pub fn spawn_error_message(&self, error: &io::Error, homes: &[String]) -> String {
        use crate::probe::support::redact_home;
        let mut detail = self.spawn_error_detail(error);
        if let Some(cwd) = self.cwd.as_ref().map(|cwd| cwd.display().to_string()) {
            detail = detail.replace(&cwd, &redact_home(&cwd, homes));
        }
        let program = redact_home(&self.program.display().to_string(), homes);
        format!("{program}: {detail}")
    }

    /// The `PATH` the child will see: `env_set`'s, else the inherited one unless it is removed
    /// (None: no `PATH`, which `execvp` searches as `/usr/bin:/bin`).
    fn child_path(&self) -> Option<OsString> {
        self.child_var("PATH")
    }

    /// Keep the invocation spelling (including npm shims) until resolve_launch builds argv.
    pub(crate) fn program_candidates(&self) -> impl Iterator<Item = PathBuf> + use<> {
        goat2_engine_api::cli::candidates_with_pathext(
            &self.program,
            self.child_path().as_deref(),
            self.child_var("PATHEXT").as_deref(),
        )
    }

    /// Preserve empty PATH and permission diagnostics, without falling back
    /// to executing a file found only in the workspace or a relative folder.
    pub(crate) fn missing_program_message(&self) -> String {
        let error = resolve_program(
            &self.program,
            self.child_path().as_deref(),
            self.cwd.as_deref(),
        )
        .err()
        .unwrap_or_else(|| io::Error::from_raw_os_error(spawn_errno(false)));
        self.spawn_error_message(&error, &crate::stderr::home_directories())
    }

    /// The value of `name` the child will see (see [Self::child_var_with]).
    fn child_var(&self, name: &str) -> Option<OsString> {
        self.child_var_with(name, cfg!(windows), |name| std::env::var_os(name))
    }

    /// The value of `name` the child will see: `env_set`'s last, else the inherited one unless it
    /// is removed. On Windows names match whatever their case, as in the child's environment block
    /// (fuck-powershell XenvXpathXvs`PATH`casingX).
    fn child_var_with(
        &self,
        name: &str,
        windows: bool,
        inherited: impl Fn(&str) -> Option<OsString>,
    ) -> Option<OsString> {
        if let Some((_, value)) = self
            .env_set
            .iter()
            .rev()
            .find(|(set, _)| same_env_name(set, name, windows))
        {
            return Some(value.clone());
        }
        let removed = self
            .env_remove
            .iter()
            .any(|removed| same_env_name(removed, name, windows))
            || self
                .env_remove_prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix.as_str()));
        if removed { None } else { inherited(name) }
    }

    /// The program std is handed and the arguments that go before `args` ([resolve_launch]).
    fn program_and_lead_args(&self) -> io::Result<(PathBuf, Vec<OsString>)> {
        resolve_launch(
            &self.program,
            &|name| self.child_var(name),
            self.cwd.as_deref(),
        )
    }

    /// The environment the child gets, as `spawn` builds it now: the inherited variables that
    /// are not removed (none when everything is), then `env_set` over them. Variables that are
    /// not UTF-8 are left out. On Windows a name is one variable whatever its case, so a set
    /// `PATH` replaces an inherited `Path` instead of sitting beside it (fuck-powershell
    /// XenvXpathXvs`PATH`casingX).
    pub fn child_environment(&self) -> Vec<(String, String)> {
        self.child_environment_from(std::env::vars_os(), cfg!(windows))
    }

    fn child_environment_from(
        &self,
        inherited: impl Iterator<Item = (OsString, OsString)>,
        windows: bool,
    ) -> Vec<(String, String)> {
        let mut vars: Vec<(String, String)> = Vec::new();
        let scrub_host_secrets = self
            .env_remove_prefixes
            .iter()
            .any(|prefix| prefix.eq_ignore_ascii_case("GOAT_"));
        if !self.env_remove_prefixes.iter().any(String::is_empty) {
            for (name, value) in inherited {
                let (Ok(name), Ok(value)) = (name.into_string(), value.into_string()) else {
                    continue;
                };
                let removed = self.env_remove_prefixes.iter().any(|prefix| {
                    if windows {
                        name.len() >= prefix.len()
                            && name.is_char_boundary(prefix.len())
                            && name[..prefix.len()].eq_ignore_ascii_case(prefix.as_str())
                    } else {
                        name.starts_with(prefix.as_str())
                    }
                }) || (scrub_host_secrets
                    && (goat2_engine_api::process::is_host_secret_env_key(&name)
                        || goat2_engine_api::process::is_mcp_auth_env_key(&name)))
                    || self.env_remove.iter().any(|r| {
                        same_env_name(r, &name, windows)
                            || ((goat2_engine_api::process::is_host_runtime_env_key(&name)
                                || name.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE"))
                                && r.to_str()
                                    .is_some_and(|key| key.eq_ignore_ascii_case(&name)))
                    });
                if !removed {
                    vars.push((name, value));
                }
            }
        }
        for (name, value) in &self.env_set {
            if let (Some(name), Some(value)) = (name.to_str(), value.to_str()) {
                vars.retain(|(n, _)| !same_env_name(n.as_ref(), name, windows));
                vars.push((name.to_owned(), value.to_owned()));
            }
        }
        vars
    }
}

/// Whether two environment names are one variable: case-insensitively on Windows.
pub(crate) fn same_env_name(name: &std::ffi::OsStr, other: &str, windows: bool) -> bool {
    if windows {
        name.to_str().is_some_and(|n| n.eq_ignore_ascii_case(other))
    } else {
        name == other
    }
}

/// The program std is handed and the arguments that go before the caller's own. On Windows a bare
/// name or a full shim path that is an npm cmd-shim (npm-global installs leave only shims on PATH)
/// runs what the shim runs, its native `.exe` or `node.exe` with its script, never through
/// `cmd.exe` (crate::windows_shim, fuck-powershell `npm-global-install-is-only-shims`), and a bare
/// name PATH has nothing at all for runs its official per-user install when there is one
/// ([windows_launch_fallback](crate::registry::command_path::windows_launch_fallback), the file the
/// probe reports); everything else is [resolve_program]'s, with no leading arguments.
/// `child_var` reads the child's environment (PATH, PATHEXT, the profile folders).
pub fn resolve_launch(
    program: &Path,
    child_var: &dyn Fn(&str) -> Option<OsString>,
    cwd: Option<&Path>,
) -> io::Result<(PathBuf, Vec<OsString>)> {
    let child_path = child_var("PATH");
    #[cfg(windows)]
    {
        let pathext = child_var("PATHEXT");
        if let Some(found) =
            crate::windows_shim::resolve_on_host(program, child_path.as_deref(), pathext.as_deref())
        {
            return Ok(found.into_parts());
        }
        // Never let std hand an unrecognized (or changed since discovery) batch file to cmd.
        if program
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the ACP command is not a supported npm shim",
            ));
        }
        if let Some(installed) = windows_installed_program(program, child_var) {
            return Ok((installed, Vec::new()));
        }
    }
    Ok((
        resolve_program(program, child_path.as_deref(), cwd)?,
        Vec::new(),
    ))
}

/// [windows_launch_fallback](crate::registry::command_path::windows_launch_fallback) for this
/// launch: the child's PATH (std searches the host's when the child has none), PATHEXT and profile
/// folders, and std's own folders.
#[cfg(windows)]
fn windows_installed_program(
    program: &Path,
    child_var: &dyn Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let mut environment = crate::registry::command_path::Environment::new();
    for name in ["PATH", "PATHEXT", "LOCALAPPDATA", "USERPROFILE"] {
        let value = child_var(name)
            .or_else(|| (name == "PATH").then(|| std::env::var_os("PATH")).flatten());
        if let Some(value) = value.and_then(|value| value.into_string().ok()) {
            environment.insert(name.to_owned(), value);
        }
    }
    let std_folders = goat2_engine_api::windows_installs::host_std_folders();
    crate::registry::command_path::windows_launch_fallback(program, &environment, &std_folders)
}

/// Names only: `env_set` carries credentials (`XAI_API_KEY`, Gemini keys), as round 7 part 5a.6
/// redacted `LaunchCommand` and `AgentEnv`.
impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&OsString> = self.env_set.iter().map(|(name, _)| name).collect();
        f.debug_struct("Launch")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env_remove", &self.env_remove)
            .field("env_remove_prefixes", &self.env_remove_prefixes)
            .field("env_set_names", &names)
            .field("nice", &self.nice)
            .field("kill_grace", &self.kill_grace)
            .finish()
    }
}

/// The program to hand to std, always absolute on Unix: a name with a path separator joined to the
/// child's working directory, a bare name resolved the way `execvp` would in the child, against
/// `child_path` (None = `/usr/bin:/bin`) with relative entries joined to the child's working
/// directory. Keeps std on `posix_spawn`, which forks never (module docs): on macOS std declines
/// `posix_spawn` for a relative program when a cwd is set (Rust 1.95 `sys/process/unix/unix.rs`),
/// and joining a relative cwd here as well as in the child's chdir would apply it twice. A name found
/// nowhere is the ENOENT error std's own spawn returns, without spawning anything.
///
/// This resolves one launch. ACP startup iterates [Launch::program_candidates] before spawning.
pub fn resolve_program(
    program: &Path,
    child_path: Option<&std::ffi::OsStr>,
    cwd: Option<&Path>,
) -> io::Result<PathBuf> {
    let text = program.as_os_str();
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

/// The shortest time a group gets between TERM and KILL on an ordinary stop.
const TERM_MIN: Duration = Duration::from_millis(100);

/// What is known about the group, shared with its [GroupKiller]s. On unix the leader is reaped
/// only while this lock is held (a wait sees it exit without reaping it), so a holder of the lock
/// that finds it unreaped may signal the group: an exited, unreaped leader keeps its pid, the
/// group's id, reserved.
#[derive(Default)]
struct GroupState {
    reaped: Option<ExitStatus>,
    /// The leader exited during normal shutdown, before GOAT sent TERM or KILL.
    exited_before_signal: bool,
    /// The group is empty with its leader reaped: never signal this pgid again (it could be reused).
    gone: bool,
    /// Not unix: a [GroupKiller] asked for a kill; the owner's next or current wait does it.
    #[cfg(not(unix))]
    kill_requested: bool,
}

/// Kills a child's process group without access to the [ChildProcess] (another task may hold it
/// while it waits on the agent's stderr or stops it gracefully).
#[derive(Clone)]
pub struct GroupKiller {
    #[cfg(unix)]
    pid: u32,
    #[cfg_attr(unix, allow(dead_code))]
    tree: ProcessTree,
    state: Arc<Mutex<GroupState>>,
    #[cfg_attr(unix, allow(dead_code))]
    wake: Arc<tokio::sync::Notify>,
}

impl GroupKiller {
    pub(crate) fn exited_before_signal(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| state.exited_before_signal)
    }

    /// KILL the whole group now. Nothing is sent once the leader was reaped (its id may belong to
    /// a new group). Not unix: the job is closed here, which ends every process of the tree even
    /// after the leader was reaped, and the owner's wait reaps the leader.
    pub fn kill(&self) {
        #[cfg(not(unix))]
        self.tree.close();
        let mut state = self.state.lock().expect("group state");
        if state.gone || state.reaped.is_some() {
            return;
        }
        #[cfg(unix)]
        if !unix::signal_group(self.pid, Signal::Kill) {
            state.gone = true;
        }
        #[cfg(not(unix))]
        {
            state.kill_requested = true;
            drop(state);
            self.wake.notify_one();
        }
    }
}

/// A running child that owns its process group.
pub struct ChildProcess {
    pid: u32,
    /// Where the child is placed for memory limits; dropping it stops the scope it made.
    memory_placement: goat2_engine_api::agent_memory_limit::Placement,
    child: Child,
    tree: ProcessTree,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    /// The child's stderr when the caller reads it ([Self::spawn_with_caller_stderr]).
    stderr: Option<ChildStderr>,
    stderr_tail: Arc<Mutex<StderrTail>>,
    /// Turns true when the agent's stderr reached end of file.
    stderr_closed: tokio::sync::watch::Receiver<bool>,
    kill_grace: Duration,
    group: Arc<Mutex<GroupState>>,
    kill_wake: Arc<tokio::sync::Notify>,
    /// Test seam: called by a wait once it has seen the leader exit, before it reaps it.
    #[cfg(all(test, unix))]
    exit_observed: Option<Box<dyn Fn() + Send + Sync>>,
}

impl ChildProcess {
    /// Start the child with piped stdio in a new process group, `nice` lower than the host.
    pub fn spawn(launch: &Launch) -> io::Result<Self> {
        Self::spawn_with_stderr(launch, None)
    }

    /// [Self::spawn], calling `on_stderr_line` for every stderr line (Antigravity prints its
    /// sign-in URL there, v1 `antigravityAuthSupport.ts`).
    pub fn spawn_with_stderr(
        launch: &Launch,
        on_stderr_line: Option<StderrHook>,
    ) -> io::Result<Self> {
        Self::spawn_with_stderr_and_secrets(launch, on_stderr_line, Vec::new())
    }

    /// [Self::spawn_with_stderr], also scrubbing `extra_secrets` from the bounded stderr tail.
    pub fn spawn_with_stderr_and_secrets(
        launch: &Launch,
        on_stderr_line: Option<StderrHook>,
        extra_secrets: Vec<String>,
    ) -> io::Result<Self> {
        Self::spawn_inner(launch, Some((on_stderr_line, extra_secrets)))
    }

    /// [Self::spawn] with stderr left to the caller ([Self::take_stderr]) and no stderr tail: ACP
    /// client terminals keep a command's stderr in its output (crate::client_terminals).
    pub fn spawn_with_caller_stderr(launch: &Launch) -> io::Result<Self> {
        Self::spawn_inner(launch, None)
    }

    /// `tail`: the stderr hook and secrets of a kept stderr tail; None leaves stderr to the caller.
    fn spawn_inner(
        launch: &Launch,
        tail: Option<(Option<StderrHook>, Vec<String>)>,
    ) -> io::Result<Self> {
        goat2_engine_api::vault_fence::refuse_unasked()?;
        let caller_reads_stderr = tail.is_none();
        let (on_stderr_line, extra_secrets) = tail.unwrap_or_default();
        goat2_engine_api::process::check_working_folder(launch.cwd.as_deref())?;
        let (program, lead_args) = launch.program_and_lead_args()?;
        // No Node inspector in a child (goat2_engine_api::node_inspector). A followed npm shim's
        // script goes first, so the caller's arguments stay the script's and are judged as the
        // configured program's.
        let judged = if lead_args.is_empty() {
            program.as_os_str()
        } else {
            launch.program.as_os_str()
        };
        let (args, _) = goat2_engine_api::node_inspector::strip_inspector_args(
            judged,
            &launch.args,
            &launch.env_set,
            !launch.env_remove_prefixes.iter().any(String::is_empty),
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
        if launch.env_remove_prefixes.iter().any(String::is_empty) {
            // Nothing is inherited: the child gets exactly `env_set`, whatever the host process
            // holds at spawn time.
            command.env_clear();
        } else {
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
                let host_runtime_ci_match =
                    (goat2_engine_api::process::is_host_runtime_env_key(&text)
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
        }
        for name in &launch.env_remove {
            command.env_remove(name);
        }
        for (name, value) in &launch.env_set {
            command.env(name, value);
        }
        goat2_engine_api::node_inspector::remove_inspector_node_options(
            command.as_std_mut(),
            !launch.env_remove_prefixes.iter().any(String::is_empty),
        );
        #[cfg(unix)]
        command.process_group(0);
        let (mut child, tree) = ProcessTree::spawn(&mut command, spawn_retrying_text_busy)?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("child exited before its pid was read"))?;
        #[cfg(unix)]
        {
            let target = unix::target_priority(launch.nice);
            // SAFETY: plain syscall on our own just-spawned child. Lowering a child's priority is
            // always permitted; a child that already exited (ESRCH) has nothing left to lower.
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
        let caller_stderr = if caller_reads_stderr {
            child.stderr.take()
        } else {
            None
        };
        let stderr_tail = Arc::new(Mutex::new(
            StderrTail::new(crate::stderr::home_directories()).with_extra_secrets(extra_secrets),
        ));
        let (closed_tx, stderr_closed) = tokio::sync::watch::channel(child.stderr.is_none());
        if let Some(stderr) = child.stderr.take() {
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                // Bounded chunks: a newline-free stream cannot grow host memory (v1
                // AcpJsonRpcConnection.test.ts:419-441). The tail takes every chunk at once (v1
                // AcpSessionRuntime.ts:835), the hook whole lines.
                crate::stderr::read_bounded(
                    stderr,
                    |chunk| {
                        if let Ok(mut tail) = tail.lock() {
                            tail.push(chunk);
                        }
                    },
                    |line| {
                        if let Some(hook) = &on_stderr_line {
                            let text = String::from_utf8_lossy(line);
                            hook(text.trim_end_matches(['\r', '\n']));
                        }
                    },
                )
                .await;
                let _ = closed_tx.send(true);
            });
        }
        Ok(Self {
            pid,
            memory_placement,
            child,
            tree,
            stdin,
            stdout,
            stderr: caller_stderr,
            stderr_tail,
            stderr_closed,
            kill_grace: launch.kill_grace,
            group: Arc::default(),
            kill_wake: Arc::default(),
            #[cfg(all(test, unix))]
            exit_observed: None,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Where this child is placed for memory limits ([Launch::memory_limit]).
    pub fn memory_placement(&self) -> &goat2_engine_api::agent_memory_limit::Placement {
        &self.memory_placement
    }

    /// A handle that kills the group without this value (see [GroupKiller]).
    pub fn killer(&self) -> GroupKiller {
        GroupKiller {
            #[cfg(unix)]
            pid: self.pid,
            tree: self.tree.clone(),
            state: Arc::clone(&self.group),
            wake: Arc::clone(&self.kill_wake),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, GroupState> {
        self.group.lock().expect("group state")
    }

    fn reaped(&self) -> Option<ExitStatus> {
        self.state().reaped
    }

    /// Reap the leader if it exited, under the state lock.
    fn try_reap(&mut self) {
        let mut state = self.group.lock().expect("group state");
        if state.reaped.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            state.reaped = Some(status);
        }
    }

    /// Reap the leader if it has already exited and return its exit status without blocking.
    pub fn try_exit_status(&mut self) -> Option<ExitStatus> {
        self.try_reap();
        self.reaped()
    }

    /// Wait for the leader to exit (and reap it), at most until `until`. Cancellation-safe: on
    /// unix nothing is reaped outside the state lock, so a dropped wait leaves nothing pending.
    async fn wait_leader(
        &mut self,
        until: Option<tokio::time::Instant>,
    ) -> io::Result<Option<ExitStatus>> {
        let expired = async {
            match until {
                Some(until) => tokio::time::sleep_until(until).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(expired);
        loop {
            {
                #[cfg_attr(unix, allow(unused_mut))]
                let mut state = self.group.lock().expect("group state");
                if let Some(status) = state.reaped {
                    return Ok(Some(status));
                }
                #[cfg(not(unix))]
                if std::mem::take(&mut state.kill_requested) {
                    self.tree.kill(&mut self.child);
                }
            }
            #[cfg(unix)]
            {
                tokio::select! {
                    biased;
                    exited = unix::exited(self.pid) => exited?,
                    () = &mut expired => return Ok(None),
                }
                #[cfg(test)]
                if let Some(observed) = &self.exit_observed {
                    observed();
                }
                // Reaped under the lock: a GroupKiller either signalled the group before (the
                // zombie leader still reserved its id) or sees it reaped and sends nothing.
                let mut state = self.group.lock().expect("group state");
                if let Some(status) = self.child.try_wait()? {
                    state.reaped = Some(status);
                }
            }
            #[cfg(not(unix))]
            {
                // A handle keeps the process (and its id) until it is dropped, so a reap
                // outside the lock cannot free the id a later kill would use.
                let killed = self.kill_wake.notified();
                tokio::select! {
                    biased;
                    status = self.child.wait() => {
                        let status = status?;
                        self.group.lock().expect("group state").reaped = Some(status);
                    }
                    () = killed => {}
                    () = &mut expired => {
                        if std::mem::take(&mut self.group.lock().expect("group state").kill_requested) {
                            self.tree.kill(&mut self.child);
                        }
                        return Ok(None);
                    }
                }
            }
        }
    }

    /// Take the child's stdin (once).
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    /// Take the child's stderr (once), when it was spawned with [Self::spawn_with_caller_stderr].
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.stderr.take()
    }

    /// Take the child's stdout (once).
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    /// Wait for the child (the group leader) to exit; its group may still hold members, which
    /// [Self::shutdown] or Drop end.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = self.wait_leader(None).await?;
        Ok(status.expect("waits without a deadline"))
    }

    /// Wait, at most `limit`, until the agent's stderr is closed (it exited), so an error built
    /// next includes its last words.
    pub async fn wait_stderr_closed(&self, limit: Duration) {
        let mut closed = self.stderr_closed.clone();
        let _ = tokio::time::timeout(limit, closed.wait_for(|done| *done)).await;
    }

    /// The last stderr output, sanitized (v1 `sanitizeAcpStderrExcerpt`): it ends up in errors and
    /// exit reasons the host stores, so credentials, sign-in links and home paths are removed.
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
        if let Ok(Some(_)) = self.wait_leader(Some(deadline)).await {
            self.state().exited_before_signal = true;
        }
        let term_until = deadline.max(tokio::time::Instant::now() + TERM_MIN);
        self.end_group(term_until).await
    }

    /// Stop-timer path: TERM the group, wait `kill_grace`, KILL; no stdin grace, so it returns
    /// within about one `kill_grace`.
    pub async fn terminate_group(&mut self) -> ExitSummary {
        self.terminate_group_within(self.kill_grace).await
    }

    /// Immediate process-group teardown with a bounded TERM-to-KILL `grace` (used on wedged
    /// cancel/interrupt teardown so a stuck child never delays Stop past the cancel budget).
    pub async fn terminate_group_within(&mut self, grace: Duration) -> ExitSummary {
        self.stdin.take();
        let term_until = tokio::time::Instant::now() + grace.max(TERM_MIN);
        self.end_group(term_until).await
    }

    /// Kill the whole group now (host memory policy, Drop).
    pub fn kill_group(&mut self) {
        self.stdin.take();
        self.signal_group(Signal::Kill);
        self.tree.kill(&mut self.child);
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
            !self.state().gone && unix::group_alive(self.pid)
        }
        #[cfg(not(unix))]
        {
            self.tree.alive().unwrap_or(self.reaped().is_none())
        }
    }

    async fn end_group(&mut self, deadline: tokio::time::Instant) -> ExitSummary {
        let mut signalled = false;
        if self.group_alive() {
            signalled = true;
            self.signal_group(Signal::Term);
            while self.group_alive() && tokio::time::Instant::now() < deadline {
                self.try_reap();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if self.group_alive() {
                self.signal_group(Signal::Kill);
            }
        }
        if self.reaped().is_none() {
            self.tree.kill(&mut self.child);
            let until = tokio::time::Instant::now() + Duration::from_secs(1);
            let _ = self.wait_leader(Some(until)).await;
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
        if self.reaped().is_some() && !self.group_alive() {
            self.state().gone = true;
        }
        ExitSummary {
            status: self.reaped(),
            signalled,
        }
    }

    fn signal_group(&mut self, signal: Signal) {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut state = self.group.lock().expect("group state");
        if state.gone {
            return;
        }
        #[cfg(unix)]
        {
            if !unix::signal_group(self.pid, signal) {
                // ESRCH: the group is empty; never signal this pgid again (it could be reused).
                state.gone = true;
            }
        }
        #[cfg(not(unix))]
        {
            drop(state);
            let _ = signal;
            self.tree.kill(&mut self.child);
        }
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.signal_group(Signal::Kill);
        // Reaped from now on by tokio's orphan reaper, outside the state lock: a GroupKiller
        // must not signal this id again.
        self.state().gone = true;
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

    /// Returns once the child `pid` has exited, without reaping it: until it is reaped its pid,
    /// and so its group's id, cannot be given to another process.
    pub async fn exited(pid: u32) -> io::Result<()> {
        use tokio::signal::unix::{SignalKind, signal};
        // Listening before each check: an exit after the check still wakes the wait.
        let mut child_signals = signal(SignalKind::child())?;
        while !has_exited(pid)? {
            if child_signals.recv().await.is_none() {
                return Err(io::Error::other("the runtime stopped delivering SIGCHLD"));
            }
        }
        Ok(())
    }

    /// Whether the child `pid` has exited, leaving it unreaped (WNOWAIT).
    fn has_exited(pid: u32) -> io::Result<bool> {
        loop {
            // SAFETY: a zeroed siginfo is a valid output buffer for waitid.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let options = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
            let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) };
            if rc == 0 {
                // SAFETY: waitid filled `info`; si_pid stays 0 while the child runs (WNOHANG).
                return Ok(unsafe { info.si_pid() } != 0);
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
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
}

/// Pauses before each retry of a spawn that failed with ETXTBSY. [retry_text_busy] makes at most
/// `TEXT_BUSY_PAUSES.len() + 1` attempts.
const TEXT_BUSY_PAUSES: [Duration; 2] = [Duration::ZERO, Duration::from_millis(5)];

/// Linux `ETXTBSY` ("Text file busy") on a fresh agent install: the registry installer writes
/// the agent executable inside the host process (raw downloads, in-process tar/zip extraction,
/// `registry/install.rs`, `registry/archive.rs`). Every handle is closed before the file is
/// published by rename, and Rust opens files with `O_CLOEXEC`, but a child that another host
/// thread forked while the file was still open for writing holds a copy of that fd until the
/// child calls exec. If the host execs the published file inside that window, Linux refuses with
/// ETXTBSY. GOAT forks often (agents, probes, terminals), so the window is real, if short.
///
/// The race cannot be closed from inside the host: closing every inherited fd needs a lock that
/// every spawner in the process (tokio, std, other crates) would have to take, and v1
/// (916b5ccc1b2) only avoided it for archives by extracting with `tar`/`unzip` child processes
/// and had the same window for raw downloads. The window ends as soon as the forked child reaches
/// exec (microseconds), so a spawn that fails with ETXTBSY is retried after a yield, then after
/// [TEXT_BUSY_PAUSES]'s short pause, then the error is returned. Any other error is returned at
/// once. Only Linux refuses exec of a file open for writing; elsewhere the first attempt's
/// result is final, so [spawn_retrying_text_busy] applies it on every platform.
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

/// Spawn `command` with [retry_text_busy]. Every spawn of an installed agent binary goes
/// through here: the agent itself ([ChildProcess]), its probes
/// ([crate::probe::support::collect_command], which runs grok skill discovery and the version
/// and model probes) and grok's initialize probe.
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
mod tests {
    use super::*;
    use tokio::io::AsyncBufReadExt;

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

    /// Ported from lane B's goat2-engine-codex/tests/process.rs:152-155 (80fc24dbd9): the host's
    /// UI bearer token is GOAT2_, which the GOAT_ prefix rule does not catch (round 7 part 2.1).
    #[tokio::test]
    async fn the_host_ui_token_is_not_inherited_but_other_host_settings_are() {
        if std::env::var_os("GOAT2_ACP_SCRUB_TEST_CHILD").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "process::tests::the_host_ui_token_is_not_inherited_but_other_host_settings_are",
                    "--test-threads=1",
                ])
                .env("GOAT2_ACP_SCRUB_TEST_CHILD", "1")
                .env("GOAT2_HOST_TOKEN", "ui-secret")
                .env("GOAT2_PASSKEY_BRIDGE_TOKEN", "passkey-secret")
                .env("GOAT2_PASSKEY_BRIDGE_SOCKET", "/tmp/passkey.sock")
                .env("GOAT2_PASSKEY_HELPER", "/tmp/passkey-helper")
                .env("GOAT2_DATA_DIR", "/tmp/live-goat2-data")
                .env("GOAT2_HOST_PORT", "3874")
                .env("GOAT2_APP_OWNER_ID", "live-owner-id")
                .env("GOAT2_FORGE_HELPER_ENTRY", "/app/forge-helper.js")
                .env("ELECTRON_RUN_AS_NODE", "1")
                .env("GOAT2_ACP_PROCESS_TEST_SETTING", "/tmp/parity")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let launch = Launch::new("/bin/sh")
            .arg("-c")
            .arg("echo \"[$GOAT2_HOST_TOKEN][$GOAT2_PASSKEY_BRIDGE_TOKEN][$GOAT2_PASSKEY_BRIDGE_SOCKET][$GOAT2_PASSKEY_HELPER][$GOAT2_DATA_DIR][$GOAT2_HOST_PORT][$GOAT2_APP_OWNER_ID][$GOAT2_FORGE_HELPER_ENTRY][$ELECTRON_RUN_AS_NODE][$GOAT2_ACP_PROCESS_TEST_SETTING]\"")
            .without_host_identity();
        let mut child = ChildProcess::spawn(&launch).unwrap();
        let stdout = child.take_stdout().unwrap();
        let mut line = String::new();
        tokio::io::BufReader::new(stdout)
            .read_line(&mut line)
            .await
            .unwrap();
        assert_eq!(line.trim_end(), "[][][][][][][][][][/tmp/parity]");
        child.shutdown().await;
    }

    /// P2-B fix round 3: the environment a sign-in run checks is the one the child gets.
    #[test]
    fn the_child_environment_is_the_inherited_one_with_removals_and_settings() {
        let host_path = std::env::var("PATH").expect("tests run with a PATH");
        let mut launch = Launch::new("/bin/sh");
        launch.env_set = vec![("MOCK_API_KEY".into(), "set-value".into())];
        let env = launch.child_environment();
        assert!(env.contains(&("PATH".to_owned(), host_path.clone())));
        assert!(env.contains(&("MOCK_API_KEY".to_owned(), "set-value".to_owned())));
        launch.remove_env(["PATH".to_owned()]);
        launch.env_set.push(("MOCK_API_KEY".into(), "newer".into()));
        let env = launch.child_environment();
        assert!(!env.iter().any(|(n, _)| n == "PATH"));
        assert_eq!(
            env.iter()
                .filter(|(n, _)| n == "MOCK_API_KEY")
                .collect::<Vec<_>>(),
            [&("MOCK_API_KEY".to_owned(), "newer".to_owned())]
        );
        launch.remove_env([REMOVE_INHERITED.to_owned()]);
        assert_eq!(
            launch.child_environment(),
            [("MOCK_API_KEY".to_owned(), "newer".to_owned())]
        );
    }

    /// fuck-powershell env-path-vs-PATH-casing: Windows reports the inherited variable as `Path`;
    /// a provider's `PATH` must replace it (one variable whatever its case), a removed `path` must
    /// remove it, and the program is looked up on the PATH the child really gets.
    #[test]
    fn windows_child_environment_has_one_path_whatever_its_case() {
        let inherited = || {
            vec![
                (
                    std::ffi::OsString::from("Path"),
                    std::ffi::OsString::from(r"C:\old"),
                ),
                ("SystemRoot".into(), r"C:\Windows".into()),
            ]
            .into_iter()
        };
        let mut launch = Launch::new("gemini");
        launch.env_set.push(("PATH".into(), r"C:\provider".into()));
        let env = launch.child_environment_from(inherited(), true);
        let paths: Vec<_> = env
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("path"))
            .collect();
        assert_eq!(paths, [&("PATH".to_owned(), r"C:\provider".to_owned())]);
        assert_eq!(
            launch.child_var_with("path", true, |_| Some(r"C:\old".into())),
            Some(r"C:\provider".into())
        );
        // Elsewhere names keep their case, as before.
        assert_eq!(launch.child_environment_from(inherited(), false).len(), 3);

        let mut removed = Launch::new("gemini");
        removed.remove_env(["path".to_owned()]);
        let env = removed.child_environment_from(inherited(), true);
        assert!(!env.iter().any(|(n, _)| n.eq_ignore_ascii_case("path")));
        assert_eq!(
            removed.child_var_with("PATH", true, |_| Some(r"C:\old".into())),
            None
        );
    }

    /// Once the leader is reaped and its group is empty, the pgid can be given to an unrelated
    /// new group (another session's agent). Drop must then send nothing: before this fix a
    /// stopped child's Drop sent kill(-pgid) again, which would kill whatever group the system
    /// had since given that id.
    #[tokio::test]
    async fn a_stopped_group_is_never_signalled_again() {
        let exited = Launch::new("/bin/sh").arg("-c").arg("exit 0");
        let mut child = ChildProcess::spawn(&exited).unwrap();
        child.shutdown().await;
        assert!(
            child.group.lock().unwrap().gone,
            "an exited, reaped group must be marked gone"
        );

        let running = Launch::new("/bin/sh").arg("-c").arg("exec sleep 30");
        let mut child = ChildProcess::spawn(&running).unwrap();
        let summary = child.terminate_group().await;
        assert!(summary.signalled);
        assert!(
            child.group.lock().unwrap().gone,
            "a killed, reaped group must be marked gone"
        );
    }

    /// `sh` starting a background `sleep` that keeps the stdout pipe open, then `leader`;
    /// returns once the descendant runs. Its stdout ends only when every member is dead.
    async fn group_with_descendant(
        leader: &str,
    ) -> (ChildProcess, tokio::io::BufReader<ChildStdout>) {
        let script = format!("sleep 1000 & echo ready; {leader}");
        let mut child = ChildProcess::spawn(&Launch::new("/bin/sh").arg("-c").arg(script)).unwrap();
        let mut stdout = tokio::io::BufReader::new(child.take_stdout().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).await.unwrap();
        assert_eq!(line, "ready\n");
        (child, stdout)
    }

    /// Whether every member of the group closed its stdout (is dead) within a bound.
    async fn group_dies(mut stdout: tokio::io::BufReader<ChildStdout>) -> bool {
        let mut rest = Vec::new();
        let ended = tokio::io::AsyncReadExt::read_to_end(&mut stdout, &mut rest);
        tokio::time::timeout(Duration::from_secs(5), ended)
            .await
            .is_ok()
    }

    /// Pool review of 1500c128bc (P2, finding 2): a kill asked while a wait was in flight, with
    /// the leader already exited, was dropped when that wait reaped the leader, and the
    /// descendants survived. The `exit_observed` seam fixes the order (lane-cc-01 review of
    /// 002fa79609, P2: the earlier version of this test did not): the leader has exited, the
    /// wait has seen it, then the kill is asked, then the wait reaps. The descendant must die.
    #[tokio::test]
    async fn a_kill_while_the_leader_exits_still_kills_the_group() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (mut child, stdout) = group_with_descendant("read _; exit 0").await;
        let pid = child.pid();
        let killer = child.killer();
        let (killed, unreaped) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (seen, zombie) = (Arc::clone(&killed), Arc::clone(&unreaped));
        child.exit_observed = Some(Box::new(move || {
            // SAFETY: a zeroed siginfo is a valid output buffer; WNOWAIT leaves the leader
            // unreaped, WNOHANG only reads its state.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let options = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
            let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) };
            // SAFETY: waitid filled `info` when it returned 0.
            zombie.store(
                rc == 0 && unsafe { info.si_pid() } as u32 == pid,
                Ordering::SeqCst,
            );
            killer.kill();
            seen.store(true, Ordering::SeqCst);
        }));
        drop(child.take_stdin()); // the leader's read ends: it exits
        assert!(child.wait().await.unwrap().success());
        assert!(killed.load(Ordering::SeqCst), "the seam did not run");
        assert!(group_dies(stdout).await, "the descendant survived the kill");
        assert!(
            unreaped.load(Ordering::SeqCst),
            "the leader had exited and was not reaped yet when the kill came"
        );
    }

    /// Pool review of 1500c128bc (P2, finding 3): a cancelled wait left the group marked as
    /// being reaped, so a later kill only recorded itself for a wait that no longer existed.
    #[tokio::test]
    async fn a_kill_after_a_cancelled_wait_kills_the_group() {
        let (mut child, stdout) = group_with_descendant("wait").await;
        tokio::select! {
            biased;
            _ = child.wait() => panic!("the leader still runs"),
            () = std::future::ready(()) => {} // the pending wait is dropped here
        }
        child.killer().kill();
        assert!(group_dies(stdout).await, "the group survived the kill");
        assert!(!child.wait().await.unwrap().success());
    }

    /// execvp's search: a file this process may not execute is skipped, a later runnable one
    /// wins, and when nothing runs the error is EACCES, not ENOENT (final review 9 finding 1).
    #[cfg(unix)]
    #[test]
    fn a_program_that_cannot_run_is_skipped_and_reported_as_denied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let blocked = first.join("fx");
        std::fs::write(&blocked, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o644)).unwrap();
        let only_first = std::env::join_paths([&first]).unwrap();
        let error = resolve_program(Path::new("fx"), Some(&only_first), None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let runs = second.join("fx");
        std::fs::write(&runs, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o755)).unwrap();
        let both = std::env::join_paths([&first, &second]).unwrap();
        assert_eq!(
            resolve_program(Path::new("fx"), Some(&both), None).unwrap(),
            runs
        );
        let none = std::env::join_paths([dir.path().join("c")]).unwrap();
        let error = resolve_program(Path::new("fx"), Some(&none), None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    /// A relative cwd is anchored at the host's once, and the result is absolute, for a program
    /// with a separator and for a relative PATH entry (ported from ES, 55fe96de6c8).
    #[test]
    fn resolve_relative_cwd_and_program() {
        use std::os::unix::fs::PermissionsExt;
        let cwd = PathBuf::from(format!(
            "../../target/resolve-relative-acp-{}",
            std::process::id()
        ));
        let root = std::env::current_dir().unwrap().join(&cwd);
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let agent = root.join("bin/agent");
        std::fs::write(&agent, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let searched = resolve_program(Path::new("agent"), Some("bin".as_ref()), Some(&cwd));
        let explicit = resolve_program(Path::new("./bin/agent"), None, Some(&cwd));
        // An empty PATH entry is the child's cwd, here the relative `<cwd>/bin`.
        let empty_entry = resolve_program(
            Path::new("agent"),
            Some(":".as_ref()),
            Some(&cwd.join("bin")),
        );
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(searched.unwrap(), agent);
        assert_eq!(explicit.unwrap(), root.join("./bin/agent"));
        assert_eq!(empty_entry.unwrap(), agent);
    }

    /// A search directory this process cannot search is EACCES, as execvp reports it.
    #[test]
    fn resolve_denied_search_directory() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no arguments and no side effects.
        if unsafe { libc::geteuid() } == 0 {
            return; // root searches any directory
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("resolve-permission-acp-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("agent"), b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(root.join("agent"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = resolve_program(Path::new("agent"), Some(root.as_os_str()), None);
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn resolve_search_skips_denied_and_reports_missing() {
        use std::os::unix::fs::PermissionsExt;
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("resolve-acp-{}", std::process::id()));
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
        let both = std::env::join_paths([&first, &second]).unwrap();
        let denied_result = resolve_program(Path::new("agent"), Some(&denied), None);
        let both_result = resolve_program(Path::new("agent"), Some(&both), None);
        let missing_result = resolve_program(Path::new("missing"), Some(&both), None);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(
            denied_result.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(both_result.unwrap(), runs);
        assert_eq!(missing_result.unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    /// The agent still runs `nice` lower than the host after the priority moved out of
    /// `pre_exec` (which forced fork+exec; see the module docs).
    #[cfg(unix)]
    #[tokio::test]
    async fn the_agent_runs_at_the_lowered_priority() {
        let launch = Launch::new("/bin/sh").arg("-c").arg("exec sleep 30");
        let mut child = ChildProcess::spawn(&launch).unwrap();
        let expected = unix::target_priority(launch.nice);
        // SAFETY: plain syscall reading our own child's priority.
        let got = unsafe { libc::getpriority(libc::PRIO_PROCESS, child.pid() as libc::id_t) };
        child.terminate_group().await;
        assert_eq!(got, expected);
        assert!(expected > 0 || launch.nice == 0);
    }
}

#[cfg(all(test, unix))]
mod spawn_error_detail_tests {
    use super::*;

    // goat2_engine_spawn_path: a bare program found on no PATH entry says which PATH was
    // searched; a program named by path keeps the OS error as is.
    #[tokio::test]
    async fn a_missing_bare_program_names_the_path_it_searched() {
        let empty =
            std::env::temp_dir().join(format!("goat2-spawn-detail-acp-{}", std::process::id()));
        struct RemoveOnDrop(PathBuf);
        impl Drop for RemoveOnDrop {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        std::fs::create_dir_all(&empty).unwrap();
        let _cleanup = RemoveOnDrop(empty.clone());
        let mut own_path = Launch::new("goat2-missing-agent");
        own_path
            .env_set
            .push(("PATH".into(), empty.clone().into_os_string()));
        let error = ChildProcess::spawn(&own_path)
            .err()
            .expect("nothing to spawn");
        let detail = own_path.spawn_error_detail(&error);
        assert!(
            detail.starts_with(
                "not found on the provider's PATH setting; set the provider's binary path"
            ),
            "{detail}"
        );
        let inherited = Launch::new("goat2-missing-agent");
        let detail = inherited.spawn_error_detail(&error);
        assert!(
            detail.starts_with("not found on this GOAT server's PATH;"),
            "{detail}"
        );
        let named = Launch::new(empty.join("goat2-missing-agent"));
        let error = ChildProcess::spawn(&named).err().expect("nothing to spawn");
        assert_eq!(named.spawn_error_detail(&error), error.to_string());

        // Found on PATH but its interpreter is missing: ENOENT from the exec, not from the
        // search, so the PATH is not blamed.
        use std::os::unix::fs::PermissionsExt;
        let script = empty.join("goat2-bad-interpreter");
        std::fs::write(
            &script,
            b"#!/goat2/missing/interpreter
",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut found = Launch::new("goat2-bad-interpreter");
        found
            .env_set
            .push(("PATH".into(), empty.clone().into_os_string()));
        let error = ChildProcess::spawn(&found)
            .err()
            .expect("the interpreter is missing");
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
        assert_eq!(found.spawn_error_detail(&error), error.to_string());

        // A working folder that is gone is named before anything spawns, never blamed on PATH.
        let mut gone = Launch::new("goat2-bad-interpreter");
        gone.env_set
            .push(("PATH".into(), empty.clone().into_os_string()));
        gone.cwd = Some(empty.join("gone"));
        let error = ChildProcess::spawn(&gone)
            .err()
            .expect("the folder is gone");
        let detail = gone.spawn_error_detail(&error);
        let expected = format!(
            "the working folder {} cannot be used on this machine:",
            empty.join("gone").display()
        );
        assert!(detail.starts_with(&expected), "{detail}");
        // The engine's message writes a home folder as ~, in the working folder too.
        let homes = vec![empty.display().to_string()];
        let message = gone.spawn_error_message(&error, &homes);
        let expected = "goat2-bad-interpreter: the working folder ~/gone cannot be used";
        assert!(message.starts_with(expected), "{message}");
        assert!(!message.contains(&homes[0]), "{message}");
    }
}

#[cfg(test)]
mod env_scrub_tests {
    use super::*;

    #[test]
    fn child_environment_scrubs_host_secrets_mcp_auth_and_unrelated_provider_keys_across_os() {
        let launch = Launch::new("agent")
            .without_host_identity()
            .without_unrelated_provider_credentials(&["XAI_API_KEY"]);
        let inherited = [
            ("GOAT2_GATEWAY_URL", "https://gw.internal"),
            ("goat2_gateway_key", "gw-secret"),
            ("GOAT2_CUSTOM_TOKEN", "tok-secret"),
            ("pen_invite_secret", "pen-secret"),
            ("MCP_LINEAR_TOKEN", "mcp-secret"),
            ("goat_mcp_token", "goat-mcp-secret"),
            ("ANTHROPIC_API_KEY", "sk-ant-secret"),
            ("OPENAI_API_KEY", "sk-openai-secret"),
            ("XAI_API_KEY", "xai-own-auth"),
            ("PATH", "/usr/bin"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));

        for windows in [false, true] {
            let env = launch.child_environment_from(inherited.clone(), windows);
            let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
            assert!(!names.contains(&"GOAT2_GATEWAY_URL"), "windows={windows}");
            assert!(!names.contains(&"goat2_gateway_key"), "windows={windows}");
            assert!(!names.contains(&"GOAT2_CUSTOM_TOKEN"), "windows={windows}");
            assert!(!names.contains(&"pen_invite_secret"), "windows={windows}");
            assert!(!names.contains(&"MCP_LINEAR_TOKEN"), "windows={windows}");
            assert!(!names.contains(&"ANTHROPIC_API_KEY"), "windows={windows}");
            assert!(!names.contains(&"OPENAI_API_KEY"), "windows={windows}");
            assert!(!names.contains(&"goat_mcp_token"), "windows={windows}");
            assert!(names.contains(&"XAI_API_KEY"), "windows={windows}");
            assert!(names.contains(&"PATH"), "windows={windows}");
        }
    }
}
