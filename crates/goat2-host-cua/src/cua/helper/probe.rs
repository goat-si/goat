//! Probing a helper: the stderr drain, the hello greeting and the permission grant probes.

use super::*;

/// Maximum bounded helper stderr diagnostics captured per probe.
pub(super) const MAX_STDERR_BYTES: usize = 4096;
pub(super) const MAX_STDERR_LINES: usize = 32;

/// Drains a helper child's stderr into a bounded single-line sanitized diagnostic string so the
/// pipe never fills and stderr grant-read diagnostics are never silently discarded.
pub fn spawn_stderr_drain(
    stderr: Option<tokio::process::ChildStderr>,
) -> tokio::task::JoinHandle<Option<String>> {
    tokio::spawn(async move {
        let stderr = stderr?;
        let mut reader = BufReader::new(stderr);
        let mut out = String::new();
        let mut lines = 0usize;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    lines += 1;
                    if lines > MAX_STDERR_LINES || out.len() >= MAX_STDERR_BYTES {
                        continue;
                    }
                    let line = String::from_utf8_lossy(&buf);
                    let cleaned: String = line
                        .chars()
                        .map(|c| {
                            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                                ' '
                            } else {
                                c
                            }
                        })
                        .collect();
                    let trimmed = cleaned.trim();
                    if !trimmed.is_empty() {
                        tracing::debug!(
                            target: "goat2_host::cua::helper",
                            "helper stderr: {trimmed}"
                        );
                        if !out.is_empty() {
                            out.push_str(" | ");
                        }
                        let remaining = MAX_STDERR_BYTES.saturating_sub(out.len());
                        out.extend(trimmed.chars().take(remaining));
                    }
                }
            }
        }
        (!out.is_empty()).then_some(out)
    })
}

pub async fn finish_stderr_drain(task: tokio::task::JoinHandle<Option<String>>) -> Option<String> {
    match tokio::time::timeout(Duration::from_millis(200), task).await {
        Ok(Ok(diag)) => diag,
        _ => None,
    }
}

/// One answer line is at most this long.
pub(super) const MAX_LINE: usize = 1 << 20;

/// Timeout for helper greeting / grant probes during discovery and installation.
pub(super) const PROBE_DEADLINE: Duration = Duration::from_secs(10);

/// Timeout for copying a helper bundle with `ditto`.
#[cfg(target_os = "macos")]
pub(super) const COPY_TIMEOUT: Duration = Duration::from_secs(60);

/// Timeout for reading `cua-driver --version`.
#[cfg(target_os = "macos")]
pub(super) const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

pub fn helper_command(executable: &Path) -> tokio::process::Command {
    #[cfg(all(test, target_os = "macos"))]
    let mut command = crate::cua::test_script::tokio_command_for_test_executable(executable);
    #[cfg(not(all(test, target_os = "macos")))]
    let mut command = tokio::process::Command::new(executable);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    command
        .env_clear()
        .envs(std::env::vars().filter(|(k, _)| {
            [
                "PATH",
                "HOME",
                "USER",
                "LOGNAME",
                "SHELL",
                "TMPDIR",
                "LANG",
                "GOAT2_CUA_PRIVATE_MODE",
            ]
            .contains(&k.as_str())
        }))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Its own process group, terminated with this read. Unix only.
    #[cfg(unix)]
    command.process_group(0);
    command
}

/// Parses a protocol 1 greeting line or a helper refusal line.
pub(super) fn parse_greeting_line(
    line: &str,
    expected_bundle_id: &str,
) -> Result<HelperHello, HelperProbeError> {
    if line.len() > MAX_LINE {
        return Err(HelperProbeError::InvalidHello(
            "hello line exceeds limit".into(),
        ));
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|_| HelperProbeError::InvalidHello("non-JSON greeting".into()))?;
    match value.get("type").and_then(Value::as_str) {
        Some("refused") => {
            let reason = value
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("refused")
                .to_owned();
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the helper refused this host")
                .to_owned();
            Err(HelperProbeError::Refused { reason, message })
        }
        Some("hello") => {
            let protocol = value.get("protocol").and_then(Value::as_u64);
            if protocol != Some(HELPER_PROTOCOL_VERSION) {
                return Err(HelperProbeError::InvalidHello(format!(
                    "expected protocol {HELPER_PROTOCOL_VERSION}, got {protocol:?}"
                )));
            }
            let pid = value
                .get("pid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .ok_or_else(|| HelperProbeError::InvalidHello("missing or invalid pid".into()))?;
            let bundle_id = value
                .get("bundleId")
                .and_then(Value::as_str)
                .ok_or_else(|| HelperProbeError::InvalidHello("missing bundleId".into()))?;
            if bundle_id != expected_bundle_id {
                return Err(HelperProbeError::InvalidHello(format!(
                    "expected bundleId {expected_bundle_id}, got {bundle_id}"
                )));
            }
            Ok(HelperHello {
                pid,
                bundle_id: bundle_id.to_owned(),
                features: hello_features(&value),
                accessibility: value.get("accessibility").and_then(Value::as_bool),
                screen_recording: value.get("screenRecording").and_then(Value::as_bool),
                input_monitoring: value.get("inputMonitoring").and_then(Value::as_bool),
            })
        }
        other => Err(HelperProbeError::InvalidHello(format!(
            "unexpected greeting type {other:?}"
        ))),
    }
}

/// Start a helper executable in service mode (no `--mcp`), verify its protocol 1 greeting
/// (`type == "hello"`, `protocol == 1`, `bundleId == expected_bundle_id`), and close it cleanly.
pub async fn probe_hello(
    executable: &Path,
    expected_bundle_id: &str,
    deadline: tokio::time::Instant,
) -> Result<HelperHello, HelperProbeError> {
    let mut command = helper_command(executable);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
        .map_err(|e| HelperProbeError::Spawn(e.to_string()))?;
    let _group = child.id().map(crate::cua::driver::ProcessGroup);
    let stdin = child.stdin.take();
    let stderr_task = spawn_stderr_drain(child.stderr.take());
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let mut lines = BufReader::new(stdout).lines();
    let result = match tokio::time::timeout_at(deadline, lines.next_line()).await {
        Err(_) => Err(HelperProbeError::Timeout { stderr: None }),
        Ok(Err(_)) | Ok(Ok(None)) => Err(HelperProbeError::Closed { stderr: None }),
        Ok(Ok(Some(line))) => parse_greeting_line(&line, expected_bundle_id),
    };
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let stderr = finish_stderr_drain(stderr_task).await;
    match result {
        Ok(hello) => Ok(hello),
        Err(err) => {
            let enriched = err.with_stderr(stderr);
            tracing::warn!(
                target: "goat2_host::cua::helper",
                "helper hello probe failed for {expected_bundle_id}: {enriched}"
            );
            Err(enriched)
        }
    }
}

/// Ask a fresh helper for its grants in a single pass (`settle: false`); with `prompt`, macOS
/// shows its prompts for the missing ones first. Returns a typed [HelperProbeError] when the
/// helper does not start, times out, closes early, refuses the host, or answers an unreadable
/// payload, keeping helper failures strictly distinct from missing grants.
pub async fn probe_grants(
    app: &HelperApp,
    prompt: bool,
    deadline: tokio::time::Instant,
) -> Result<HelperGrants, HelperProbeError> {
    probe_grants_with_settle(app, prompt, false, deadline).await
}

/// Like [probe_grants], allowing callers to explicitly choose whether the helper runs its
/// multi-read grant-settling loop (`settle: true`) or answers single-pass (`settle: false`).
pub async fn probe_grants_with_settle(
    app: &HelperApp,
    prompt: bool,
    settle: bool,
    deadline: tokio::time::Instant,
) -> Result<HelperGrants, HelperProbeError> {
    let mut command = helper_command(&app.executable);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child =
        goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).map_err(|e| {
            tracing::warn!(target: "goat2_host::cua::helper", "helper start: {e}");
            HelperProbeError::Spawn(e.to_string())
        })?;
    let _group = child.id().map(crate::cua::driver::ProcessGroup);
    let stderr_task = spawn_stderr_drain(child.stderr.take());
    let Some(mut stdin) = child.stdin.take() else {
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        let stderr = finish_stderr_drain(stderr_task).await;
        return Err(HelperProbeError::Closed { stderr });
    };
    let mut lines = BufReader::new(stdout).lines();
    let answer = match tokio::time::timeout_at(deadline, async {
        let first = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => return Err(HelperProbeError::Closed { stderr: None }),
        };
        // An older helper generation never gets the permissions request (with `prompt` it would
        // put up macOS prompts for a helper GOAT 2 refuses to run).
        parse_greeting_line(&first, &app.bundle_id)
            .and_then(|hello| {
                require_goat2_helper_features(&hello).map_err(HelperProbeError::InvalidHello)
            })
            .inspect_err(|err| {
                tracing::warn!(
                    target: "goat2_host::cua::helper",
                    "helper greeting failed for {}: {err}",
                    app.bundle_id
                );
            })?;
        let request = json!({
            "id": "grants",
            "method": "permissions",
            "params": {"prompt": prompt, "settle": settle}
        });
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| HelperProbeError::Closed { stderr: None })?;
        stdin
            .flush()
            .await
            .map_err(|_| HelperProbeError::Closed { stderr: None })?;
        loop {
            let line = match lines.next_line().await {
                Ok(Some(line)) => line,
                Ok(None) | Err(_) => return Err(HelperProbeError::Closed { stderr: None }),
            };
            if line.len() > MAX_LINE {
                return Err(HelperProbeError::InvalidReply(
                    "reply line exceeds limit".into(),
                ));
            }
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("id").and_then(Value::as_str) != Some("grants") {
                continue;
            }
            let Some(result) = value.get("result") else {
                return Err(HelperProbeError::InvalidReply(
                    "missing result object".into(),
                ));
            };
            let Some(accessibility) = result.get("accessibility").and_then(Value::as_bool) else {
                return Err(HelperProbeError::InvalidReply(
                    "missing accessibility flag".into(),
                ));
            };
            let Some(screen_recording) = result.get("screenRecording").and_then(Value::as_bool)
            else {
                return Err(HelperProbeError::InvalidReply(
                    "missing screenRecording flag".into(),
                ));
            };
            let input_monitoring = result
                .get("inputMonitoring")
                .or_else(|| result.get("input_monitoring"))
                .and_then(Value::as_bool);
            let settled = result.get("settled").and_then(Value::as_bool);
            let waited_ms = result
                .get("waitedMs")
                .or_else(|| result.get("waited_ms"))
                .and_then(Value::as_u64);
            let accessibility_reads = result
                .get("accessibilityReads")
                .or_else(|| result.get("accessibility_reads"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            let screen_recording_reads = result
                .get("screenRecordingReads")
                .or_else(|| result.get("screen_recording_reads"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            return Ok(HelperGrants {
                accessibility,
                screen_recording,
                input_monitoring,
                settled,
                waited_ms,
                accessibility_reads,
                screen_recording_reads,
                stderr_diagnostics: None,
            });
        }
    })
    .await
    {
        Ok(res) => res,
        Err(_) => Err(HelperProbeError::Timeout { stderr: None }),
    };
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let stderr = finish_stderr_drain(stderr_task).await;
    match answer {
        Ok(mut grants) => {
            grants.stderr_diagnostics = stderr;
            tracing::debug!(
                target: "goat2_host::cua::helper",
                bundle_id = %app.bundle_id,
                prompt,
                settle,
                accessibility = grants.accessibility,
                screen_recording = grants.screen_recording,
                input_monitoring = ?grants.input_monitoring,
                settled = ?grants.settled,
                waited_ms = ?grants.waited_ms,
                accessibility_reads = ?grants.accessibility_reads,
                screen_recording_reads = ?grants.screen_recording_reads,
                stderr_diagnostics = ?grants.stderr_diagnostics,
                "helper grant probe completed"
            );
            Ok(grants)
        }
        Err(err) => {
            let enriched = err.with_stderr(stderr);
            tracing::warn!(
                target: "goat2_host::cua::helper",
                "helper grants probe failed for {}: {enriched}",
                app.bundle_id
            );
            Err(enriched)
        }
    }
}

/// Ask a fresh helper for its grants; with `prompt`, macOS shows its prompts for the missing
/// ones first. None when the helper does not start, refuses, or answers nothing usable by
/// `deadline`.
pub async fn grants(
    app: &HelperApp,
    prompt: bool,
    deadline: tokio::time::Instant,
) -> Option<HelperGrants> {
    probe_grants(app, prompt, deadline).await.ok()
}

/// Path to the bundled `cua-driver` binary inside a macOS helper `.app`.
pub fn helper_driver_path(bundle: &Path) -> PathBuf {
    bundle
        .join("Contents")
        .join("Resources")
        .join("cua-driver")
        .join("cua-driver")
}
