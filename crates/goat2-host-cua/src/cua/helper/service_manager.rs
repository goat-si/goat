//! The shared helper service manager, its session leases and attaching a session channel.

use super::*;

pub(super) struct SharedServiceEntry {
    pub(super) client: std::sync::Arc<tokio::sync::Mutex<Option<HelperServiceClient>>>,
    pub(super) executable: PathBuf,
    pub(super) claims: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub(super) service_alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) generation: u64,
}

impl SharedServiceEntry {
    /// Atomically decrements `claims` and shuts down the underlying `HelperServiceClient` ONLY
    /// when `claims` reaches `0` while holding `self.client.lock()` (eliminating the race where a
    /// failing or closing caller kills a live helper service reused by a concurrent sibling).
    pub(super) async fn release_claim_and_maybe_shutdown(&self, close_session_id: Option<&str>) {
        let to_shutdown = {
            let mut guard = self.client.lock().await;
            // Decrement `claims` FIRST under `self.client.lock()` so no sibling can increment
            // `claims` concurrently and so the last claim skips `closeSession` completely, going
            // straight to immediate shutdown + peer-lock release (C-Gate R3).
            let prev = self
                .claims
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            if prev <= 1 && self.claims.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                self.service_alive
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                guard.take()
            } else {
                if let (Some(sid), Some(client)) = (close_session_id, guard.as_mut())
                    && !client.is_invalidated()
                {
                    let _ = client
                        .close_session_with_timeout(sid, SHARED_SERVICE_CLOSE_TIMEOUT)
                        .await;
                }
                None
            }
        };
        if let Some(client) = to_shutdown {
            client.shutdown().await;
        }
    }
}

/// RAII guard for a provisional claim taken before awaiting `openSession`. Guarantees that if
/// `open_agent_session` is cancelled or dropped mid-await, the claim is released under
/// `entry.client.lock()` and the helper service + peer lock are never leaked (C-Gate P1).
pub(super) struct ProvisionalClaimGuard {
    pub(super) entry: Option<std::sync::Arc<SharedServiceEntry>>,
    pub(super) session_id: Option<String>,
}

/// A claim on a running helper service without a session ([HelperServiceManager::hold_active_service]).
pub struct ServiceHold {
    _claim: ProvisionalClaimGuard,
}

impl ProvisionalClaimGuard {
    pub(super) fn new(entry: std::sync::Arc<SharedServiceEntry>, session_id: String) -> Self {
        Self {
            entry: Some(entry),
            session_id: Some(session_id),
        }
    }

    /// Keeps the claim: returns its entry, or `None` when the claim was already disarmed.
    pub(super) fn disarm(&mut self) -> Option<std::sync::Arc<SharedServiceEntry>> {
        self.session_id = None;
        self.entry.take()
    }

    pub(super) async fn release(mut self, send_close_session: bool) {
        if let Some(entry) = self.entry.take() {
            let sid = if send_close_session {
                self.session_id.take()
            } else {
                self.session_id = None;
                None
            };
            entry.release_claim_and_maybe_shutdown(sid.as_deref()).await;
        }
    }
}

impl Drop for ProvisionalClaimGuard {
    fn drop(&mut self) {
        let Some(entry) = self.entry.take() else {
            return;
        };
        let session_id = self.session_id.take();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                entry
                    .release_claim_and_maybe_shutdown(session_id.as_deref())
                    .await;
            });
        } else {
            let prev = entry
                .claims
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            if prev <= 1 {
                entry
                    .service_alive
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                if let Ok(mut guard) = entry.client.try_lock() {
                    let _ = guard.take();
                }
            }
        }
    }
}

/// Lock-free liveness and emergency-stop control handle for an active shared-service session
/// (`DriverKillHandle` / `CuaDriver::is_child_running`, C-Gate P1).
#[derive(Clone)]
pub struct SharedSessionHandle {
    pub(super) session_id: String,
    pub(super) entry: std::sync::Arc<SharedServiceEntry>,
    pub(super) session_stopped: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SharedSessionHandle {
    /// True while this session has not been stopped/closed AND the backing shared helper service
    /// is still alive. Never calls `waitid` on a grandchild driver PID.
    pub fn is_alive(&self) -> bool {
        if self
            .session_stopped
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return false;
        }
        if !self
            .entry
            .service_alive
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return false;
        }
        if let Ok(mut guard) = self.entry.client.try_lock()
            && !guard.as_mut().is_some_and(HelperServiceClient::is_alive)
        {
            self.entry
                .service_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Immediately marks this session stopped and dispatches `stopSession` to the shared helper
    /// service so physical Esc / emergency stop terminates only this session's driver cleanly.
    pub fn stop_now(&self) {
        if self
            .session_stopped
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let entry = self.entry.clone();
        let session_id = self.session_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut guard = entry.client.lock().await;
                if let Some(client) = guard.as_mut()
                    && !client.is_invalidated()
                {
                    let _ = client.stop_session(&session_id).await;
                }
            });
        }
    }
}

/// Process-wide manager that shares one live `GOAT Computer Use.app` service per channel
/// (`bundle_id`, `executable`) and multiplexes concurrent agent sessions via `openSession` /
/// `stopSession` / `closeSession` (`DF-106`, mirroring GOAT 1 `ComputerUseHelperService.ts`).
#[derive(Default)]
pub struct HelperServiceManager {
    pub(super) state: tokio::sync::Mutex<HelperServiceManagerState>,
}

#[derive(Default)]
pub(super) struct HelperServiceManagerState {
    pub(super) generation: u64,
    pub(super) by_bundle: std::collections::HashMap<String, std::sync::Arc<SharedServiceEntry>>,
    /// Every generation started and not yet stopped, including one a replaced executable left
    /// running for the leases that still use it (`by_bundle` only names the newest).
    pub(super) generations: Vec<std::sync::Weak<SharedServiceEntry>>,
}

/// One active `openSession` claim on a shared helper service. Closing or dropping the last claim
/// shuts down the underlying helper service process cleanly.
pub struct SharedHelperSessionLease {
    pub(super) descriptor: AgentSessionDescriptor,
    pub(super) entry: std::sync::Arc<SharedServiceEntry>,
    pub(super) session_stopped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) closed: std::sync::atomic::AtomicBool,
}

impl SharedHelperSessionLease {
    pub fn descriptor(&self) -> &AgentSessionDescriptor {
        &self.descriptor
    }

    /// Returns a lock-free liveness and emergency-stop control handle for this session.
    pub fn control_handle(&self) -> SharedSessionHandle {
        SharedSessionHandle {
            session_id: self.descriptor.session_id.clone(),
            entry: self.entry.clone(),
            session_stopped: self.session_stopped.clone(),
        }
    }

    /// True while this session is active and its backing shared helper service is alive.
    pub fn is_alive(&self) -> bool {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        self.control_handle().is_alive()
    }

    /// Ends only this session's running driver without closing sibling sessions on the same
    /// helper service.
    pub async fn stop(&self) -> Result<bool, String> {
        self.session_stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(false);
        }
        let mut guard = self.entry.client.lock().await;
        match guard.as_mut() {
            Some(client) if !client.is_invalidated() => {
                client.stop_session(&self.descriptor.session_id).await
            }
            _ => Ok(false),
        }
    }

    /// Closes this session on the helper service and releases its service claim. If this was the
    /// last live claim on the service, the helper service process is shut down cleanly.
    pub async fn close(self) {
        self.close_inner().await;
    }

    pub(super) async fn close_inner(&self) {
        self.session_stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if self.closed.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.entry
            .release_claim_and_maybe_shutdown(Some(&self.descriptor.session_id))
            .await;
    }
}

impl Drop for SharedHelperSessionLease {
    fn drop(&mut self) {
        self.session_stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if self.closed.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let entry = self.entry.clone();
        let session_id = self.descriptor.session_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                entry
                    .release_claim_and_maybe_shutdown(Some(&session_id))
                    .await;
            });
        } else {
            let prev = entry
                .claims
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            if prev <= 1 {
                entry
                    .service_alive
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                if let Ok(mut guard) = entry.client.try_lock() {
                    let _ = guard.take();
                }
            }
        }
    }
}

impl HelperServiceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn global() -> &'static Self {
        static GLOBAL: std::sync::LazyLock<HelperServiceManager> =
            std::sync::LazyLock::new(HelperServiceManager::new);
        &GLOBAL
    }

    /// Opens an authenticated agent session on the shared helper service for `app.bundle_id`.
    /// Concurrent callers targeting the same `(bundle_id, executable)` share one live service
    /// process; a replaced executable starts a fresh generation without killing claims on the old
    /// service.
    pub async fn open_agent_session(
        &self,
        app: &HelperApp,
        manifest_path: &Path,
        environment: &[(String, String)],
    ) -> Result<SharedHelperSessionLease, String> {
        self.open_agent_session_with_flags(
            app,
            manifest_path,
            environment,
            crate::cua::driver::McpSessionFlags::default(),
        )
        .await
    }

    /// Opens an authenticated agent session with explicit `--compact` / `--read-only` MCP mode
    /// flags propagated to the helper's `openSession` handler (`McpNativeSession`).
    pub async fn open_agent_session_with_flags(
        &self,
        app: &HelperApp,
        manifest_path: &Path,
        environment: &[(String, String)],
        mcp_flags: crate::cua::driver::McpSessionFlags,
    ) -> Result<SharedHelperSessionLease, String> {
        let entry = {
            let mut state = self.state.lock().await;
            let reuse = match state.by_bundle.get(&app.bundle_id) {
                Some(existing) if existing.executable == app.executable => {
                    let mut guard = existing.client.lock().await;
                    if guard.as_mut().is_some_and(HelperServiceClient::is_alive) {
                        existing
                            .claims
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Some(existing.clone())
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(existing) = reuse {
                existing
            } else {
                state.generation = state.generation.saturating_add(1);
                let gen_id = state.generation;
                let service_alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let client = HelperServiceClient::spawn(app, gen_id, service_alive.clone()).await?;
                let created = std::sync::Arc::new(SharedServiceEntry {
                    client: std::sync::Arc::new(tokio::sync::Mutex::new(Some(client))),
                    executable: app.executable.clone(),
                    claims: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(1)),
                    service_alive,
                    generation: gen_id,
                });
                state
                    .by_bundle
                    .insert(app.bundle_id.clone(), created.clone());
                state.generations.retain(|entry| entry.strong_count() > 0);
                state.generations.push(std::sync::Arc::downgrade(&created));
                created
            }
        };

        let session_id = format!("s-{}", uuid::Uuid::new_v4().simple());
        // 64 hex chars (>= 32 bytes required by `main.swift:654`).
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        // RAII guard ensures mid-await cancellation/drop releases the provisional claim and peer
        // lock under `entry.client.lock()` without ever killing a live sibling's service.
        let mut provisional = ProvisionalClaimGuard::new(entry.clone(), session_id.clone());
        let opened = {
            let mut guard = entry.client.lock().await;
            match guard.as_mut() {
                Some(client) => {
                    if client.is_alive() {
                        client
                            .open_session_with_flags(
                                &session_id,
                                &token,
                                manifest_path,
                                environment,
                                mcp_flags,
                            )
                            .await
                    } else {
                        Err("shared helper service closed before openSession".to_owned())
                    }
                }
                None => Err("shared helper service closed before openSession".to_owned()),
            }
        };
        match opened {
            Ok(descriptor) => {
                let Some(entry) = provisional.disarm() else {
                    return Err("shared helper service claim was already released".to_owned());
                };
                Ok(SharedHelperSessionLease {
                    descriptor,
                    entry,
                    session_stopped: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    closed: std::sync::atomic::AtomicBool::new(false),
                })
            }
            Err(err) => {
                provisional.release(false).await;
                Err(err)
            }
        }
    }

    /// Number of active session claims currently held for `bundle_id` (diagnostic / tests).
    pub async fn active_claims(&self, bundle_id: &str) -> usize {
        let state = self.state.lock().await;
        state
            .by_bundle
            .get(bundle_id)
            .map(|e| e.claims.load(std::sync::atomic::Ordering::SeqCst))
            .unwrap_or(0)
    }

    /// Generation number of the current shared helper service for `bundle_id` (diagnostic / tests).
    pub async fn current_generation(&self, bundle_id: &str) -> Option<u64> {
        let state = self.state.lock().await;
        state.by_bundle.get(bundle_id).map(|e| e.generation)
    }

    /// Invokes a bounded JSON-RPC method on an already-running shared helper service for
    /// `bundle_id` (`displayLayout`, `readStructuredText`, `menubarShortcuts`,
    /// `captureEphemeralFrame`, `startRecording`, `stopRecording`, `recordingStatus`).
    /// Never spawns a new helper process when no service is running.
    pub async fn call_active_service_rpc(
        &self,
        bundle_id: &str,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let entry = {
            let state = self.state.lock().await;
            state.by_bundle.get(bundle_id).cloned()
        };
        let Some(entry) = entry else {
            return Err(format!(
                "no active shared helper service for bundle {bundle_id}"
            ));
        };
        let mut guard = entry.client.lock().await;
        if let Some(client) = guard.as_mut()
            && client.is_alive()
        {
            client.request_with_timeout(method, params, timeout).await
        } else {
            Err(format!(
                "shared helper service for bundle {bundle_id} is not alive"
            ))
        }
    }

    /// [Self::call_active_service_rpc] for a caller with a deadline: waiting for the shared client
    /// counts against it. `request` gets the time left once the client is free and returns the
    /// parameters and the time to allow, or None when it is too little. None when time ran out
    /// before anything was sent.
    pub async fn call_active_service_rpc_by(
        &self,
        bundle_id: &str,
        method: &str,
        deadline: tokio::time::Instant,
        request: impl FnOnce(Duration) -> Option<(Value, Duration)>,
    ) -> Option<Result<Value, ServiceCallError>> {
        let entry = {
            let state = tokio::time::timeout_at(deadline, self.state.lock())
                .await
                .ok()?;
            state.by_bundle.get(bundle_id).cloned()
        };
        let Some(entry) = entry else {
            return Some(Err(ServiceCallError::NotSent(format!(
                "no active shared helper service for bundle {bundle_id}"
            ))));
        };
        let mut guard = tokio::time::timeout_at(deadline, entry.client.lock())
            .await
            .ok()?;
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let (params, timeout) = request(left)?;
        if let Some(client) = guard.as_mut()
            && client.is_alive()
        {
            Some(client.request_checked(method, params, timeout).await)
        } else {
            Some(Err(ServiceCallError::NotSent(format!(
                "shared helper service for bundle {bundle_id} is not alive"
            ))))
        }
    }

    /// Like [Self::call_active_service_rpc] for a request that acts on an app. Another request may hold the
    /// connection, so the wait for it is limited and may_send is asked only after it: what the caller checked
    /// before the wait can have changed.
    pub async fn call_active_service_rpc_checked(
        &self,
        bundle_id: &str,
        method: &str,
        params: Value,
        timeout: Duration,
        lock_wait: Duration,
        may_send: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, ServiceCallError> {
        let not_sent = |why: &str| ServiceCallError::NotSent(format!("{method}: {why}"));
        let entry = {
            let state = self.state.lock().await;
            state.by_bundle.get(bundle_id).cloned()
        }
        .ok_or_else(|| not_sent("no active shared helper service"))?;
        let mut guard = tokio::time::timeout(lock_wait, entry.client.lock())
            .await
            .map_err(|_| not_sent("the helper is busy"))?;
        let Some(client) = guard.as_mut() else {
            return Err(not_sent("the shared helper service is not alive"));
        };
        if !client.is_alive() {
            return Err(not_sent("the shared helper service is not alive"));
        }
        if !may_send() {
            return Err(not_sent("the caller withdrew it"));
        }
        client.request_checked(method, params, timeout).await
    }

    /// Keeps the running helper service of `bundle_id` alive until the answer is dropped, also when every
    /// session closes meanwhile. Never starts one. `shutdown_all` still ends it.
    pub async fn hold_active_service(
        &self,
        bundle_id: &str,
        wait: Duration,
    ) -> Option<ServiceHold> {
        let entry = self.state.lock().await.by_bundle.get(bundle_id).cloned()?;
        {
            let mut guard = tokio::time::timeout(wait, entry.client.lock()).await.ok()?;
            if !guard.as_mut()?.is_alive() {
                return None;
            }
            // Counted under the client lock, like every other claim.
            entry
                .claims
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        Some(ServiceHold {
            _claim: ProvisionalClaimGuard {
                entry: Some(entry),
                session_id: None,
            },
        })
    }

    /// Best-effort abort + unlink of any active `SCRecordingOutput` recordings across every live
    /// shared helper service generation (called on emergency stop, lock, disable, and shutdown).
    pub async fn abort_all_recordings(&self, reason: &str) {
        let entries: Vec<std::sync::Arc<SharedServiceEntry>> = {
            let state = self.state.lock().await;
            let mut entries: Vec<_> = state.by_bundle.values().cloned().collect();
            for weak in &state.generations {
                if let Some(entry) = weak.upgrade()
                    && !entries
                        .iter()
                        .any(|known| std::sync::Arc::ptr_eq(known, &entry))
                {
                    entries.push(entry);
                }
            }
            entries
        };
        for entry in entries {
            let mut guard = entry.client.lock().await;
            if let Some(client) = guard.as_mut()
                && !client.is_invalidated()
                && client.is_alive()
            {
                let _ = client
                    .request_with_timeout(
                        "stopRecording",
                        json!({ "discard": true, "reason": reason }),
                        Duration::from_secs(1),
                    )
                    .await;
            }
        }
    }

    /// Stops every helper service this manager started, every generation, and the process tree
    /// each one started (host shutdown). Leases still held see their service gone; the manager
    /// itself stays usable, so a host started later in the same process opens a fresh service.
    pub async fn shutdown_all(&self) {
        let entries: Vec<std::sync::Arc<SharedServiceEntry>> = {
            let mut state = self.state.lock().await;
            let mut entries: Vec<_> = state.by_bundle.drain().map(|(_, entry)| entry).collect();
            for weak in state.generations.drain(..) {
                if let Some(entry) = weak.upgrade()
                    && !entries
                        .iter()
                        .any(|known| std::sync::Arc::ptr_eq(known, &entry))
                {
                    entries.push(entry);
                }
            }
            entries
        };
        let stops = entries.into_iter().map(|entry| async move {
            let client = {
                let mut guard = entry.client.lock().await;
                entry
                    .service_alive
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                guard.take()
            };
            if let Some(client) = client {
                client.shutdown().await;
            }
        });
        futures_util::future::join_all(stops).await;
    }
}

/// Reads a single newline-terminated JSON line from `stream` one byte at a time so any subsequent
/// MCP or overlay frames arriving on the same socket are never over-buffered (`SessionSocket.swift`).
#[cfg(unix)]
pub(super) async fn read_handshake_json_line(
    stream: &mut tokio::net::UnixStream,
    deadline: tokio::time::Instant,
) -> Result<Value, String> {
    use tokio::io::AsyncReadExt;
    let mut line = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    tokio::time::timeout_at(deadline, async {
        loop {
            let n = stream
                .read(&mut byte)
                .await
                .map_err(|e| format!("session socket read: {e}"))?;
            if n == 0 {
                return Err("session socket closed during handshake".to_owned());
            }
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
            if line.len() > SESSION_SOCKET_HANDSHAKE_LINE_MAX {
                return Err("session socket handshake line exceeded limit".to_owned());
            }
        }
        serde_json::from_slice::<Value>(&line)
            .map_err(|e| format!("invalid session socket handshake JSON: {e}"))
    })
    .await
    .map_err(|_| "session socket handshake timed out".to_owned())?
}

/// Connects to an opened helper service session socket and completes the challenge-response
/// authentication for `channel` (`"mcp"` or `"overlay"`, matching `SessionSocket.swift` +
/// `main.swift:689-733`).
#[cfg(unix)]
pub async fn attach_session_channel(
    descriptor: &AgentSessionDescriptor,
    channel: &str,
    timeout: Duration,
) -> Result<(tokio::net::UnixStream, AttachedSessionInfo), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut stream = tokio::time::timeout_at(
        deadline,
        goat2_engine_api::spawn_guard::unix_connect(&descriptor.socket_path),
    )
    .await
    .map_err(|_| "timed out connecting to helper session socket".to_owned())?
    .map_err(|e| format!("failed to connect to helper session socket: {e}"))?;

    let challenge = read_handshake_json_line(&mut stream, deadline).await?;
    if challenge.get("type").and_then(Value::as_str) != Some("challenge")
        || challenge.get("protocol").and_then(Value::as_u64) != Some(HELPER_PROTOCOL_VERSION)
    {
        return Err(format!("unexpected session socket challenge: {challenge}"));
    }

    let auth = json!({
        "session": descriptor.session_id,
        "launch": descriptor.launch,
        "token": descriptor.token,
        "channel": channel,
    });
    let auth_line = format!("{auth}\n");
    tokio::time::timeout_at(deadline, async {
        stream
            .write_all(auth_line.as_bytes())
            .await
            .map_err(|e| format!("failed to write session auth: {e}"))?;
        stream
            .flush()
            .await
            .map_err(|e| format!("failed to flush session auth: {e}"))
    })
    .await
    .map_err(|_| "timed out writing session auth".to_owned())??;

    let reply = read_handshake_json_line(&mut stream, deadline).await?;
    match reply.get("type").and_then(Value::as_str) {
        Some("attached") => {
            let attached_channel = reply
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or(channel)
                .to_owned();
            if attached_channel != channel {
                return Err(format!(
                    "session socket attached wrong channel '{attached_channel}' (expected '{channel}')"
                ));
            }
            let service_pid = reply
                .get("servicePid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .unwrap_or(descriptor.service_pid);
            let driver_pid = reply
                .get("driverPid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok())
                .filter(|&p| p > 0);
            let generation = reply
                .get("generation")
                .and_then(Value::as_u64)
                .unwrap_or(descriptor.generation);
            let bundle_id = reply
                .get("bundleId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Ok((
                stream,
                AttachedSessionInfo {
                    channel: attached_channel,
                    service_pid,
                    driver_pid,
                    generation,
                    bundle_id,
                },
            ))
        }
        Some("refused") => {
            let reason = reply
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let msg = reply.get("message").and_then(Value::as_str);
            match msg {
                Some(m) => Err(format!("session socket refused ({reason}): {m}")),
                None => Err(format!("session socket refused ({reason})")),
            }
        }
        _ => Err(format!("unexpected session socket reply: {reply}")),
    }
}
