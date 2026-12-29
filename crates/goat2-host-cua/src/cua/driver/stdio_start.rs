use super::*;

#[cfg(windows)]
pub(super) fn windows_stdio_command(
    executable: impl AsRef<std::ffi::OsStr>,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(executable);
    // Start suspended so the driver and its children run inside GOAT's kill-on-close job.
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window_with(
        &mut command,
        goat2_engine_api::spawn_guard::CREATE_SUSPENDED,
    );
    command.kill_on_drop(true);
    command
}

#[cfg(windows)]
pub(super) fn windows_stdio_builder(
    command: tokio::process::Command,
) -> rmcp::transport::child_process::TokioChildProcessBuilder {
    // rmcp's default Windows job would resume the driver before GOAT can attach it.
    TokioChildProcess::builder(command)
        .stderr(Stdio::piped())
        .process_tree_cleanup(false)
}

impl CuaDriver {
    pub(super) async fn start_mcp_stdio(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        phase: Option<&StartupPhaseTracker>,
        mcp_flags: McpSessionFlags,
    ) -> Result<Self, CuaError> {
        let (_, manifest_sha) = launch
            .write_capability_manifest(manifest_text)
            .map_err(|e| CuaError::Start(format!("writing the capability manifest: {e}")))?;
        #[cfg(not(target_os = "linux"))]
        let env = launch.environment_with_extra(std::env::vars(), extra_env);
        #[cfg(target_os = "linux")]
        let env = launch.linux_environment_with_extra(extra_env).await?;
        let _active_helper = launch
            .helper
            .as_ref()
            .map(|h| ActiveHelperGuard::acquire(Some(h)));
        let hello: std::sync::Arc<std::sync::Mutex<Option<HelperHello>>> = Default::default();
        let overlay_acks: PendingOverlayAcks = Default::default();

        #[cfg(target_os = "macos")]
        let (pid, child_lifecycle, overlay_tx, overlay_tasks, client) = if launch.helper.is_some() {
            let manifest_path = launch.manifest_path();
            let fd_arg = OVERLAY_CHILD_FD.to_string();
            let rest_arg = cursor_rest::rest_arg_from_env();
            let mut args: Vec<&std::ffi::OsStr> = vec![
                std::ffi::OsStr::new("--mcp"),
                std::ffi::OsStr::new("--capability-manifest"),
                manifest_path.as_os_str(),
                std::ffi::OsStr::new(OVERLAY_FD_ARG),
                std::ffi::OsStr::new(&fd_arg),
            ];
            if mcp_flags.compact {
                args.push(std::ffi::OsStr::new("--compact"));
            }
            if mcp_flags.read_only {
                args.push(std::ffi::OsStr::new("--read-only"));
            }
            if let Some(rest) = &rest_arg {
                args.push(std::ffi::OsStr::new(rest));
            }
            let spawned =
                macos_spawn::spawn_helper(&launch.executable, &args, &env, &launch.state_dir)
                    .map_err(|e| {
                        CuaError::Start(format!("{}: {e}", launch.executable.display()))
                    })?;
            let pid = spawned.transport.id();
            let lifecycle = spawned.transport.lifecycle();
            let (overlay_tx, overlay_tasks) =
                attach_overlay_channel(spawned.overlay_host, callbacks, &overlay_acks);
            spawn_stderr_reader(spawned.stderr, hello.clone());
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ().serve(spawned.transport).await.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=metadata: MCP initialize failed: {e}"
                ))
            })?;
            (pid, Some(lifecycle), overlay_tx, overlay_tasks, client)
        } else {
            #[cfg(test)]
            let mut command =
                crate::cua::test_script::tokio_command_for_test_executable(&launch.executable);
            #[cfg(not(test))]
            let mut command = tokio::process::Command::new(&launch.executable);
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
            command
                .args(STDIO_ARGS)
                .env_clear()
                .envs(env)
                .current_dir(&launch.state_dir)
                .kill_on_drop(true)
                .process_group(0);
            let builder = TokioChildProcess::builder(command).stderr(Stdio::piped());
            let (transport, stderr) = spawn_locked(|| builder.spawn()).map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ().serve(transport).await.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=metadata: MCP initialize failed: {e}"
                ))
            })?;
            (pid, None, None, OverlayTaskGuard(Vec::new()), client)
        };

        #[cfg(windows)]
        let mut retry_eof = launch.helper.is_none();
        #[cfg(windows)]
        let (pid, overlay_tx, overlay_tasks, client, transport_eof, win_lifecycle) = loop {
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Spawn);
            }
            let mut command = windows_stdio_command(&launch.executable);
            if launch.helper.is_some() {
                command
                    .arg("--mcp")
                    .arg("--capability-manifest")
                    .arg(launch.manifest_path());
                if mcp_flags.compact {
                    command.arg("--compact");
                }
                if mcp_flags.read_only {
                    command.arg("--read-only");
                }
            } else {
                command.args(STDIO_ARGS);
            }
            command
                .env_clear()
                .envs(env.iter().map(|(k, v)| (k, v)))
                .current_dir(&launch.state_dir);
            let builder = windows_stdio_builder(command);
            let (transport, stderr) = spawn_locked(|| builder.spawn()).map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            // WL-107: Attach the Windows Job Object immediately after spawn (BEFORE MCP
            // initialize) so a handshake timeout or failure never leaks an orphaned process tree.
            // A suspended driver with no id could never be resumed: it fails the start.
            let joined = pid
                .ok_or_else(|| std::io::Error::other("the spawned driver has no process id"))
                .and_then(|child_pid| {
                    let lifecycle = win_process::WinChildLifecycle::attach_pid(
                        child_pid,
                        std::sync::Arc::new(std::sync::Mutex::new(None)),
                        None,
                    )?;
                    // The driver joined its own job while suspended: only now may it run.
                    if let Err(e) = lifecycle.resume_suspended(child_pid) {
                        lifecycle.terminate_job();
                        return Err(e);
                    }
                    Ok(lifecycle)
                });
            let win_lifecycle = match joined {
                Ok(lc) => Some(lc),
                Err(e) => {
                    drop(transport);
                    return Err(CuaError::Start(format!(
                        "assigning Windows driver to Job Object: {e}"
                    )));
                }
            };
            let _ = callbacks;
            let (overlay_tx, overlay_tasks) = (None, OverlayTaskGuard(Vec::new()));
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            let (eof, transport_eof) = tokio::sync::watch::channel(false);
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let initialized = ()
                .serve(EofTransport {
                    inner: transport,
                    eof,
                })
                .await;
            match initialized {
                Ok(client) => {
                    break (
                        pid,
                        overlay_tx,
                        overlay_tasks,
                        client,
                        transport_eof,
                        win_lifecycle,
                    );
                }
                Err(error) => {
                    if let Some(job) = win_lifecycle.as_ref() {
                        job.terminate_job();
                        // #4090. An initialization EOF precedes any tool dispatch. Reuse
                        // the caller's deadline and only replace a confirmed-empty job.
                        if retry_eof
                            && matches!(
                                error,
                                rmcp::service::ClientInitializeError::ConnectionClosed(_)
                            )
                        {
                            retry_eof = false;
                            let stopped = tokio::time::timeout(SIGTERM_GRACE, async {
                                while job.is_alive() {
                                    tokio::time::sleep(SIGTERM_POLL).await;
                                }
                            })
                            .await;
                            if stopped.is_ok() {
                                tracing::warn!(target: "goat2_host::cua::driver", startup_phase="metadata", "Windows driver closed during initialization; retrying once");
                                continue;
                            }
                        }
                    }
                    return Err(CuaError::Start(format!(
                        "startup_phase=metadata: MCP initialize failed: {error}"
                    )));
                }
            }
        };

        #[cfg(all(not(target_os = "macos"), not(windows)))]
        let (pid, overlay_tx, overlay_tasks, client, transport_eof) = {
            let mut command = tokio::process::Command::new(&launch.executable);
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
            if launch.helper.is_some() {
                command
                    .arg("--mcp")
                    .arg("--capability-manifest")
                    .arg(launch.manifest_path());
                #[cfg(unix)]
                command
                    .arg(OVERLAY_FD_ARG)
                    .arg(OVERLAY_CHILD_FD.to_string());
                if mcp_flags.compact {
                    command.arg("--compact");
                }
                if mcp_flags.read_only {
                    command.arg("--read-only");
                }
            } else {
                command.args(STDIO_ARGS);
            }
            command
                .env_clear()
                .envs(env)
                .current_dir(&launch.state_dir)
                .kill_on_drop(true);
            #[cfg(unix)]
            command.process_group(0);

            #[cfg(unix)]
            let mut overlay_host: Option<std::os::unix::net::UnixStream> = None;
            #[cfg(unix)]
            let mut overlay_child: Option<std::os::unix::net::UnixStream> = None;
            #[cfg(unix)]
            if launch.helper.is_some() {
                let (host_stream, child_stream) = overlay_channel_pair()
                    .map_err(|e| CuaError::Start(format!("overlay channel socketpair: {e}")))?;
                host_stream
                    .set_nonblocking(true)
                    .map_err(|e| CuaError::Start(format!("overlay channel nonblocking: {e}")))?;
                let child_fd = std::os::unix::io::AsRawFd::as_raw_fd(&child_stream);
                // Non-macOS Unix (test-only helper path; real macOS helpers use `macos_spawn`
                // above without `pre_exec`): bind `child_fd` onto fd 3 in the child only so
                // `FD_CLOEXEC` is never cleared in the parent process.
                // SAFETY: pre_exec runs in the forked child before exec; only async-signal-safe
                // libc functions (dup2, fcntl) are invoked.
                unsafe {
                    command.pre_exec(move || {
                        if child_fd != OVERLAY_CHILD_FD
                            && libc::dup2(child_fd, OVERLAY_CHILD_FD) < 0
                        {
                            return Err(std::io::Error::last_os_error());
                        }
                        let flags = libc::fcntl(OVERLAY_CHILD_FD, libc::F_GETFD);
                        if flags < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        if libc::fcntl(OVERLAY_CHILD_FD, libc::F_SETFD, flags & !libc::FD_CLOEXEC)
                            < 0
                        {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                overlay_host = Some(host_stream);
                overlay_child = Some(child_stream);
            }

            let builder = TokioChildProcess::builder(command).stderr(Stdio::piped());
            let spawned = spawn_locked(|| builder.spawn());
            #[cfg(unix)]
            drop(overlay_child);
            let (transport, stderr) = spawned.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            #[cfg(unix)]
            let (overlay_tx, overlay_tasks) = match overlay_host {
                Some(host_stream) => attach_overlay_channel(host_stream, callbacks, &overlay_acks),
                None => (None, OverlayTaskGuard(Vec::new())),
            };
            #[cfg(not(unix))]
            let (overlay_tx, overlay_tasks) = {
                let _ = callbacks;
                (None, OverlayTaskGuard(Vec::new()))
            };
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            let (eof, transport_eof) = tokio::sync::watch::channel(false);
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ()
                .serve(EofTransport {
                    inner: transport,
                    eof,
                })
                .await
                .map_err(|e| {
                    CuaError::Start(format!(
                        "startup_phase=metadata: MCP initialize failed: {e}"
                    ))
                })?;
            (pid, overlay_tx, overlay_tasks, client, transport_eof)
        };

        #[cfg(target_os = "macos")]
        let group = if child_lifecycle.is_some() {
            None
        } else {
            pid.map(ProcessGroup)
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let group = pid.map(ProcessGroup);
        #[cfg(not(unix))]
        let group: Option<ProcessGroup> = None;

        let version = client
            .peer_info()
            .and_then(|info| info.server_info.as_ref().map(|i| i.version.clone()))
            .unwrap_or_default();
        let helper = match &launch.helper {
            None => None,
            Some(app) => {
                let waited = tokio::time::Instant::now() + HELLO_WAIT;
                let seen = loop {
                    let seen = hello.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if seen.is_some() || tokio::time::Instant::now() >= waited {
                        break seen;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                };
                match seen {
                    Some(h) if h.bundle_id == app.bundle_id => {
                        // GOAT 2 never runs an older helper generation (owner 2026-12-05): its
                        // overlay acks lack `ok` (every screenshot fails closed) and it cannot
                        // serve private live frames.
                        if let Err(why) = super::super::helper::require_goat2_helper_features(&h) {
                            drop(overlay_tasks);
                            let _ = client.cancel().await;
                            return Err(CuaError::Start(why));
                        }
                        Some(h)
                    }
                    other => {
                        drop(overlay_tasks);
                        let _ = client.cancel().await;
                        return Err(CuaError::Start(format!(
                            "the computer use helper did not identify itself as {} ({other:?})",
                            app.bundle_id
                        )));
                    }
                }
            }
        };
        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);
        let driver = Self {
            backend: DriverBackend::McpStdio(client),
            manifest: std::sync::Mutex::new(AppliedDriverManifest {
                text: manifest_text.to_owned(),
                sha256: manifest_sha,
            }),
            manifest_state_dir: Some(launch.state_dir.clone()),
            advertised_tool_params: tokio::sync::OnceCell::new(),
            ax_revision_reads: tokio::sync::OnceCell::new(),
            pid,
            version,
            helper,
            abort_tx,
            abort_rx,
            #[cfg(not(target_os = "macos"))]
            transport_eof: Some(transport_eof),
            overlay_tx,
            overlay_seq: std::sync::atomic::AtomicU64::new(0),
            overlay_acks,
            _overlay_tasks: overlay_tasks,
            _group: group,
            #[cfg(target_os = "macos")]
            child_lifecycle,
            #[cfg(windows)]
            win_lifecycle,
            _active_helper,
            shared_session: None,
            mcp_flags: std::sync::atomic::AtomicU8::new(mcp_flags.to_bits()),
            #[cfg(test)]
            in_memory_test_driver: false,
        };
        if driver.version != launch.expected_version() {
            let got = driver.version.clone();
            driver.shutdown().await;
            return Err(CuaError::Version { got });
        }
        Ok(driver)
    }
}
