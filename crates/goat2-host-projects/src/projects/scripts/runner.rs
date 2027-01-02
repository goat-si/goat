//! Running and stopping project script processes: the tracked-child stop and the `runOnSettle` /
//! `runAsCheck` shell runner.

use super::*;

#[cfg(unix)]
use goat2_engine_api::vault_fence::FencedCommand;

/// Safely stops and reaps an owned tracked child process without any PID-reuse risk.
///
/// Because the host owns the unreaped `Child`, the OS cannot reuse its PID before `try_wait`
/// or `wait` reaps it. If the child has already exited, it is reaped without sending any signal
/// and this returns `false`.
pub(super) async fn stop_tracked_child(
    child_slot: &Arc<Mutex<Option<tokio::process::Child>>>,
    pgid: u32,
    reaped: &Arc<AtomicBool>,
) -> bool {
    let mut child = {
        let mut guard = child_slot.lock().unwrap_or_else(|p| p.into_inner());
        if reaped.load(Ordering::SeqCst) {
            return false;
        }
        let Some(mut child) = guard.take() else {
            reaped.store(true, Ordering::SeqCst);
            return false;
        };
        match child.try_wait() {
            Ok(Some(_)) => {
                // Already exited: reaped by try_wait; never send any signal.
                reaped.store(true, Ordering::SeqCst);
                return false;
            }
            Ok(None) => child,
            Err(_) => {
                reaped.store(true, Ordering::SeqCst);
                return false;
            }
        }
    };

    #[cfg(unix)]
    {
        if pgid > 0 && pgid != std::process::id() {
            let neg_pgid = -(pgid as libc::pid_t);
            // SAFETY: `child` is still unreaped, so its process group ID cannot have been reused.
            let _ = unsafe { libc::kill(neg_pgid, libc::SIGTERM) };
        }
        let deadline = Instant::now() + Duration::from_millis(400);
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(_)) => {
                    reaped.store(true, Ordering::SeqCst);
                    return true;
                }
                Ok(None) => tokio::time::sleep(Duration::from_millis(20)).await,
                Err(_) => {
                    reaped.store(true, Ordering::SeqCst);
                    return true;
                }
            }
        }
        if pgid > 0 && pgid != std::process::id() {
            let neg_pgid = -(pgid as libc::pid_t);
            // SAFETY: `child` is still unreaped; escalate to SIGKILL on its process group.
            let _ = unsafe { libc::kill(neg_pgid, libc::SIGKILL) };
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
        reaped.store(true, Ordering::SeqCst);
        true
    }

    #[cfg(not(unix))]
    {
        let _ = pgid;
        let _ = child.kill().await;
        let _ = child.wait().await;
        reaped.store(true, Ordering::SeqCst);
        true
    }
}

pub type LineSink = Arc<dyn Fn(&str) + Send + Sync>;

#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
pub enum ScriptOutcome {
    Completed {
        exit_code: Option<i32>,
        duration: Duration,
    },
    TimedOut {
        duration: Duration,
    },
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)] // reason: shell, command, paths, output sink and both timeouts are separate inputs
pub async fn run_shell_script(
    shell: &Path,
    command: &str,
    project_root: &Path,
    worktree: Option<&Path>,
    cwd: &Path,
    data_dir: &Path,
    on_line: Option<LineSink>,
    timeout: Option<Duration>,
    timeout_after_output: bool,
) -> std::io::Result<ScriptOutcome> {
    run_shell_script_with_env(
        shell,
        command,
        project_root,
        worktree,
        cwd,
        data_dir,
        on_line,
        (timeout, timeout_after_output),
        goat2_host_secrets::ProjectSecretEnv::default(),
    )
    .await
}

/// [run_shell_script] with the project's secrets (P15-PR5): only in the child's environment, never
/// a file; registered for redaction for the whole run, and taken out of every output line too.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)] // reason: shell, command, paths, output sink, timeouts and secrets are separate inputs
pub async fn run_shell_script_with_env(
    shell: &Path,
    command: &str,
    project_root: &Path,
    worktree: Option<&Path>,
    cwd: &Path,
    data_dir: &Path,
    on_line: Option<LineSink>,
    (timeout, timeout_after_output): (Option<Duration>, bool),
    secret_env: goat2_host_secrets::ProjectSecretEnv,
) -> std::io::Result<ScriptOutcome> {
    use tokio::io::AsyncReadExt;

    let mut started = Instant::now();
    let request = goat2_host_kit::fenced_start::work_request(cwd)
        .await
        .inspect_err(|error| {
            goat2_host_kit::fenced_start::log_refusal("project script", error);
        })?;
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut cmd = tokio::process::Command::new(shell);
    cmd.no_console_window();
    // As for setup scripts: this host's own wiring and a folder inherited from GOAT 1 stay out.
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.arg("-l").arg("-c").arg(command).current_dir(cwd);
    let home = goat2_engine_api::home::home_dir();
    let scratch_target = worktree.unwrap_or(cwd);
    let scratch_dir = crate::worktree::directory::resolve_worktree_scratch_dir(
        home.as_deref(),
        &data_dir.join("worktrees"),
        scratch_target,
    )
    .ok();
    if let Some(scratch) = &scratch_dir {
        let _ = fs::create_dir_all(scratch);
    }
    let env_opts = crate::worktree::setup_script::SetupScriptEnvOptions {
        scratch_dir: scratch_dir.as_deref(),
        home: home.as_deref(),
    };
    let vars = crate::worktree::setup_script::setup_script_env_off_runtime(
        project_root,
        worktree,
        &env_opts,
    )
    .await?;
    for (k, v) in vars {
        cmd.env(k, v);
    }
    // Secrets last, so the project's own variables cannot replace them.
    for (key, value) in secret_env.vars() {
        cmd.env(key, value);
    }
    let _live_secrets = secret_env.register_live();
    drop(secret_env);
    let (mut child, mut group_guard, mut reader) = if let Some(request) = request {
        // The same variables. What `cmd` removes, the fenced command removes itself.
        let set = (cmd.as_std().get_envs()).filter_map(|(key, value)| Some((key, value?)));
        let fenced = super::fenced::prepared(
            FencedCommand::merged(request, shell),
            &["-l", "-c", command],
            cwd,
            set,
        );
        let launcher = fenced.spawn()?;
        let mut child = launcher.confirm().await.inspect_err(|error| {
            goat2_host_kit::fenced_start::log_refusal("project script", error);
        })?;
        let group = crate::worktree::git::GroupGuard::new(child.id());
        // The wait for the launcher is not part of the script's time.
        started = Instant::now();
        let output = (child.stdout.take())
            .ok_or_else(|| std::io::Error::other("the script has no output pipe"))?;
        let reader: Box<dyn tokio::io::AsyncRead + Send + Unpin> = Box::new(output);
        (child, group, reader)
    } else {
        cmd.stdin(Stdio::null()).kill_on_drop(true);
        // The merged output pipe is made, and the child spawned, under the host's spawn lock
        // (goat2_engine_api::spawn_guard) in two separate calls.
        let (merged, writer) = goat2_engine_api::spawn_guard::create_locked(std::io::pipe)?;
        cmd.stdout(Stdio::from(writer.try_clone()?))
            .stderr(Stdio::from(writer));
        cmd.process_group(0);
        goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);
        let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())?;
        let group = crate::worktree::git::GroupGuard::new(child.id());
        let merged =
            tokio::net::unix::pipe::Receiver::from_owned_fd(std::os::fd::OwnedFd::from(merged))?;
        let reader: Box<dyn tokio::io::AsyncRead + Send + Unpin> = Box::new(merged);
        (child, group, reader)
    };
    drop(cmd);

    let forward = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let state = Arc::new(Mutex::new(crate::worktree::redact::LineState::default()));
    // Oneshot signal cannot lose a wakeup between read_task emitting the first line and wait_res polling.
    let (first_output_tx, first_output_rx) = tokio::sync::oneshot::channel::<()>();
    let forward_reader = forward.clone();
    let state_reader = state.clone();
    let read_task = tokio::spawn(async move {
        let mut first_output_tx = Some(first_output_tx);
        let mut lines = crate::worktree::git::LineSplitter::new(PARTIAL_LINE_MAX);
        let mut buf = vec![0u8; 8192];
        let mut sink = |raw: &str, cut: bool| {
            if let Some(tx) = first_output_tx.take() {
                let _ = tx.send(());
            }
            let Some(cb) = &on_line else {
                return;
            };
            let mut st = state_reader.lock().unwrap_or_else(|p| p.into_inner());
            let line = crate::worktree::redact::redact_log_line(raw, &mut st);
            // A live secret never survives the line redactor's early returns.
            let line = goat2_secret_redaction::redact_live_values(
                &line,
                goat2_secret_redaction::replacement(),
            );
            if cut {
                st.hide_rest();
            }
            if !line.trim().is_empty() && forward_reader.load(std::sync::atomic::Ordering::SeqCst) {
                cb(&line);
            }
        };
        loop {
            match reader.read(&mut buf).await {
                Ok(0) => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
                Ok(n) => {
                    lines.push(&buf[..n], &mut sink);
                    if lines.partial_names_credential() {
                        state_reader
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .hide_rest();
                    }
                }
            }
        }
        lines.emit(&mut sink);
        if let Some(tx) = first_output_tx.take() {
            let _ = tx.send(());
        }
    });

    let wait_res = match timeout {
        Some(limit) if timeout_after_output => {
            // Wait (bounded to 10s) for the child to prove it started via its first output line,
            // then arm the short deadline (AGENTS.md fake-child deadline rule).
            let ready = async {
                let _ = tokio::time::timeout(Duration::from_secs(10), first_output_rx).await;
            };
            tokio::select! {
                res = child.wait() => Ok(res?),
                () = ready => {
                    match tokio::time::timeout(limit, child.wait()).await {
                        Ok(res) => Ok(res?),
                        Err(_) => Err(limit),
                    }
                }
            }
        }
        Some(limit) => match tokio::time::timeout(limit, child.wait()).await {
            Ok(res) => Ok(res?),
            Err(_) => Err(limit),
        },
        None => Ok(child.wait().await?),
    };

    match wait_res {
        Ok(status) => {
            group_guard.disarm();
            let _ = tokio::time::timeout(EXIT_DRAIN, read_task).await;
            {
                let _st = state.lock().unwrap_or_else(|p| p.into_inner());
                forward.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(ScriptOutcome::Completed {
                exit_code: status.code(),
                duration: started.elapsed(),
            })
        }
        Err(limit) => {
            // Drop group_guard to kill the entire process group, then reap the shell child.
            drop(group_guard);
            let _ = child.wait().await;
            let _ = tokio::time::timeout(EXIT_DRAIN, read_task).await;
            {
                let _st = state.lock().unwrap_or_else(|p| p.into_inner());
                forward.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(ScriptOutcome::TimedOut { duration: limit })
        }
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)] // reason: shell, command, paths, output sink and both timeouts are separate inputs
pub async fn run_shell_script(
    shell: &Path,
    command: &str,
    project_root: &Path,
    worktree: Option<&Path>,
    cwd: &Path,
    data_dir: &Path,
    on_line: Option<LineSink>,
    timeout: Option<Duration>,
    timeout_after_output: bool,
) -> std::io::Result<ScriptOutcome> {
    run_shell_script_with_env(
        shell,
        command,
        project_root,
        worktree,
        cwd,
        data_dir,
        on_line,
        (timeout, timeout_after_output),
        goat2_host_secrets::ProjectSecretEnv::default(),
    )
    .await
}

/// Windows project script runner: resolves POSIX/WindowsApps/bare PowerShell paths, uses Git Bash
/// env-var transport or System32 PowerShell flags, decodes streaming UTF-16LE/UTF-16BE/UTF-8 stdout
/// and stderr, redacts every line (matching Unix credential-cut hiding), and settles on BOTH shell
/// exit and stdout/stderr EOF inside a kill-on-close process tree.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)] // reason: shell, command, paths, output sink, timeouts and secrets are separate inputs
pub async fn run_shell_script_with_env(
    shell: &Path,
    command: &str,
    project_root: &Path,
    worktree: Option<&Path>,
    cwd: &Path,
    data_dir: &Path,
    on_line: Option<LineSink>,
    (timeout, timeout_after_output): (Option<Duration>, bool),
    secret_env: goat2_host_secrets::ProjectSecretEnv,
) -> std::io::Result<ScriptOutcome> {
    use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree, spawn_locked};
    use tokio::io::AsyncReadExt;

    let started = Instant::now();
    let resolved_shell = crate::windows_shell::resolve_windows_shell(shell)?;
    let mut cmd = tokio::process::Command::new(&resolved_shell);
    cmd.no_console_window();
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    let home = goat2_engine_api::home::home_dir();
    let scratch_target = worktree.unwrap_or(cwd);
    let scratch_dir = crate::worktree::directory::resolve_worktree_scratch_dir(
        home.as_deref(),
        &data_dir.join("worktrees"),
        scratch_target,
    )
    .ok();
    if let Some(scratch) = &scratch_dir {
        let _ = fs::create_dir_all(scratch);
    }
    let env_opts = crate::worktree::setup_script::SetupScriptEnvOptions {
        scratch_dir: scratch_dir.as_deref(),
        home: home.as_deref(),
    };
    let vars = crate::worktree::setup_script::setup_script_env_off_runtime(
        project_root,
        worktree,
        &env_opts,
    )
    .await?;
    for (k, v) in vars {
        cmd.env(k, v);
    }
    for (key, value) in secret_env.vars() {
        cmd.env(key, value);
    }
    crate::windows_shell::apply_windows_shell_invocation(
        cmd.as_std_mut(),
        &resolved_shell,
        command,
        true,
    )?;
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);

    let _live_secrets = secret_env.register_live();
    drop(secret_env);
    let (mut child, tree) = ProcessTree::spawn(&mut cmd, |c| spawn_locked(|| c.spawn()))?;
    drop(cmd);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("the script has no stdout pipe"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("the script has no stderr pipe"))?;

    let forward = Arc::new(AtomicBool::new(true));
    let state = Arc::new(Mutex::new(crate::worktree::redact::LineState::default()));
    let (first_output_tx, first_output_rx) = tokio::sync::oneshot::channel::<()>();
    let first_tx = Arc::new(Mutex::new(Some(first_output_tx)));

    let spawn_reader =
        |mut reader: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
         on_line: Option<LineSink>,
         forward: Arc<AtomicBool>,
         state: Arc<Mutex<crate::worktree::redact::LineState>>,
         first_tx: Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>| {
            tokio::spawn(async move {
                let mut splitter =
                    crate::encoding_guard::StreamingDecodedLineSplitter::new(PARTIAL_LINE_MAX);
                let mut buf = vec![0u8; 8192];
                let mut sink = |raw: &str, cut: bool| {
                    if let Some(tx) = first_tx.lock().unwrap_or_else(|p| p.into_inner()).take() {
                        let _ = tx.send(());
                    }
                    let Some(cb) = &on_line else {
                        return;
                    };
                    let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
                    if cut {
                        // A live secret could straddle the 4096-byte cut boundary; hide the cut
                        // fragment itself and everything following on this stream.
                        st.hide_rest();
                        return;
                    }
                    let line = crate::worktree::redact::redact_log_line(raw, &mut st);
                    let line = goat2_secret_redaction::redact_live_values(
                        &line,
                        goat2_secret_redaction::replacement(),
                    );
                    if !line.trim().is_empty() && forward.load(Ordering::SeqCst) {
                        cb(&line);
                    }
                };
                loop {
                    match reader.read(&mut buf).await {
                        Ok(0) => break,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                        Ok(n) => {
                            splitter.push(&buf[..n], &mut sink);
                            if splitter.partial_names_credential() {
                                state.lock().unwrap_or_else(|p| p.into_inner()).hide_rest();
                            }
                        }
                    }
                }
                splitter.finish(&mut sink);
                Ok::<(), std::io::Error>(())
            })
        };

    let out_task = spawn_reader(
        Box::new(stdout),
        on_line.clone(),
        forward.clone(),
        state.clone(),
        first_tx.clone(),
    );
    let err_task = spawn_reader(
        Box::new(stderr),
        on_line,
        forward.clone(),
        state.clone(),
        first_tx.clone(),
    );
    let out_abort = out_task.abort_handle();
    let err_abort = err_task.abort_handle();
    let drain_fut = async move {
        let (r1, r2) = tokio::join!(out_task, err_task);
        r1.map_err(|e| std::io::Error::other(format!("stdout reader task failed: {e}")))??;
        r2.map_err(|e| std::io::Error::other(format!("stderr reader task failed: {e}")))??;
        Ok::<(), std::io::Error>(())
    };
    tokio::pin!(drain_fut);

    let wait_res = match timeout {
        Some(limit) if timeout_after_output => {
            let ready = async {
                let _ = tokio::time::timeout(Duration::from_secs(10), first_output_rx).await;
            };
            tokio::select! {
                res = child.wait() => Ok(res?),
                () = ready => match tokio::time::timeout(limit, child.wait()).await {
                    Ok(res) => Ok(res?),
                    Err(_) => Err(limit),
                },
            }
        }
        Some(limit) => match tokio::time::timeout(limit, child.wait()).await {
            Ok(res) => Ok(res?),
            Err(_) => Err(limit),
        },
        None => Ok(child.wait().await?),
    };

    match wait_res {
        Ok(status) => {
            let drain_res = match tokio::time::timeout(EXIT_DRAIN, &mut drain_fut).await {
                Ok(res) => res,
                Err(_) => {
                    tree.terminate();
                    match tokio::time::timeout(EXIT_DRAIN, &mut drain_fut).await {
                        Ok(res) => res,
                        Err(_) => {
                            out_abort.abort();
                            err_abort.abort();
                            Err(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "script stdout/stderr did not reach EOF after shell exit",
                            ))
                        }
                    }
                }
            };
            tree.close();
            {
                let _st = state.lock().unwrap_or_else(|p| p.into_inner());
                forward.store(false, Ordering::SeqCst);
            }
            drain_res?;
            Ok(ScriptOutcome::Completed {
                exit_code: status.code(),
                duration: started.elapsed(),
            })
        }
        Err(limit) => {
            tree.terminate();
            let _ = child.kill().await;
            let _ = child.wait().await;
            let drain_err = match tokio::time::timeout(EXIT_DRAIN, &mut drain_fut).await {
                Ok(Ok(())) => None,
                Ok(Err(err)) => Some(err),
                Err(_) => {
                    out_abort.abort();
                    err_abort.abort();
                    None
                }
            };
            tree.close();
            {
                let _st = state.lock().unwrap_or_else(|p| p.into_inner());
                forward.store(false, Ordering::SeqCst);
            }
            if let Some(err) = drain_err {
                return Err(err);
            }
            Ok(ScriptOutcome::TimedOut { duration: limit })
        }
    }
}

#[cfg(not(any(unix, windows)))]
#[allow(clippy::too_many_arguments)] // reason: shell, command, paths, output sink and both timeouts are separate inputs
pub async fn run_shell_script(
    _shell: &Path,
    _command: &str,
    _project_root: &Path,
    _worktree: Option<&Path>,
    _cwd: &Path,
    _data_dir: &Path,
    _on_line: Option<LineSink>,
    _timeout: Option<Duration>,
    _timeout_after_output: bool,
) -> std::io::Result<ScriptOutcome> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Project lifecycle scripts are not supported on this host yet.",
    ))
}

#[cfg(not(any(unix, windows)))]
#[allow(clippy::too_many_arguments)] // reason: shell, command, paths, output sink, timeouts and secrets are separate inputs
pub async fn run_shell_script_with_env(
    shell: &Path,
    command: &str,
    project_root: &Path,
    worktree: Option<&Path>,
    cwd: &Path,
    data_dir: &Path,
    on_line: Option<LineSink>,
    (timeout, timeout_after_output): (Option<Duration>, bool),
    _secret_env: goat2_host_secrets::ProjectSecretEnv,
) -> std::io::Result<ScriptOutcome> {
    run_shell_script(
        shell,
        command,
        project_root,
        worktree,
        cwd,
        data_dir,
        on_line,
        timeout,
        timeout_after_output,
    )
    .await
}
