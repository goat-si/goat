//! The client for one helper service connection: bounded reads and in-flight RPCs.

use super::*;

/// Timeout for service-mode `hello`, `openSession`, `stopSession`, `closeSession` RPCs.
pub(super) const SHARED_SERVICE_RPC_TIMEOUT: Duration = Duration::from_secs(5);

/// Bounded timeout for best-effort `closeSession` when sibling sessions remain active.
pub(super) const SHARED_SERVICE_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Maximum bytes read for a single `SessionSocket` handshake line (`challenge` / `attached`).
#[cfg(unix)]
pub(super) const SESSION_SOCKET_HANDSHAKE_LINE_MAX: usize = 4096;

/// Session attachment coordinates returned by `openSession` on a shared `GOAT Computer Use.app`
/// service process (`DF-106`, matching `AgentSessions.swift` + `SessionSocket.swift`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionDescriptor {
    pub session_id: String,
    pub socket_path: PathBuf,
    pub launch: String,
    pub token: String,
    pub service_pid: u32,
    pub generation: u64,
    pub executable: PathBuf,
    pub bundle_id: String,
    pub features: Vec<String>,
}

/// Metadata returned in `{"type":"attached",...}` after authenticating a session socket channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedSessionInfo {
    pub channel: String,
    pub service_pid: u32,
    pub driver_pid: Option<u32>,
    pub generation: u64,
    pub bundle_id: Option<String>,
}

/// Reads one `\n`-terminated UTF-8 line from `reader` bounded to `max_bytes` so a misbehaving
/// helper can never cause unbounded memory allocation (`MAX_LINE` guard).
pub(super) async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let mut limited = reader.take((max_bytes + 1) as u64);
    let n = limited
        .read_until(b'\n', &mut buf)
        .await
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes || (!buf.ends_with(b"\n") && buf.len() >= max_bytes) {
        return Err(format!("response line exceeded {max_bytes} bytes"));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| format!("response line was not valid UTF-8: {e}"))
}

/// Why a helper request gave no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceCallError {
    /// Nothing was written to the helper.
    NotSent(String),
    /// The helper answered with this error.
    Refused { code: String, message: String },
    /// The request was written, at least in part, and no answer to it came back.
    NoAnswer(String),
}

/// Live stdio JSON-RPC connection to a single service-mode helper process.
pub(super) struct HelperServiceClient {
    pub(super) executable: PathBuf,
    pub(super) bundle_id: String,
    pub(super) generation: u64,
    pub(super) hello: HelperHello,
    pub(super) child: tokio::process::Child,
    pub(super) stdin: Option<tokio::process::ChildStdin>,
    pub(super) stdout: BufReader<tokio::process::ChildStdout>,
    pub(super) stderr_task: Option<tokio::task::JoinHandle<Option<String>>>,
    pub(super) next_id: u64,
    pub(super) invalidated: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) _peer_lock: Option<HelperPeerLockGuard>,
    /// The service's whole process tree (Windows job; Unix uses the helper's own process group).
    pub(super) tree: goat2_engine_api::spawn_guard::ProcessTree,
}

/// RAII guard armed across an in-flight stdio JSON-RPC request. If the request future is dropped
/// or cancelled mid-await (after writing to stdin and before reading the matching reply), the
/// guard marks the stdio connection invalidated so subsequent callers never reuse a desynced pipe
/// or block on `closeSession` against a stalled helper (C-Gate R3).
pub(super) struct InFlightRpcGuard {
    pub(super) invalidated: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) armed: bool,
}

impl InFlightRpcGuard {
    pub(super) fn arm(
        invalidated: std::sync::Arc<std::sync::atomic::AtomicBool>,
        service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        Self {
            invalidated,
            service_alive,
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InFlightRpcGuard {
    fn drop(&mut self) {
        if self.armed {
            self.invalidated
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.service_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

impl Drop for HelperServiceClient {
    fn drop(&mut self) {
        self.service_alive
            .store(false, std::sync::atomic::Ordering::SeqCst);
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

impl HelperServiceClient {
    pub(super) async fn spawn(
        app: &HelperApp,
        generation: u64,
        service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Self, String> {
        let peer_lock = if app.source == HelperSource::Installed {
            app.app.parent().and_then(|root| {
                acquire_helper_peer_lock(root, None, Some("goat2-host-service")).ok()
            })
        } else {
            None
        };
        let mut command = helper_command(&app.executable);
        let (mut child, tree) =
            goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |command| {
                goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            })
            .map_err(|e| format!("failed to start shared helper service: {e}"))?;
        // Drain stderr continuously from spawn so the OS pipe buffer never fills and deadlocks
        // the shared helper service (C-Gate P1).
        let stderr_task = spawn_stderr_drain(child.stderr.take());
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = finish_stderr_drain(stderr_task).await;
            return Err("shared helper stdin unavailable".to_owned());
        };
        let Some(stdout) = child.stdout.take() else {
            drop(stdin);
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = finish_stderr_drain(stderr_task).await;
            return Err("shared helper stdout unavailable".to_owned());
        };
        let mut reader = BufReader::new(stdout);
        let deadline = tokio::time::Instant::now() + SHARED_SERVICE_RPC_TIMEOUT;
        let greeting_res =
            tokio::time::timeout_at(deadline, read_bounded_line(&mut reader, MAX_LINE)).await;
        let greeting_line = match greeting_res {
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) => {
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = finish_stderr_drain(stderr_task).await;
                return Err("shared helper service closed stdout before hello".to_owned());
            }
            Ok(Err(e)) => {
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = finish_stderr_drain(stderr_task).await;
                return Err(format!("shared helper service hello read failed: {e}"));
            }
            Err(_) => {
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = finish_stderr_drain(stderr_task).await;
                return Err("shared helper service hello timed out".to_owned());
            }
        };
        let hello = match parse_greeting_line(greeting_line.trim(), &app.bundle_id)
            .map_err(|e| e.to_string())
            .and_then(|h| {
                require_goat2_helper_features(&h)?;
                Ok(h)
            }) {
            Ok(h) => h,
            Err(err) => {
                drop(stdin);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = finish_stderr_drain(stderr_task).await;
                return Err(err);
            }
        };
        service_alive.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(Self {
            executable: app.executable.clone(),
            bundle_id: app.bundle_id.clone(),
            generation,
            hello,
            child,
            stdin: Some(stdin),
            stdout: reader,
            stderr_task: Some(stderr_task),
            next_id: 0,
            invalidated: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            service_alive,
            _peer_lock: peer_lock,
            tree,
        })
    }

    pub(super) fn is_invalidated(&self) -> bool {
        self.invalidated.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn is_alive(&mut self) -> bool {
        if self.is_invalidated() {
            self.service_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
            return false;
        }
        let alive = matches!(self.child.try_wait(), Ok(None));
        if !alive {
            self.service_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        alive
    }

    pub(super) async fn request_with_timeout(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.request_checked(method, params, timeout)
            .await
            .map_err(|error| match error {
                ServiceCallError::NotSent(message) | ServiceCallError::NoAnswer(message) => message,
                ServiceCallError::Refused { code, message } => {
                    format!("{method} failed: {code}: {message}")
                }
            })
    }

    /// [Self::request_with_timeout], saying whether the helper can have acted on a failed request.
    pub(super) async fn request_checked(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ServiceCallError> {
        if self.is_invalidated() {
            return Err(ServiceCallError::NotSent(format!(
                "shared helper client invalidated before {method}"
            )));
        }
        self.next_id = self.next_id.saturating_add(1);
        let req_id = format!("svc-{}", self.next_id);
        let line = json!({
            "id": req_id,
            "method": method,
            "params": params,
        });
        let payload = format!("{line}\n");
        let deadline = tokio::time::Instant::now() + timeout;
        // Arm before writing to stdin so dropping/cancelling this future mid-await marks the
        // client invalidated and `service_alive = false` immediately.
        let mut in_flight =
            InFlightRpcGuard::arm(self.invalidated.clone(), self.service_alive.clone());
        let outcome = tokio::time::timeout_at(deadline, async {
            let stdin = self.stdin.as_mut().ok_or_else(|| {
                ServiceCallError::NoAnswer(format!("shared helper stdin closed before {method}"))
            })?;
            stdin.write_all(payload.as_bytes()).await.map_err(|e| {
                ServiceCallError::NoAnswer(format!("shared helper write {method}: {e}"))
            })?;
            stdin.flush().await.map_err(|e| {
                ServiceCallError::NoAnswer(format!("shared helper flush {method}: {e}"))
            })?;
            loop {
                let raw = match read_bounded_line(&mut self.stdout, MAX_LINE).await {
                    Ok(Some(line)) => line,
                    Ok(None) => {
                        return Err(ServiceCallError::NoAnswer(format!(
                            "shared helper closed stdout while awaiting {method}"
                        )));
                    }
                    Err(e) => {
                        return Err(ServiceCallError::NoAnswer(format!(
                            "shared helper read {method}: {e}"
                        )));
                    }
                };
                let Ok(value) = serde_json::from_str::<Value>(raw.trim()) else {
                    continue;
                };
                if value.get("id").and_then(Value::as_str) != Some(req_id.as_str()) {
                    // Unsolicited notification (e.g. `sessionDriverExited`); keep reading.
                    continue;
                }
                if let Some(err) = value.get("error") {
                    let text = |key: &str, missing: &str| {
                        err.get(key)
                            .and_then(Value::as_str)
                            .unwrap_or(missing)
                            .to_owned()
                    };
                    return Err(ServiceCallError::Refused {
                        code: text("code", "unknown"),
                        message: text("message", "helper service error"),
                    });
                }
                return Ok(value.get("result").cloned().unwrap_or(Value::Null));
            }
        })
        .await;
        match outcome {
            Ok(Ok(val)) => {
                in_flight.disarm();
                Ok(val)
            }
            Ok(Err(error)) => {
                // Structured JSON-RPC error keeps stream framing intact (do not invalidate).
                if matches!(error, ServiceCallError::Refused { .. }) {
                    in_flight.disarm();
                }
                Err(error)
            }
            Err(_) => {
                // Keep `in_flight` armed so dropping it invalidates the client and prevents a late
                // reply from desynchronizing subsequent RPCs.
                Err(ServiceCallError::NoAnswer(format!(
                    "shared helper RPC {method} timed out"
                )))
            }
        }
    }

    pub(super) async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.request_with_timeout(method, params, SHARED_SERVICE_RPC_TIMEOUT)
            .await
    }

    pub(super) async fn open_session_with_flags(
        &mut self,
        session_id: &str,
        token: &str,
        manifest_path: &Path,
        environment: &[(String, String)],
        mcp_flags: crate::cua::driver::McpSessionFlags,
    ) -> Result<AgentSessionDescriptor, String> {
        let env_list: Vec<Value> = environment
            .iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect();
        let mut params = serde_json::Map::new();
        params.insert("sessionId".into(), json!(session_id));
        params.insert("token".into(), json!(token));
        params.insert(
            "capabilityManifestPath".into(),
            json!(manifest_path.to_string_lossy()),
        );
        params.insert("environment".into(), Value::Array(env_list));
        if mcp_flags.compact {
            params.insert("compact".into(), json!(true));
        }
        if mcp_flags.read_only {
            params.insert("readOnly".into(), json!(true));
        }
        let result = self.request("openSession", Value::Object(params)).await?;
        let socket_path = result
            .get("socketPath")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "openSession reply missing socketPath".to_owned())?;
        let launch = result
            .get("launch")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "openSession reply missing launch token".to_owned())?;
        let service_pid = result
            .get("servicePid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(self.hello.pid);
        Ok(AgentSessionDescriptor {
            session_id: session_id.to_owned(),
            socket_path: PathBuf::from(socket_path),
            launch: launch.to_owned(),
            token: token.to_owned(),
            service_pid,
            generation: self.generation,
            executable: self.executable.clone(),
            bundle_id: self.bundle_id.clone(),
            features: self.hello.features.clone(),
        })
    }

    pub(super) async fn stop_session(&mut self, session_id: &str) -> Result<bool, String> {
        let result = self
            .request("stopSession", json!({ "sessionId": session_id }))
            .await?;
        Ok(result
            .get("stopped")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    pub(super) async fn close_session_with_timeout(
        &mut self,
        session_id: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        let _ = self
            .request_with_timeout("closeSession", json!({ "sessionId": session_id }), timeout)
            .await?;
        Ok(())
    }

    pub(super) async fn shutdown(mut self) {
        self.service_alive
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = self.stdin.take();
        let pid = self.child.id();
        if !self.is_invalidated() {
            // Give the service a moment to end on stdin EOF, without reaping it: the unreaped
            // leader keeps its process group id ours until the group is signalled below.
            let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
            while tokio::time::Instant::now() < deadline
                && pid.is_some_and(|pid| !leader_exited_unreaped(pid))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        // End everything the service started (its drivers and their children), not only the
        // leader: on Unix the group while its leader is unreaped, on Windows the job.
        #[cfg(unix)]
        if let Some(pid) = pid {
            drop(crate::cua::driver::ProcessGroup(pid));
        }
        self.tree.kill(&mut self.child);
        let _ = self.child.wait().await;
        if let Some(task) = self.stderr_task.take() {
            let _ = finish_stderr_drain(task).await;
        }
    }
}

/// Whether our child `pid` has exited but is not reaped yet (waitid with WNOWAIT reaps nothing).
/// Elsewhere than Unix: false (the caller only waits a bounded time).
fn leader_exited_unreaped(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: siginfo_t is plain data, zeroed is a valid value; waitid only writes it.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: a read of this process's own child state; nothing is reaped (WNOWAIT).
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                libc::id_t::from(pid),
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        // SAFETY: si_pid is set by waitid for P_PID; 0 means no state change yet.
        r != 0 || unsafe { info.si_pid() } != 0
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// One short-lived service, not an agent session. The launcher verifies its parent and
/// the service's greeting must match the signed helper we resolved. Never log the reply.
#[cfg(target_os = "macos")]
pub(crate) async fn desktop_windows(app: &HelperApp) -> Option<Value> {
    let mut client = HelperServiceClient::spawn(app, 0, Default::default())
        .await
        .ok()?;
    let reply = if (1..=i32::MAX as u32).contains(&client.hello.pid)
        && client.hello.features.iter().any(|f| f == "desktopWindows")
    {
        client.request("desktopWindows", json!({})).await.ok()
    } else {
        None
    };
    client.shutdown().await;
    reply
}
