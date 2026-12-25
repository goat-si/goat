//! Running the setup script in a login shell and reading its output lines.

use super::*;

#[cfg(unix)]
use std::time::Instant;

#[cfg(unix)]
use crate::worktree::git::{GroupGuard, LineSplitter};
#[cfg(unix)]
use goat2_engine_api::vault_fence::FencedCommand;
#[cfg(unix)]
use tokio::io::AsyncReadExt;
#[cfg(unix)]
use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupCompletion {
    /// `None` when the script was killed by a signal.
    pub exit_code: Option<i32>,
    pub duration: Duration,
}

/// The shell scripts run in: `$SHELL`, else `/bin/sh`.
pub fn default_shell() -> PathBuf {
    std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

/// v1 `PARTIAL_LINE_MAX_LENGTH` (`ProjectSetupScriptRunner.ts:143`): an unterminated line is cut
/// here, so a script printing without newlines cannot grow memory.
#[cfg(unix)]
pub(super) const PARTIAL_LINE_MAX: usize = 4_096;
/// After the shell exits, how long its pipes are still read: a background child it started may
/// hold them open for as long as it runs.
#[cfg(unix)]
pub(super) const EXIT_DRAIN: Duration = Duration::from_secs(1);

/// Runs the script until its shell exits. Each output line goes to `on_line`. Dropping the
/// future kills the script's process group until the output drain after the shell's exit ends;
/// after that, anything the shell left running in the background is left alone.
#[cfg(unix)]
pub async fn run_setup_script(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    let home = goat2_engine_api::home::home_dir();
    let scratch_dir = home.as_deref().and_then(|h| {
        crate::worktree::directory::resolve_worktree_scratch_dir(Some(h), worktree, worktree).ok()
    });
    let opts = SetupScriptEnvOptions {
        scratch_dir: scratch_dir.as_deref(),
        home: home.as_deref(),
    };
    run_setup_script_with_options(shell, script, project_root, worktree, &opts, on_line).await
}

/// Runs the setup script with explicit scratch directory and home options (injecting
/// `GOAT_SCRATCH`, `npm_config_store_dir`, and `PNPM_STORE_DIR` into the child environment).
#[cfg(unix)]
pub async fn run_setup_script_with_options(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_cancellable(shell, script, project_root, worktree, opts, on_line, None).await
}

/// Resolves once `cancel` reads true; never without one.
#[cfg(unix)]
pub(super) async fn cancelled(cancel: &mut Option<tokio::sync::watch::Receiver<bool>>) {
    match cancel.as_mut() {
        Some(c) => {
            // A dropped sender cannot cancel any more.
            if c.wait_for(|stop| *stop).await.is_err() {
                std::future::pending::<()>().await;
            }
        }
        None => std::future::pending().await,
    }
}

/// [`run_setup_script_with_options`] that a Stop can end: once `cancel` reads true before the
/// shell exits, the script's process group is killed and reaped, and the run ends with
/// `ErrorKind::Interrupted`.
#[cfg(unix)]
pub async fn run_setup_script_cancellable(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_guarded(
        shell,
        script,
        project_root,
        worktree,
        opts,
        on_line,
        SetupScriptGuardOptions {
            cancel,
            ..Default::default()
        },
    )
    .await
}

#[cfg(unix)]
pub async fn run_setup_script_guarded(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    guard: SetupScriptGuardOptions<'_>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_guarded_with_started(
        shell,
        script,
        project_root,
        worktree,
        opts,
        on_line,
        guard,
    )
    .await
}

#[cfg(unix)]
pub async fn run_setup_script_guarded_with_started(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    guard: SetupScriptGuardOptions<'_>,
) -> std::io::Result<SetupCompletion> {
    let SetupScriptGuardOptions {
        mut cancel,
        file_policy_data_dir,
        started_tx,
    } = guard;
    if cancel.as_ref().is_some_and(|c| *c.borrow()) {
        return Err(setup_stopped());
    }
    if let Some(scratch) = opts.scratch_dir {
        std::fs::create_dir_all(scratch)?;
    }
    let started = Instant::now();
    let request = {
        let asked = goat2_host_kit::fenced_start::work_request(worktree);
        tokio::select! {
            biased;
            () = cancelled(&mut cancel) => Err(setup_stopped()),
            asked = asked => asked,
        }
    };
    let env = match &request {
        Ok(_) => setup_script_env_off_runtime(project_root, Some(worktree), opts).await,
        Err(_) => Ok(Vec::new()),
    };
    let (request, env) = match request.and_then(|request| Ok((request, env?))) {
        Ok(ready) => ready,
        Err(error) => return Err(did_not_start(started_tx, error)),
    };
    if let Some(request) = request {
        let spawned = {
            let mut fenced = FencedCommand::merged(request, shell)
                .arg("-l")
                .arg("-c")
                .arg(&script.command);
            let std = fenced.as_std_mut();
            std.current_dir(worktree).envs(env);
            goat2_engine_api::node_inspector::remove_inspector_node_options(std, true);
            // The launcher starts under the policy lock, with the script that was checked there. It waits outside.
            match file_policy_data_dir {
                Some(data_dir) => {
                    with_repository_action_spawn(data_dir, project_root, worktree, script, || {
                        fenced.spawn()
                    })
                }
                None => fenced.spawn(),
            }
        };
        let confirmed = match spawned {
            Ok(launcher) => tokio::select! {
                biased;
                () = cancelled(&mut cancel) => Err(setup_stopped()),
                child = launcher.confirm() => child,
            },
            Err(error) => Err(error),
        };
        let mut child = match confirmed {
            Ok(child) => child,
            Err(error) => return Err(did_not_start(started_tx, error)),
        };
        let guard = GroupGuard::new(child.id());
        // The wait for the launcher is not part of the script's time.
        let started = Instant::now();
        if let Some(tx) = started_tx {
            let _ = tx.send(Ok(()));
        }
        let output = (child.stdout.take())
            .ok_or_else(|| std::io::Error::other("the setup script has no output pipe"))?;
        return follow(child, guard, output, on_line, cancel, started).await;
    }
    let mut cmd = Command::new(shell);
    // Keep this host's own runtime wiring (data dir, port, owner id, helpers, tokens) out of
    // project setup scripts before applying the script's own GOAT_PROJECT_ROOT/GOAT_SCRATCH env.
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.arg("-l")
        .arg("-c")
        .arg(&script.command)
        .current_dir(worktree);
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    // The merged output pipe is made, and the shell spawned, under the host's spawn lock
    // (goat2_engine_api::spawn_guard) in two separate calls.
    let (merged, writer) = goat2_engine_api::spawn_guard::create_locked(std::io::pipe)?;
    cmd.stdout(Stdio::from(writer.try_clone()?))
        .stderr(Stdio::from(writer));
    cmd.process_group(0);
    // The person's own setup commands (often npm or pnpm): no inspector from the host's environment.
    goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);
    let mut spawn = || goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
    let spawned = if let Some(data_dir) = file_policy_data_dir {
        with_repository_action_spawn(data_dir, project_root, worktree, script, spawn)
    } else {
        spawn()
    };
    if let Some(tx) = started_tx {
        let status = spawned.as_ref().map(|_| ()).map_err(copy_spawn_error);
        let _ = tx.send(status);
    }
    let child = spawned?;
    // The command holds the parent's copies of the pipe's write end; without them the reader sees
    // the end of output once the script (and anything it left running) closes its own.
    drop(cmd);
    let guard = GroupGuard::new(child.id());
    let output =
        tokio::net::unix::pipe::Receiver::from_owned_fd(std::os::fd::OwnedFd::from(merged))?;
    follow(child, guard, output, on_line, cancel, started).await
}

/// Tell whoever waits for the start why there is none.
#[cfg(unix)]
fn did_not_start(
    started_tx: Option<tokio::sync::oneshot::Sender<std::io::Result<()>>>,
    error: std::io::Error,
) -> std::io::Error {
    goat2_host_kit::fenced_start::log_refusal("setup script", &error);
    if let Some(tx) = started_tx {
        let _ = tx.send(Err(copy_spawn_error(&error)));
    }
    error
}

/// Read the output of a script that runs until its shell exits. `guard` holds its process group.
#[cfg(unix)]
async fn follow(
    mut child: tokio::process::Child,
    mut guard: GroupGuard,
    output: impl tokio::io::AsyncRead + Send + Unpin + 'static,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    mut cancel: Option<tokio::sync::watch::Receiver<bool>>,
    started: Instant,
) -> std::io::Result<SetupCompletion> {
    let mut readers = Vec::new();
    // One redaction state for all output.
    let state = Arc::new(std::sync::Mutex::new(
        crate::worktree::redact::LineState::default(),
    ));
    // Cleared once the run is over: later output (from anything the script left running) is
    // still read, so its writers never hit a closed pipe, but no longer logged.
    let forward = Arc::new(std::sync::atomic::AtomicBool::new(true));
    // Stops logging on every way out: the end of the run, an error, or the future being dropped.
    let stop_logging = StopLogging {
        state: state.clone(),
        forward: forward.clone(),
    };
    readers.push(tokio::spawn(read_lines(
        output,
        on_line.clone(),
        state.clone(),
        forward.clone(),
    )));
    // The shell's exit is awaited without reaping it: until it is reaped its pid reserves the
    // process group id, so the guard (a stop, or the future dropped) can signal the group during
    // the drain below without reaching an unrelated group that reused the id.
    let pid = child
        .id()
        .and_then(|id| libc::id_t::try_from(id).ok())
        .ok_or_else(|| std::io::Error::other("the setup shell has no pid"))?;
    let exited = tokio::task::spawn_blocking(move || {
        loop {
            // SAFETY: waitid writes into this zeroed siginfo; WNOWAIT leaves the child waitable.
            let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
            let rc =
                unsafe { libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT) };
            if rc == 0 {
                break Ok(());
            }
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                break Err(err);
            }
        }
    });
    tokio::select! {
        result = exited => result.map_err(std::io::Error::other)??,
        () = cancelled(&mut cancel) => {
            guard.kill_now();
            child.wait().await?;
            return Err(setup_stopped());
        }
    }
    let drain = async {
        for r in &mut readers {
            let _ = r.await;
        }
    };
    tokio::select! {
        biased;
        () = cancelled(&mut cancel) => {
            guard.kill_now();
            child.wait().await?;
            return Err(setup_stopped());
        }
        _ = tokio::time::timeout(EXIT_DRAIN, drain) => {}
    }
    // No await between disarming and reaping: once reaped, the group id is no longer ours.
    guard.disarm();
    let status = child.wait().await?;
    // A background child the script started may still hold the pipe: keep reading (and
    // discarding) until it closes it, so it never gets SIGPIPE; the readers end on their own.
    drop(stop_logging);
    drop(readers);
    Ok(SetupCompletion {
        exit_code: status.code(),
        duration: started.elapsed(),
    })
}

/// Refused on non-Unix hosts until platform shell support is added.
#[cfg(not(unix))]
pub async fn run_setup_script(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_with_options(
        shell,
        script,
        project_root,
        worktree,
        &SetupScriptEnvOptions::default(),
        on_line,
    )
    .await
}

#[cfg(not(unix))]
pub async fn run_setup_script_with_options(
    _shell: &Path,
    _script: &ProjectScriptSpec,
    _project_root: &Path,
    _worktree: &Path,
    _opts: &SetupScriptEnvOptions<'_>,
    _on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Setup scripts run on macOS and Linux for now; this host cannot run them yet.",
    ))
}

#[cfg(not(unix))]
pub async fn run_setup_script_cancellable(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    _cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_with_options(shell, script, project_root, worktree, opts, on_line).await
}

#[cfg(not(unix))]
pub async fn run_setup_script_guarded(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    guard: SetupScriptGuardOptions<'_>,
) -> std::io::Result<SetupCompletion> {
    run_setup_script_cancellable(
        shell,
        script,
        project_root,
        worktree,
        opts,
        on_line,
        guard.cancel,
    )
    .await
}

#[cfg(not(unix))]
pub async fn run_setup_script_guarded_with_started(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    opts: &SetupScriptEnvOptions<'_>,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    guard: SetupScriptGuardOptions<'_>,
) -> std::io::Result<SetupCompletion> {
    let SetupScriptGuardOptions {
        cancel,
        file_policy_data_dir,
        started_tx,
    } = guard;
    let result = run_setup_script_guarded(
        shell,
        script,
        project_root,
        worktree,
        opts,
        on_line,
        SetupScriptGuardOptions {
            cancel,
            file_policy_data_dir,
            started_tx: None,
        },
    )
    .await;
    if let Some(tx) = started_tx {
        let status = result.as_ref().map(|_| ()).map_err(copy_spawn_error);
        let _ = tx.send(status);
    }
    result
}

/// How a setup script ended by Stop reads: `ErrorKind::Interrupted`.
pub fn setup_stopped() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Interrupted, "Setup stopped")
}

/// Ends logging for a run when dropped, under the state lock every logged line holds, so no line
/// reaches the log after it.
#[cfg(unix)]
pub(super) struct StopLogging {
    state: Arc<std::sync::Mutex<crate::worktree::redact::LineState>>,
    forward: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(unix)]
impl Drop for StopLogging {
    fn drop(&mut self) {
        let _state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.forward
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(unix)]
pub(super) async fn read_lines(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    state: Arc<std::sync::Mutex<crate::worktree::redact::LineState>>,
    forward: Arc<std::sync::atomic::AtomicBool>,
) {
    let mut lines = LineSplitter::new(PARTIAL_LINE_MAX);
    let mut buf = vec![0u8; 8192];
    let mut sink = |raw: &str, cut: bool| {
        // v1 `stripTerminalControl` (`ProjectSetupScriptRunner.ts:154-160`) happens in the redactor, before
        // it looks for credentials: complete CSI/OSC sequences and control characters are dropped,
        // a leftover escape hides the rest. The line is redacted whole, then cut for display.
        // A holder that panicked may have torn the redaction state, which can no longer be trusted
        // to hide a secret: from then on nothing more is shown (fail closed).
        let Ok(mut state) = state.lock() else {
            return;
        };
        let line = crate::worktree::redact::redact_log_line(raw, &mut state);
        if cut {
            // The dropped rest of the line is unseen: hide what may continue it.
            state.hide_rest();
        }
        // Checked under the lock the run takes to stop logging.
        if !line.trim().is_empty() && forward.load(std::sync::atomic::Ordering::SeqCst) {
            on_line(&line);
        }
    };
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                // Held only to order this notice against the run stopping the log; the notice is
                // GOAT's own text, so a poisoned redaction state does not matter here.
                let state = state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if forward.load(std::sync::atomic::Ordering::SeqCst) {
                    on_line(&format!(
                        "GOAT could not read the rest of the setup script's output ({}).",
                        e.kind()
                    ));
                }
                drop(state);
                break;
            }
            Ok(n) => {
                lines.push(&buf[..n], &mut sink);
                // A line not finished yet that names a credential (a prompt waiting for its
                // value) hides what follows at once.
                if lines.partial_names_credential() {
                    // A poisoned state already hides everything (see `sink`).
                    if let Ok(mut state) = state.lock() {
                        state.hide_rest();
                    }
                }
            }
        }
    }
    lines.emit(&mut sink);
}

#[cfg(all(test, unix))]
#[path = "run_poison_tests.rs"]
mod poison_tests;

#[cfg(all(test, unix))]
#[path = "run_fenced_tests.rs"]
mod fenced_tests;
