//! Descriptor-bound Git execution for managed bare repositories (P0-4).
//!
//! On Unix, every Git command inside `ensure_managed_bare_repo` (`git init --bare`, `git config`,
//! `git remote`, `git fetch`, `git remote set-head`, `git ls-remote`, `git update-ref`, etc.) is
//! spawned via `posix_spawn` + `posix_spawn_file_actions_addfchdir_np` bound directly to the
//! verified directory descriptor (`dir_fd`) with `GIT_DIR=.`, wrapped inside
//! `goat2_engine_api::spawn_guard::{create_locked, spawn_locked}`.
//!
//! Because the kernel performs `fchdir(dir_fd)` before `execve` and Git opens `.`, concurrent
//! renames or symlink swaps on any ancestor directory cannot redirect Git to another folder.

use std::path::Path;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use super::ManagedRepoError;
#[cfg(not(unix))]
use crate::worktree::git::GitOptions;
use crate::worktree::git::{Git, LineSink};
#[cfg(unix)]
use goat2_host_kit::fenced_start::{NEVER_RAN, find_for_work, never_ran, sign_in_hint_for};

/// Result of a descriptor-bound Git invocation.
pub(super) struct PinnedGitOutput {
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: String,
    pub(super) stdout_truncated: bool,
    pub(super) stderr: String,
}

impl PinnedGitOutput {
    pub(super) fn success(&self) -> bool {
        self.exit_code == Some(0)
    }

    pub(super) fn ok_stdout(&self) -> &str {
        if self.success() {
            self.stdout.trim()
        } else {
            ""
        }
    }
}

/// Target directory handle for descriptor-bound Git execution.
pub(super) struct PinnedGitTarget<'a> {
    pub(super) git: &'a Git,
    #[cfg(unix)]
    pub(super) dir_fd: &'a std::os::fd::OwnedFd,
    pub(super) display_path: &'a Path,
    /// When true, sets `GIT_DIR=.` so bare-repo commands operate strictly on the `fchdir`'d fd.
    pub(super) set_git_dir_dot: bool,
    /// Held until `waitpid` confirms the spawned child has exited (even after timeout/cancel or
    /// early future drop), keeping repository locks and staging directories alive until exit (R6 P1-2).
    pub(super) hold_until_exit: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
}

#[cfg(unix)]
fn spawn_pinned_child(
    target: &PinnedGitTarget<'_>,
    args: &[&str],
    extra_env: &[(String, String)],
    isolate_config: bool,
) -> Result<(libc::pid_t, std::io::PipeReader, std::io::PipeReader), ManagedRepoError> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    use goat2_engine_api::spawn_guard::{create_locked, spawn_locked};

    let program = target.git.program();
    let candidates = resolve_program_candidates(program)?;
    let nul = |_| ManagedRepoError::InvalidInput("NUL byte in Git argument or env.".into());
    let mut argv = Vec::with_capacity(args.len() + 1);
    argv.push(CString::new(program.as_os_str().as_bytes()).map_err(nul)?);
    for arg in args {
        argv.push(CString::new(arg.as_bytes()).map_err(nul)?);
    }

    let env_pairs = build_pinned_env(target.set_git_dir_dot, isolate_config, extra_env);
    let mut env_c = Vec::with_capacity(env_pairs.len());
    for (k, v) in env_pairs {
        let mut pair = k.into_vec();
        pair.push(b'=');
        pair.extend(v.into_vec());
        env_c.push(CString::new(pair).map_err(nul)?);
    }

    let argv_ptrs: Vec<*mut libc::c_char> = argv
        .iter()
        .map(|s| s.as_ptr().cast_mut())
        .chain([std::ptr::null_mut()])
        .collect();
    let env_ptrs: Vec<*mut libc::c_char> = env_c
        .iter()
        .map(|s| s.as_ptr().cast_mut())
        .chain([std::ptr::null_mut()])
        .collect();

    let addfchdir = resolve_addfchdir_np().ok_or_else(|| {
        ManagedRepoError::UnsafePath(
            "Platform lacks posix_spawn_file_actions_addfchdir_np for descriptor-bound Git.".into(),
        )
    })?;

    let (stdout_r, stdout_w) = create_locked(std::io::pipe)
        .map_err(|e| ManagedRepoError::Fetch(format!("Could not create git stdout pipe: {e}")))?;
    let (stderr_r, stderr_w) = create_locked(std::io::pipe)
        .map_err(|e| ManagedRepoError::Fetch(format!("Could not create git stderr pipe: {e}")))?;

    let mut pid: libc::pid_t = 0;
    let mut last_rc = libc::ENOENT;
    for candidate in &candidates {
        let path_c = CString::new(candidate.as_os_str().as_bytes()).map_err(nul)?;
        // SAFETY: actions/attr are initialized before use and destroyed after; pointers and pipes
        // stay live across `posix_spawn`.
        let rc = unsafe {
            let mut actions: libc::posix_spawn_file_actions_t = std::mem::zeroed();
            let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
            let mut defaults: libc::sigset_t = std::mem::zeroed();
            let mut step_rc = libc::posix_spawn_file_actions_init(&mut actions);
            if step_rc == 0 {
                step_rc = libc::posix_spawnattr_init(&mut attr);
                if step_rc == 0 {
                    libc::sigemptyset(&mut defaults);
                    libc::sigaddset(&mut defaults, libc::SIGPIPE);
                    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
                    let mut flags = libc::POSIX_SPAWN_SETPGROUP | libc::POSIX_SPAWN_SETSIGDEF;
                    #[cfg(target_os = "macos")]
                    {
                        flags |= libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
                    }
                    step_rc = [
                        libc::posix_spawn_file_actions_addopen(
                            &mut actions,
                            0,
                            c"/dev/null".as_ptr(),
                            libc::O_RDONLY,
                            0,
                        ),
                        libc::posix_spawn_file_actions_adddup2(
                            &mut actions,
                            stdout_w.as_raw_fd(),
                            1,
                        ),
                        libc::posix_spawn_file_actions_adddup2(
                            &mut actions,
                            stderr_w.as_raw_fd(),
                            2,
                        ),
                        addfchdir(&mut actions, target.dir_fd.as_raw_fd()),
                        libc::posix_spawnattr_setpgroup(&mut attr, 0),
                        libc::posix_spawnattr_setsigdefault(&mut attr, &defaults),
                        libc::posix_spawnattr_setflags(&mut attr, flags as _),
                    ]
                    .into_iter()
                    .find(|&r| r != 0)
                    .unwrap_or_else(|| {
                        spawn_locked(|| {
                            libc::posix_spawn(
                                &mut pid,
                                path_c.as_ptr(),
                                &actions,
                                &attr,
                                argv_ptrs.as_ptr(),
                                env_ptrs.as_ptr(),
                            )
                        })
                    });
                    libc::posix_spawnattr_destroy(&mut attr);
                }
                libc::posix_spawn_file_actions_destroy(&mut actions);
            }
            step_rc
        };
        last_rc = rc;
        if rc == 0 || (rc != libc::ENOENT && rc != libc::EACCES && rc != libc::ENOTDIR) {
            break;
        }
    }
    drop(stdout_w);
    drop(stderr_w);

    if last_rc != 0 {
        return Err(ManagedRepoError::Fetch(format!(
            "Failed to spawn descriptor-bound git: {}",
            std::io::Error::from_raw_os_error(last_rc)
        )));
    }
    Ok((pid, stdout_r, stderr_r))
}

#[cfg(unix)]
fn not_started(error: std::io::Error) -> ManagedRepoError {
    goat2_host_kit::fenced_start::log_refusal("git", &error);
    ManagedRepoError::Fetch(format!("Failed to spawn descriptor-bound git: {error}"))
}

/// A git that nobody waits for yet. When its caller has gone meanwhile, dropping this ends it, and only then what it holds.
#[cfg(unix)]
struct Unclaimed<H>(Option<(std::process::Child, H)>);

#[cfg(unix)]
impl<H> Unclaimed<H> {
    fn claim(mut self) -> Option<std::process::Child> {
        self.0.take().map(|(child, _)| child)
    }
}

#[cfg(unix)]
impl<H> Drop for Unclaimed<H> {
    fn drop(&mut self) {
        if let Some((mut child, hold)) = self.0.take() {
            goat2_engine_api::GroupGuard::new(Some(child.id())).kill_now();
            let _ = child.wait();
            drop(hold);
        }
    }
}

/// [spawn_pinned_child] behind the Vault fence. The launcher enters the open folder itself, and the child is the caller's to
/// reap, as there.
#[cfg(unix)]
async fn spawn_fenced_child(
    request: goat2_engine_api::vault_fence::FenceRequest,
    program: &Path,
    target: &PinnedGitTarget<'_>,
    args: &[&str],
    extra_env: &[(String, String)],
    isolate_config: bool,
) -> std::io::Result<(libc::pid_t, std::io::PipeReader, std::io::PipeReader)> {
    use goat2_engine_api::vault_fence::FencedCommand;
    use std::os::fd::OwnedFd;

    let mut command = FencedCommand::in_folder(request, program, target.dir_fd)?.args(args);
    command.as_std_mut().env_clear().envs(build_pinned_env(
        target.set_git_dir_dot,
        isolate_config,
        extra_env,
    ));
    let hold = target.hold_until_exit.clone();
    let child = tokio::task::spawn_blocking(move || {
        let child = command.spawn_std()?.confirm_blocking()?;
        std::io::Result::Ok(Unclaimed(Some((child, hold))))
    });
    let mut child = (child.await.map_err(std::io::Error::other)??)
        .claim()
        .ok_or_else(|| std::io::Error::other("git was claimed twice"))?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        goat2_engine_api::GroupGuard::new(Some(child.id())).kill_now();
        let _ = child.wait();
        return Err(std::io::Error::other("git started without its pipes"));
    };
    let pid = libc::pid_t::try_from(child.id()).map_err(std::io::Error::other)?;
    Ok((
        pid,
        OwnedFd::from(stdout).into(),
        OwnedFd::from(stderr).into(),
    ))
}

#[cfg(unix)]
fn waitpid_reap_blocking(pid: libc::pid_t) -> Option<i32> {
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: reaping our own unreaped child pid.
        let r = unsafe { libc::waitpid(pid, &mut status, 0) };
        if r < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return None;
        }
        return libc::WIFEXITED(status).then(|| libc::WEXITSTATUS(status));
    }
}

#[cfg(unix)]
/// Owns an unreaped child process group backed by an already-running per-child blocking waiter
/// thread (`wait_task`). The waiter thread holds `hold_until_exit` (repository locks + staging
/// cleanup guard) from spawn time and releases it ONLY AFTER `waitpid` confirms kernel exit.
///
/// Therefore:
/// - `GroupGuard` is NEVER armed after `waitpid` reaps the leader (R4 P1-3).
/// - The async Tokio worker thread is NEVER blocked by `waitpid` (R5 P1-2).
/// - Early drop / cancellation NEVER spawns a new thread (`Drop` only calls `kill_now()` and
///   drops `reap_cmd_tx`, infallibly releasing the already-running waiter to reap and then drop
///   `hold_until_exit`) (R6 P1-2 / R7 P1-2).
struct PinnedGroupReaper {
    guard: goat2_engine_api::GroupGuard,
    reap_cmd_tx: Option<std::sync::mpsc::SyncSender<()>>,
    reaped_rx: Option<tokio::sync::oneshot::Receiver<Option<i32>>>,
    reaped: bool,
}

#[cfg(unix)]
impl PinnedGroupReaper {
    fn new(
        pid: libc::pid_t,
        reap_cmd_tx: std::sync::mpsc::SyncSender<()>,
        reaped_rx: tokio::sync::oneshot::Receiver<Option<i32>>,
    ) -> Self {
        Self {
            guard: goat2_engine_api::GroupGuard::new(Some(pid as u32)),
            reap_cmd_tx: Some(reap_cmd_tx),
            reaped_rx: Some(reaped_rx),
            reaped: false,
        }
    }

    /// Kills the still-unreaped process group, disarms `GroupGuard`, and notifies the already-
    /// running waiter thread to reap `pid` (and then drop `hold_until_exit`), awaiting the result
    /// within a bounded 2s caller budget.
    async fn kill_and_reap_bounded(&mut self) -> Option<i32> {
        self.guard.kill_now();
        if self.reaped {
            return None;
        }
        self.reaped = true;
        if let Some(tx) = self.reap_cmd_tx.take() {
            let _ = tx.send(());
        }
        let rx = self.reaped_rx.take()?;
        tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
    }

    /// Disarms `GroupGuard` and notifies the already-running waiter thread to reap the
    /// `waitid(WNOWAIT)`-confirmed leader off the async worker thread.
    async fn disarm_and_reap(&mut self) -> Option<i32> {
        self.guard.disarm();
        if self.reaped {
            return None;
        }
        self.reaped = true;
        if let Some(tx) = self.reap_cmd_tx.take() {
            let _ = tx.send(());
        }
        let rx = self.reaped_rx.take()?;
        rx.await.ok().flatten()
    }
}

#[cfg(unix)]
impl Drop for PinnedGroupReaper {
    fn drop(&mut self) {
        if !self.reaped {
            self.guard.kill_now();
            self.reaped = true;
            // Dropping `reap_cmd_tx` infallibly unblocks the already-running `wait_task` (zero
            // thread spawn at drop time) so it reaps `pid` and drops `hold_until_exit` afterwards.
            self.reap_cmd_tx.take();
        }
    }
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)] // reason: mirrors Git::run options for descriptor-bound spawn
pub(super) async fn run_pinned_git(
    target: &PinnedGitTarget<'_>,
    args: &[&str],
    extra_env: &[(String, String)],
    isolate_config: bool,
    timeout: Duration,
    stall: Option<Duration>,
    on_line: Option<LineSink<'_>>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<PinnedGitOutput, ManagedRepoError> {
    use std::io::Read;

    if cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Err(ManagedRepoError::Stopped(
            "Managed repository bootstrap stopped.".into(),
        ));
    }

    let found = find_for_work(
        target.git.program(),
        target.display_path,
        &[target.display_path],
    )
    .await
    .map_err(not_started)?;
    let is_fenced = found.fence.is_some();
    let (pid, stdout_r, stderr_r) = match found.fence {
        None => spawn_pinned_child(target, args, extra_env, isolate_config)?,
        Some(request) => spawn_fenced_child(
            request,
            &found.path,
            target,
            args,
            extra_env,
            isolate_config,
        )
        .await
        .map_err(not_started)?,
    };

    // Start the per-child blocking waiter/reaper thread immediately while owning `hold_until_exit`:
    // Phase 1 waits with `waitid(P_PID, ..., WEXITED | WNOWAIT)` (keeping PID/PGID pinned);
    // Phase 2 waits for `reap_cmd_rx` (signal or drop), calls `waitpid`, and ONLY THEN drops
    // `_held` (guaranteeing locks/staging outlive the child with zero drop-time thread spawns).
    let (exited_tx, exited_rx) = tokio::sync::oneshot::channel::<bool>();
    let (reap_cmd_tx, reap_cmd_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let (reaped_tx, reaped_rx) = tokio::sync::oneshot::channel::<Option<i32>>();
    let held_for_waiter = target.hold_until_exit.clone();
    let _waiter_task = tokio::task::spawn_blocking(move || {
        let _held = held_for_waiter;
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let exited_ok = loop {
            // SAFETY: waiting on our own unreaped child pid without reaping it yet.
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if r < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break false;
            }
            break true;
        };
        let _ = exited_tx.send(exited_ok);
        // Wait for caller to finish drain / kill_now / disarm (or drop on early abort).
        let _ = reap_cmd_rx.recv();
        let code = waitpid_reap_blocking(pid);
        drop(_held);
        let _ = reaped_tx.send(code);
    });

    let mut reaper = PinnedGroupReaper::new(pid, reap_cmd_tx, reaped_rx);
    let (err_tx, mut err_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    let stdout_task = tokio::task::spawn_blocking(move || {
        let mut reader = stdout_r;
        let mut out = Vec::new();
        let mut truncated = false;
        let mut buf = [0u8; 4096];
        const CAP: usize = 1 << 20;
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let take = n.min(CAP.saturating_sub(out.len()));
            if take < n {
                truncated = true;
            }
            out.extend_from_slice(&buf[..take]);
        }
        (out, truncated)
    });
    let stderr_task = tokio::task::spawn_blocking(move || {
        let mut reader = stderr_r;
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            if err_tx.blocking_send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + timeout;
    let mut last_activity = Instant::now();
    let mut stderr_bytes = Vec::new();
    let mut partial = String::new();
    const STDERR_CAP: usize = 256 * 1024;
    let mut wait_pin = std::pin::pin!(exited_rx);
    let mut err_closed = false;

    loop {
        let now = Instant::now();
        if now >= deadline {
            reaper.kill_and_reap_bounded().await;
            return Err(ManagedRepoError::Fetch(format!(
                "git timed out in {}",
                target.display_path.display()
            )));
        }
        let mut sleep_for = deadline.saturating_duration_since(now);
        if let Some(stall_limit) = stall {
            let stall_at = last_activity + stall_limit;
            if now >= stall_at {
                reaper.kill_and_reap_bounded().await;
                return Err(ManagedRepoError::Fetch(format!(
                    "git stalled in {}",
                    target.display_path.display()
                )));
            }
            sleep_for = sleep_for.min(stall_at.saturating_duration_since(now));
        }

        tokio::select! {
            biased;
            () = super::stop_signal(cancel.clone()) => {
                reaper.kill_and_reap_bounded().await;
                return Err(ManagedRepoError::Stopped("Managed repository bootstrap stopped.".into()));
            }
            res = &mut wait_pin => {
                // R5 P1-2: explicitly check waitid/join result before assuming termination.
                if res.ok() != Some(true) {
                    reaper.kill_and_reap_bounded().await;
                    return Err(ManagedRepoError::Fetch(format!(
                        "Failed waiting for git in {}",
                        target.display_path.display()
                    )));
                }
                // Leader terminated and stays unreaped (`WNOWAIT`) until drain finishes (R4 P1-3).
                break;
            }
            chunk = err_rx.recv(), if !err_closed => {
                match chunk {
                    Some(bytes) => {
                        last_activity = Instant::now();
                        append_tail(&mut stderr_bytes, &bytes, STDERR_CAP);
                        if let Some(sink) = on_line {
                            emit_redacted_lines(&mut partial, &bytes, sink);
                        }
                    }
                    None => err_closed = true,
                }
            }
            () = tokio::time::sleep(sleep_for) => {}
        }
    }

    // Drain remaining buffered stderr and stdout within a single bounded budget while the leader
    // zombie keeps the PGID pinned in the kernel (R4 P1-3).
    let drain_budget =
        Duration::from_secs(2).min(deadline.saturating_duration_since(Instant::now()));
    let drain_deadline = Instant::now() + drain_budget;
    let mut drain_timed_out = false;
    if !err_closed {
        loop {
            let rem = drain_deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                drain_timed_out = true;
                break;
            }
            tokio::select! {
                biased;
                () = super::stop_signal(cancel.clone()) => {
                    drop(err_rx);
                    reaper.kill_and_reap_bounded().await;
                    return Err(ManagedRepoError::Stopped(
                        "Managed repository bootstrap stopped.".into(),
                    ));
                }
                chunk = err_rx.recv() => match chunk {
                    Some(bytes) => {
                        append_tail(&mut stderr_bytes, &bytes, STDERR_CAP);
                        if let Some(sink) = on_line {
                            emit_redacted_lines(&mut partial, &bytes, sink);
                        }
                    }
                    None => {
                        err_closed = true;
                        break;
                    }
                },
                () = tokio::time::sleep(rem) => {
                    drain_timed_out = true;
                    break;
                }
            }
        }
    }
    drop(err_rx);
    if let Some(sink) = on_line
        && !partial.trim().is_empty()
    {
        sink(&crate::worktree::redact::redact_log_text(partial.trim()));
    }
    let rem_stdout = drain_deadline.saturating_duration_since(Instant::now());
    let (stdout_bytes, stdout_truncated) = tokio::select! {
        biased;
        () = super::stop_signal(cancel.clone()) => {
            reaper.kill_and_reap_bounded().await;
            return Err(ManagedRepoError::Stopped(
                "Managed repository bootstrap stopped.".into(),
            ));
        }
        res = tokio::time::timeout(rem_stdout, stdout_task) => match res {
            Ok(Ok(pair)) => pair,
            _ => {
                drain_timed_out = true;
                (Vec::new(), true)
            }
        }
    };
    let exit_code = if drain_timed_out || !err_closed {
        // Kill the still-pinned process group before reaping off-worker, then join stderr boundedly.
        let code = reaper.kill_and_reap_bounded().await;
        let _ = tokio::time::timeout(Duration::from_millis(500), stderr_task).await;
        code
    } else if tokio::time::timeout(Duration::from_millis(500), stderr_task)
        .await
        .is_err()
    {
        reaper.kill_and_reap_bounded().await
    } else {
        reaper.disarm_and_reap().await
    };

    if never_ran(is_fenced, exit_code) {
        return Err(ManagedRepoError::Fetch(NEVER_RAN.into()));
    }
    let stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let mut stderr =
        crate::worktree::redact::redact_log_text(&String::from_utf8_lossy(&stderr_bytes));
    stderr.push_str(sign_in_hint_for(is_fenced, &stderr));
    Ok(PinnedGitOutput {
        exit_code,
        stdout,
        stdout_truncated,
        stderr,
    })
}

#[cfg(not(unix))]
#[allow(clippy::too_many_arguments)] // reason: matches Unix run_pinned_git signature
pub(super) async fn run_pinned_git(
    target: &PinnedGitTarget<'_>,
    args: &[&str],
    extra_env: &[(String, String)],
    isolate_config: bool,
    timeout: Duration,
    stall: Option<Duration>,
    on_line: Option<LineSink<'_>>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<PinnedGitOutput, ManagedRepoError> {
    let git = if target.set_git_dir_dot {
        target.git.for_bare_repo(target.display_path)
    } else {
        target.git.clone()
    };
    let run = git.run(
        super::OP,
        target.display_path,
        args,
        GitOptions {
            env: extra_env.to_vec(),
            allow_non_zero_exit: true,
            stall,
            timeout: Some(timeout),
            on_line,
            isolate_git_config: isolate_config,
            scrub_host_env: true,
            hold_until_exit: target.hold_until_exit.clone(),
            ..Default::default()
        },
    );
    let out = tokio::select! {
        biased;
        () = super::stop_signal(cancel) => {
            return Err(ManagedRepoError::Stopped("Managed repository bootstrap stopped.".into()));
        }
        res = run => res.map_err(|e| ManagedRepoError::Fetch(e.detail))?,
    };
    Ok(PinnedGitOutput {
        exit_code: out.exit_code,
        stdout: out.stdout,
        stdout_truncated: out.stdout_truncated || out.stdout_unfinished,
        stderr: out.stderr,
    })
}

#[cfg(unix)]
fn append_tail(buf: &mut Vec<u8>, chunk: &[u8], cap: usize) {
    if chunk.len() >= cap {
        buf.clear();
        buf.extend_from_slice(&chunk[chunk.len() - cap..]);
    } else {
        let total = buf.len() + chunk.len();
        if total > cap {
            buf.drain(..total - cap);
        }
        buf.extend_from_slice(chunk);
    }
}

#[cfg(unix)]
pub(super) fn emit_redacted_lines(partial: &mut String, bytes: &[u8], sink: LineSink<'_>) {
    const MAX_PARTIAL_BYTES: usize = 64 * 1024;
    partial.push_str(&String::from_utf8_lossy(bytes));
    while let Some(pos) = partial.find(['\n', '\r']) {
        let line = partial[..pos].trim().to_owned();
        partial.drain(..=pos);
        if !line.is_empty() {
            sink(&crate::worktree::redact::redact_log_text(&line));
        }
    }
    if partial.len() > MAX_PARTIAL_BYTES {
        let mut cut = partial.len() - MAX_PARTIAL_BYTES;
        while cut < partial.len() && !partial.is_char_boundary(cut) {
            cut += 1;
        }
        partial.drain(..cut);
    }
}

#[cfg(unix)]
fn build_pinned_env(
    set_git_dir_dot: bool,
    isolate_config: bool,
    extra_env: &[(String, String)],
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    build_pinned_env_from(
        std::env::vars_os(),
        set_git_dir_dot,
        isolate_config,
        extra_env,
    )
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn build_pinned_env_from(
    inherited: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    set_git_dir_dot: bool,
    isolate_config: bool,
    extra_env: &[(String, String)],
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    use std::ffi::OsString;

    let strip_keys = [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_QUARANTINE_PATH",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_OPTIONAL_LOCKS",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "NODE_OPTIONS",
    ];
    let mut env: Vec<(OsString, OsString)> = inherited
        .into_iter()
        .filter(|(k, _)| {
            let s = k.to_string_lossy();
            !strip_keys.iter().any(|bad| s.eq_ignore_ascii_case(bad))
                && !goat2_engine_api::process::is_child_tool_scrubbed_env_key(&s)
                && !s.starts_with("GIT_CONFIG_KEY_")
                && !s.starts_with("GIT_CONFIG_VALUE_")
                && !extra_env
                    .iter()
                    .any(|(ek, _)| s.eq_ignore_ascii_case(ek.as_str()))
        })
        .collect();
    env.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
    if set_git_dir_dot {
        env.push(("GIT_DIR".into(), ".".into()));
    }
    if !isolate_config {
        // Baseline server hardening for non-network commands (init, config, remote, update-ref).
        let base = [
            ("safe.bareRepository", "explicit"),
            ("maintenance.auto", "false"),
            ("gc.auto", "0"),
            ("protocol.ext.allow", "never"),
            ("protocol.fd.allow", "never"),
        ];
        env.push(("GIT_CONFIG_COUNT".into(), base.len().to_string().into()));
        for (idx, (k, v)) in base.into_iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{idx}").into(), k.into()));
            env.push((format!("GIT_CONFIG_VALUE_{idx}").into(), v.into()));
        }
    }
    for (k, v) in extra_env {
        env.push((k.into(), v.into()));
    }
    env
}

#[cfg(unix)]
fn resolve_program_candidates(program: &Path) -> Result<Vec<std::path::PathBuf>, ManagedRepoError> {
    if program.components().count() > 1 || program.is_absolute() {
        return Ok(vec![program.to_path_buf()]);
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let candidates: Vec<std::path::PathBuf> = std::env::split_paths(&path_var)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(program))
        .collect();
    if candidates.is_empty() {
        return Err(ManagedRepoError::Fetch(format!(
            "Could not locate `{}` on PATH.",
            program.display()
        )));
    }
    Ok(candidates)
}

#[cfg(unix)]
type AddFchdirFn =
    unsafe extern "C" fn(*mut libc::posix_spawn_file_actions_t, libc::c_int) -> libc::c_int;

#[cfg(target_os = "macos")]
fn resolve_addfchdir_np() -> Option<AddFchdirFn> {
    Some(libc::posix_spawn_file_actions_addfchdir_np)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn resolve_addfchdir_np() -> Option<AddFchdirFn> {
    static SYM: std::sync::OnceLock<Option<AddFchdirFn>> = std::sync::OnceLock::new();
    *SYM.get_or_init(|| {
        // SAFETY: `RTLD_DEFAULT` and a static NUL-terminated symbol name are valid inputs to
        // `dlsym`; glibc 2.29+ exports `posix_spawn_file_actions_addfchdir_np` with `AddFchdirFn`.
        unsafe {
            let ptr = libc::dlsym(
                libc::RTLD_DEFAULT,
                c"posix_spawn_file_actions_addfchdir_np".as_ptr(),
            );
            if ptr.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut libc::c_void, AddFchdirFn>(ptr))
            }
        }
    })
}

#[cfg(test)]
mod portable_tests {
    use std::ffi::OsString;

    use super::build_pinned_env_from;

    #[test]
    fn pinned_env_builder_scrubs_host_identity_secrets_and_git_overrides_on_all_platforms() {
        let synthetic = [
            ("PATH", "/usr/bin:/bin"),
            ("GOAT2_HOST_TOKEN", "sentinel-1"),
            ("GOAT2_DATA_DIR", "/tmp/sentinel-dir"),
            ("GOAT2_HOME", "/tmp/sentinel-home"),
            ("GOAT_MCP_TOKEN", "sentinel-2"),
            ("ELECTRON_RUN_AS_NODE", "1"),
            ("ANTHROPIC_API_KEY", "sentinel-3"),
            ("GH_TOKEN", "sentinel-4"),
            ("GIT_CONFIG_PARAMETERS", "'http.followRedirects=true'"),
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let built = build_pinned_env_from(synthetic, true, true, &[]);
        let keys: Vec<String> = built
            .iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert!(keys.iter().any(|k| k == "PATH"));
        for forbidden in [
            "GOAT2_HOST_TOKEN",
            "GOAT2_DATA_DIR",
            "GOAT2_HOME",
            "GOAT_MCP_TOKEN",
            "ELECTRON_RUN_AS_NODE",
            "ANTHROPIC_API_KEY",
            "GH_TOKEN",
            "GIT_CONFIG_PARAMETERS",
            "HTTPS_PROXY",
        ] {
            assert!(
                !keys.iter().any(|k| k.eq_ignore_ascii_case(forbidden)),
                "{forbidden} must be scrubbed from pinned git env"
            );
        }
    }
}
