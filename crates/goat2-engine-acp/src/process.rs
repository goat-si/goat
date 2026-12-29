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

mod group;
mod launch;
mod resolve;
mod text_busy;

#[cfg(test)]
mod env_scrub_tests;
#[cfg(all(test, unix))]
mod spawn_error_detail_tests;
#[cfg(all(test, unix))]
mod tests;

use std::io;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_engine_api::spawn_guard::ProcessTree;
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::stderr::StderrTail;
use group::GroupState;
#[cfg(unix)]
use group::unix;

pub use group::{ExitSummary, GroupKiller};
pub use launch::{Launch, REMOVE_INHERITED};
pub use resolve::{resolve_launch, resolve_program};

pub(crate) use launch::same_env_name;
pub(crate) use text_busy::spawn_retrying_text_busy;
#[cfg(all(test, unix))]
pub(crate) use text_busy::text_busy_seam;
#[cfg(unix)]
pub(crate) use unix::exited as exited_unreaped;

/// Called with each stderr line, without its line ending.
pub type StderrHook = Arc<dyn Fn(&str) + Send + Sync>;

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
            !launch.inherits_nothing(),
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
        launch.apply_environment(&mut command);
        goat2_engine_api::node_inspector::remove_inspector_node_options(
            command.as_std_mut(),
            !launch.inherits_nothing(),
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

    /// Sum of the resident memory of every live member of the group, in bytes. 0 when the group
    /// is gone. Uses `/bin/ps -A -o pgid=,rss=` (KiB on macOS and Linux).
    pub fn group_rss_bytes(&self) -> io::Result<u64> {
        group_rss_bytes_of(self.pid)
    }
}

/// [ChildProcess::group_rss_bytes] for a process group id held elsewhere.
#[cfg(unix)]
pub fn group_rss_bytes_of(pgid: u32) -> io::Result<u64> {
    // std output()'s stdio, spawned under the host's spawn lock (goat2_engine_api::spawn_guard);
    // the wait runs outside it.
    let mut ps = std::process::Command::new("/bin/ps");
    ps.args(["-A", "-o", "pgid=,rss="])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = goat2_engine_api::spawn_guard::spawn_locked(|| ps.spawn())?.wait_with_output()?;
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

/// [ChildProcess::group_rss_bytes] for a process group id held elsewhere.
#[cfg(not(unix))]
pub fn group_rss_bytes_of(_pgid: u32) -> io::Result<u64> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "group memory is measured on unix only",
    ))
}
