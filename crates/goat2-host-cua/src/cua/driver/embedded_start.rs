//! Starting a [CuaDriver] on the embedded driver daemon.

use super::*;

impl CuaDriver {
    pub(super) async fn start_embedded_daemon(
        launch: &DriverLaunch,
        manifest_text: &str,
        extra_env: &[(String, String)],
        phase: Option<&StartupPhaseTracker>,
        mcp_flags: McpSessionFlags,
    ) -> Result<Self, CuaError> {
        if launch.helper.is_some() {
            return Err(CuaError::Start(
                "embedded daemon transport is only supported for direct driver launches".into(),
            ));
        }
        let (_, manifest_sha) = launch
            .write_capability_manifest(manifest_text)
            .map_err(|e| CuaError::Start(format!("writing the capability manifest: {e}")))?;
        // Held until the driver answered, so nobody can swap the folder between check and use.
        let _state_dir_hold = win_token_guard::hold(&launch.state_dir)
            .map_err(|e| CuaError::Start(format!("checking the driver state folder: {e}")))?;
        let (endpoint, _endpoint_dir_lock) = prepare_daemon_endpoint_locked(&launch.state_dir)
            .map_err(|e| CuaError::Start(format!("preparing embedded daemon endpoint: {e}")))?;
        #[cfg(not(target_os = "linux"))]
        let env = launch.environment_with_extra(std::env::vars(), extra_env);
        #[cfg(target_os = "linux")]
        let env = launch.linux_environment_with_extra(extra_env).await?;

        #[cfg(all(test, target_os = "macos"))]
        let mut command =
            crate::cua::test_script::tokio_command_for_test_executable(&launch.executable);
        #[cfg(not(all(test, target_os = "macos")))]
        let mut command = tokio::process::Command::new(&launch.executable);
        // Windows: start suspended so the driver joins its kill-on-close job before it runs and
        // nothing it starts early (cua-driver-uia.exe, cua-cursor-theme.exe) escapes the job.
        #[cfg(windows)]
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window_with(
            &mut command,
            goat2_engine_api::spawn_guard::CREATE_SUSPENDED,
        );
        #[cfg(not(windows))]
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        command
            .args(daemon_args(&endpoint))
            .env_clear()
            .envs(env)
            .current_dir(&launch.state_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // The Windows driver takes a person's input, the end of a turn and cursor frames only from
        // the process named here. Unix drivers find their host among their own ancestors.
        #[cfg(windows)]
        command.env(
            "CUA_DRIVER_EMBEDDED_HOST_PID",
            std::process::id().to_string(),
        );
        #[cfg(unix)]
        command.process_group(0);

        let mut child = spawn_locked(|| command.spawn()).map_err(|e| {
            CuaError::Start(format!(
                "startup_phase={}: {}: {e}",
                DriverStartupPhase::Spawn.as_str(),
                launch.executable.display()
            ))
        })?;
        let liveness_stdin = std::sync::Arc::new(std::sync::Mutex::new(child.stdin.take()));
        #[cfg(windows)]
        let win_lifecycle = {
            let raw = child.raw_handle().ok_or_else(|| {
                let _ = child.start_kill();
                CuaError::Start("spawned Windows driver has no process handle".into())
            })?;
            let lifecycle = match win_process::WinChildLifecycle::attach_raw_handle(
                raw,
                liveness_stdin.clone(),
                Some(endpoint.clone()),
            ) {
                Ok(lc) => lc,
                Err(e) => {
                    let _ = child.start_kill();
                    return Err(CuaError::Start(format!(
                        "assigning Windows driver to Job Object: {e}"
                    )));
                }
            };
            // The driver joined its own job while suspended: only now may it run.
            if let Err(e) = goat2_engine_api::windows_job::resume_suspended(&child) {
                lifecycle.terminate_job();
                let _ = child.start_kill();
                return Err(CuaError::Start(format!(
                    "resuming the Windows driver after joining its Job Object: {e}"
                )));
            }
            Some(lifecycle)
        };
        if let Some(tracker) = phase {
            tracker.set(DriverStartupPhase::EndpointReady);
        }
        let pid = child.id();
        let hello: std::sync::Arc<std::sync::Mutex<Option<HelperHello>>> = Default::default();
        if let Some(stderr) = child.stderr.take() {
            spawn_stderr_reader(stderr, hello);
        }

        let group = {
            #[cfg(unix)]
            {
                pid.map(ProcessGroup)
            }
            #[cfg(not(unix))]
            {
                None
            }
        };

        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);
        let (eof_tx, eof_rx) = tokio::sync::watch::channel(false);
        let child_slot = std::sync::Arc::new(tokio::sync::Mutex::new(Some(child)));

        // Fail-closed metadata handshake before any tool call is allowed.
        let start_timeout = daemon_start_timeout();
        let handshake_deadline = tokio::time::Instant::now() + start_timeout;
        let metadata_req = DaemonRequest {
            method: "metadata".into(),
            name: None,
            args: None,
            session_id: None,
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        // Only Unix can see the socket file appear; the Windows named pipe has no file to probe.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut endpoint_ready = false;
        let metadata = loop {
            #[cfg(unix)]
            if !endpoint_ready && std::fs::symlink_metadata(Path::new(&endpoint)).is_ok() {
                endpoint_ready = true;
                if let Some(tracker) = phase {
                    tracker.set(DriverStartupPhase::Metadata);
                }
            }
            {
                let mut guard = child_slot.lock().await;
                if let Some(c) = guard.as_mut()
                    && let Ok(Some(status)) = c.try_wait()
                {
                    let _ = eof_tx.send_replace(true);
                    #[cfg(unix)]
                    remove_socket_if_socket(Path::new(&endpoint));
                    let current_phase = if endpoint_ready {
                        DriverStartupPhase::Metadata
                    } else {
                        DriverStartupPhase::EndpointReady
                    };
                    return Err(CuaError::Start(format!(
                        "startup_phase={}: embedded daemon exited before metadata handshake ({status})",
                        current_phase.as_str()
                    )));
                }
            }
            let remaining =
                handshake_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                drop(liveness_stdin);
                drop(group);
                #[cfg(windows)]
                if let Some(lc) = win_lifecycle.as_ref() {
                    lc.terminate_job();
                }
                #[cfg(unix)]
                remove_socket_if_socket(Path::new(&endpoint));
                let current_phase = if endpoint_ready {
                    DriverStartupPhase::Metadata
                } else {
                    DriverStartupPhase::EndpointReady
                };
                return Err(CuaError::Start(format!(
                    "startup_phase={}: embedded daemon did not answer metadata within {}s",
                    current_phase.as_str(),
                    start_timeout.as_secs()
                )));
            }
            let attempt_deadline =
                tokio::time::Instant::now() + remaining.min(Duration::from_millis(250));
            match daemon_exchange_raw_with_phase(&endpoint, &metadata_req, attempt_deadline, phase)
                .await
            {
                Ok(resp) if resp.ok => {
                    if !endpoint_ready && let Some(tracker) = phase {
                        tracker.set(DriverStartupPhase::Metadata);
                    }
                    let Some(result) = resp.result else {
                        drop(liveness_stdin);
                        drop(group);
                        #[cfg(windows)]
                        if let Some(lc) = win_lifecycle.as_ref() {
                            lc.terminate_job();
                        }
                        #[cfg(unix)]
                        remove_socket_if_socket(Path::new(&endpoint));
                        return Err(CuaError::Start(
                            "embedded daemon metadata response omitted result".into(),
                        ));
                    };
                    match serde_json::from_value::<DaemonMetadata>(result) {
                        Ok(meta) => break meta,
                        Err(e) => {
                            drop(liveness_stdin);
                            drop(group);
                            #[cfg(windows)]
                            if let Some(lc) = win_lifecycle.as_ref() {
                                lc.terminate_job();
                            }
                            #[cfg(unix)]
                            remove_socket_if_socket(Path::new(&endpoint));
                            return Err(CuaError::Start(format!(
                                "invalid embedded daemon metadata payload: {e}"
                            )));
                        }
                    }
                }
                Ok(resp) => {
                    drop(liveness_stdin);
                    drop(group);
                    #[cfg(windows)]
                    if let Some(lc) = win_lifecycle.as_ref() {
                        lc.terminate_job();
                    }
                    #[cfg(unix)]
                    remove_socket_if_socket(Path::new(&endpoint));
                    return Err(CuaError::Start(format!(
                        "embedded daemon metadata request failed: {}",
                        resp.error.unwrap_or_else(|| "unknown error".into())
                    )));
                }
                Err(DaemonExchangeError::Transport(_) | DaemonExchangeError::TimedOut) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(DaemonExchangeError::Protocol(reason)) => {
                    drop(liveness_stdin);
                    drop(group);
                    #[cfg(windows)]
                    if let Some(lc) = win_lifecycle.as_ref() {
                        lc.terminate_job();
                    }
                    #[cfg(unix)]
                    remove_socket_if_socket(Path::new(&endpoint));
                    return Err(CuaError::Start(format!(
                        "embedded daemon metadata protocol error: {reason}"
                    )));
                }
                Err(DaemonExchangeError::Aborted) => {
                    drop(liveness_stdin);
                    drop(group);
                    #[cfg(windows)]
                    if let Some(lc) = win_lifecycle.as_ref() {
                        lc.terminate_job();
                    }
                    #[cfg(unix)]
                    remove_socket_if_socket(Path::new(&endpoint));
                    return Err(CuaError::Start("embedded daemon startup aborted".into()));
                }
            }
        };

        let driver = Self {
            backend: DriverBackend::EmbeddedDaemon(EmbeddedDaemonClient {
                endpoint,
                liveness_stdin,
                child: child_slot,
                closed: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                eof_tx,
                eof_rx,
                reads: window_reads::WindowReads::new(&metadata.capabilities, &launch.state_dir),
            }),
            manifest: std::sync::Mutex::new(AppliedDriverManifest {
                text: manifest_text.to_owned(),
                sha256: manifest_sha,
            }),
            manifest_state_dir: Some(launch.state_dir.clone()),
            advertised_tool_params: tokio::sync::OnceCell::new(),
            ax_revision_reads: tokio::sync::OnceCell::new(),
            pid,
            version: metadata.driver_version.clone(),
            helper: None,
            abort_tx,
            abort_rx,
            #[cfg(not(target_os = "macos"))]
            transport_eof: None,
            overlay_tx: None,
            overlay_seq: std::sync::atomic::AtomicU64::new(0),
            overlay_acks: Default::default(),
            _overlay_tasks: OverlayTaskGuard(Vec::new()),
            _group: group,
            #[cfg(target_os = "macos")]
            child_lifecycle: None,
            #[cfg(windows)]
            win_lifecycle,
            _active_helper: None,
            shared_session: None,
            mcp_flags: std::sync::atomic::AtomicU8::new(mcp_flags.to_bits()),
            window_privacy: Default::default(),
            #[cfg(test)]
            in_memory_test_driver: false,
        };

        if !metadata.embedded {
            driver.shutdown().await;
            return Err(CuaError::Start(
                "computer use daemon reported embedded=false; refusing non-embedded daemon".into(),
            ));
        }
        if metadata.driver_version != launch.expected_version() {
            let got = metadata.driver_version;
            driver.shutdown().await;
            return Err(CuaError::Version { got });
        }
        Ok(driver)
    }
}
