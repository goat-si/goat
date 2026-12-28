//! Multi-profile `ChromeBridgeBroker` running inside `goat2-host`.
//!
//! Accepts authenticated local shim connections over `IpcListener`, executes the 4-step mutual
//! HMAC-SHA256 handshake (`hello` -> `auth.challenge` -> `auth.response` -> `auth.ok`), supersedes
//! stale Service Worker connections for the same `instanceId` (`replaced_by_newer_connection`),
//! multiplexes `lifecycle.req`/`cdp.call` RPCs with symmetric 768 KiB chunking, and tracks
//! `30s`/`90s` heartbeats with `60s` sleep-wake `15s` grace.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::auth::{
    AuthError, AuthResponseFrame, BridgeSecret, HelloFrame, PairKeyStore, ShimAuthPreamble,
    VerifiedSession, begin_handshake, bridge_token_path, complete_handshake, generate_epoch,
    parse_pre_auth_frame, validate_hello, write_fresh_bridge_secret,
};
use super::event_bus::{EventBus, ReconciledEvents};
use super::framing::{
    ChunkFrame, ChunkReassembler, FramingError, encode_host_outbound_frames, read_frame_async,
    write_frame_async,
};
use super::ipc::{IpcError, IpcListener, IpcStream};
use super::{
    HEARTBEAT_INTERVAL_MS, HEARTBEAT_TIMEOUT_MS, MAX_CLIENT_FRAME_BYTES, MAX_HOST_FRAME_BYTES,
    MAX_PRE_AUTH_FRAME_BYTES, PROTOCOL_VERSION, SLEEP_WAKE_GRACE_MS, SLEEP_WAKE_JUMP_THRESHOLD_MS,
};

mod types;
pub use types::{
    ChromeBridgeError, ChromeBridgeEvent, ChromeDetachReason, ConnectedProfileInfo,
    HeartbeatTracker,
};

struct PendingRpc {
    tx: oneshot::Sender<Result<Value, ChromeBridgeError>>,
    tab_id: Option<i64>,
    is_read: bool,
}

struct ActiveSession {
    info: ConnectedProfileInfo,
    out_tx: mpsc::Sender<Vec<u8>>,
    pending: Arc<StdMutex<HashMap<String, PendingRpc>>>,
    attached_tabs: Arc<StdMutex<Vec<i64>>>,
    cancel_tx: watch::Sender<Option<&'static str>>,
}

struct BrokerInner {
    epoch: String,
    host_version: String,
    bridge_secret: BridgeSecret,
    pair_store: AsyncMutex<PairKeyStore>,
    sessions: StdMutex<HashMap<String, ActiveSession>>,
    instance_to_profile: StdMutex<HashMap<String, String>>,
    next_req_id: AtomicU64,
    events: EventBus,
    origin_grants: crate::direct_cdp::origin_grants::OriginGrantTable,
    state_seal_key: Arc<goat2_host_secrets::state_seal::StateSealKey>,
    state_consents: crate::direct_cdp::state_handoff::StateHandoffConsentRegistry,
    tab_origins: StdMutex<HashMap<(String, i64), String>>,
}

/// Clonable handle to a running [`ChromeBridgeBroker`].
#[derive(Clone)]
pub struct ChromeBridgeBrokerHandle {
    inner: Arc<BrokerInner>,
    endpoint_display: String,
}

impl std::fmt::Debug for ChromeBridgeBrokerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChromeBridgeBrokerHandle")
            .field("epoch", &self.inner.epoch)
            .field("endpoint", &self.endpoint_display)
            .finish_non_exhaustive()
    }
}

impl ChromeBridgeBrokerHandle {
    /// Current host broker epoch (unique per host start).
    pub fn epoch(&self) -> &str {
        &self.inner.epoch
    }

    /// Diagnostic IPC endpoint string (no secrets).
    pub fn endpoint_display(&self) -> &str {
        &self.endpoint_display
    }

    /// Subscribe to unsolicited Chrome extension events. A receiver that falls behind loses events;
    /// a consumer that keeps tab state uses [Self::subscribe_reconciled].
    pub fn subscribe_events(&self) -> broadcast::Receiver<ChromeBridgeEvent> {
        self.inner.events.subscribe()
    }

    /// Subscribe to events with the state changes of `profile_key`'s tabs restored after a lag.
    pub fn subscribe_reconciled(&self, profile_key: &str) -> ReconciledEvents {
        self.inner.events.subscribe_reconciled(profile_key)
    }

    /// Live per-session origin grant table checked on CDP navigation, fetch, and DOM observe.
    pub fn origin_grants(&self) -> &crate::direct_cdp::origin_grants::OriginGrantTable {
        &self.inner.origin_grants
    }

    /// AEAD sealing key for consent-gated browser state handoff on this broker.
    pub fn state_seal_key(&self) -> &goat2_host_secrets::state_seal::StateSealKey {
        &self.inner.state_seal_key
    }

    pub(crate) fn state_seal_key_arc(&self) -> Arc<goat2_host_secrets::state_seal::StateSealKey> {
        self.inner.state_seal_key.clone()
    }

    /// Trusted host-owned registry of explicit browser state handoff consents.
    pub fn state_consents(&self) -> &crate::direct_cdp::state_handoff::StateHandoffConsentRegistry {
        &self.inner.state_consents
    }

    /// Records the live URL of `(profile_key, tab_id)` so origin-grant enforcement tracks it.
    pub fn record_tab_url(&self, profile_key: &str, tab_id: i64, url: &str) {
        if let Some(origin) = crate::secrets::normalize_secret_origin(url)
            && let Ok(mut map) = self.inner.tab_origins.lock()
        {
            map.insert((profile_key.to_owned(), tab_id), origin);
        }
    }

    /// Revokes `origin` live for `profile_key`, immediately aborting any in-flight read RPCs
    /// on tabs matching `origin` with typed `origin_grant_revoked` without restarting Chrome.
    /// Returns the number of in-flight reads aborted.
    pub fn revoke_origin_live(
        &self,
        profile_key: &str,
        origin: &str,
    ) -> Result<usize, crate::direct_cdp::origin_grants::OriginGrantError> {
        let canonical = crate::secrets::normalize_secret_origin(origin)
            .ok_or(crate::direct_cdp::origin_grants::OriginGrantError::InvalidOrigin)?;
        self.inner
            .origin_grants
            .revoke_origin(profile_key, &canonical)?;

        let matching_tabs: std::collections::HashSet<i64> = self
            .inner
            .tab_origins
            .lock()
            .map(|map| {
                map.iter()
                    .filter(|((pk, _), tab_origin)| {
                        pk == profile_key && tab_origin.as_str() == canonical.as_str()
                    })
                    .map(|((_, tab_id), _)| *tab_id)
                    .collect()
            })
            .unwrap_or_default();

        let pending_map = self
            .inner
            .sessions
            .lock()
            .ok()
            .and_then(|sessions| sessions.get(profile_key).map(|s| s.pending.clone()));

        let mut aborted = 0usize;
        if let Some(pending) = pending_map
            && let Ok(mut guard) = pending.lock()
        {
            let abort_ids: Vec<String> = guard
                .iter()
                .filter(|(_, rpc)| {
                    rpc.is_read && rpc.tab_id.is_some_and(|tid| matching_tabs.contains(&tid))
                })
                .map(|(req_id, _)| req_id.clone())
                .collect();
            for req_id in abort_ids {
                if let Some(rpc) = guard.remove(&req_id) {
                    let _ = rpc.tx.send(Err(ChromeBridgeError::Remote {
                        code: crate::direct_cdp::origin_grants::ORIGIN_GRANT_REVOKED_CODE
                            .to_owned(),
                        cdp_code: None,
                        message: "Origin grant was revoked during an in-flight read.".to_owned(),
                        nothing_sent: false,
                        next_step: Some(
                            "Re-grant access to this origin before retrying.".to_owned(),
                        ),
                    }));
                    aborted += 1;
                }
            }
        }
        Ok(aborted)
    }

    /// Consent-gated AEAD browser state export over the Chrome bridge (`browser.export_state`).
    /// Resolves `consent_id` from [Self::state_consents] (fails closed if unregistered, mismatched,
    /// revoked, or expired).
    pub fn seal_exported_state(
        &self,
        profile_key: &str,
        consent_id: &str,
        thread_id: &str,
        now_ms: i64,
        payload: &goat2_host_secrets::state_seal::BrowserStatePayload,
    ) -> Result<
        crate::direct_cdp::state_handoff::StateExportReceipt,
        crate::direct_cdp::state_handoff::StateHandoffError,
    > {
        let (consent, allowed) = self.inner.state_consents.verify(
            consent_id,
            thread_id,
            crate::direct_cdp::state_handoff::StateHandoffOp::Export,
            now_ms,
        )?;
        for origin in &allowed {
            if self
                .inner
                .origin_grants
                .check_origin(profile_key, origin)
                .is_err()
            {
                return Err(
                    crate::direct_cdp::state_handoff::StateHandoffError::OriginNotConsented,
                );
            }
        }
        crate::direct_cdp::state_handoff::seal_consented_state(
            &self.inner.state_seal_key,
            profile_key,
            &consent,
            now_ms,
            payload,
        )
    }

    /// Consent-gated AEAD browser state open over the Chrome bridge (`browser.import_state`).
    /// Resolves `consent_id` from [Self::state_consents] (fails closed if unregistered, mismatched,
    /// revoked, or expired).
    pub fn open_imported_state(
        &self,
        profile_key: &str,
        consent_id: &str,
        thread_id: &str,
        now_ms: i64,
        envelope: &goat2_host_secrets::state_seal::SealedBrowserStateEnvelope,
    ) -> Result<
        goat2_host_secrets::state_seal::BrowserStatePayload,
        crate::direct_cdp::state_handoff::StateHandoffError,
    > {
        let (consent, allowed) = self.inner.state_consents.verify(
            consent_id,
            thread_id,
            crate::direct_cdp::state_handoff::StateHandoffOp::Import,
            now_ms,
        )?;
        for origin in &allowed {
            if self
                .inner
                .origin_grants
                .check_origin(profile_key, origin)
                .is_err()
            {
                return Err(
                    crate::direct_cdp::state_handoff::StateHandoffError::OriginNotConsented,
                );
            }
        }
        crate::direct_cdp::state_handoff::open_consented_state(
            &self.inner.state_seal_key,
            profile_key,
            &consent,
            now_ms,
            envelope,
        )
    }

    /// Snapshot all currently authenticated Chrome profiles.
    pub fn connected_profiles(&self) -> Vec<ConnectedProfileInfo> {
        let Ok(guard) = self.inner.sessions.lock() else {
            return Vec::new();
        };
        let mut list: Vec<ConnectedProfileInfo> = guard
            .values()
            .map(|session| {
                let mut info = session.info.clone();
                if let Ok(tabs) = session.attached_tabs.lock() {
                    info.attached_tabs = tabs.clone();
                }
                info
            })
            .collect();
        list.sort_by(|a, b| a.profile_key.cmp(&b.profile_key));
        list
    }

    /// Resolve a target profile according to PRD Section 6.8:
    /// - 0 connected profiles -> `ExtensionNotConnected`
    /// - 1 connected profile with `requested == None` -> auto-select
    /// - >= 2 connected profiles with `requested == None` -> `ProfileSelectionRequired`
    /// - `requested == Some(q)` -> matches `profile_key` or case-insensitive `profile_label`.
    pub fn resolve_profile(
        &self,
        requested: Option<&str>,
    ) -> Result<ConnectedProfileInfo, ChromeBridgeError> {
        let profiles = self.connected_profiles();
        if profiles.is_empty() {
            return Err(ChromeBridgeError::ExtensionNotConnected);
        }
        match requested.map(str::trim).filter(|s| !s.is_empty()) {
            None => {
                if profiles.len() == 1 {
                    Ok(profiles
                        .into_iter()
                        .next()
                        .ok_or(ChromeBridgeError::ExtensionNotConnected)?)
                } else {
                    Err(ChromeBridgeError::ProfileSelectionRequired { profiles })
                }
            }
            Some(query) => {
                if let Some(exact) = profiles.iter().find(|p| p.profile_key == query) {
                    return Ok(exact.clone());
                }
                let q_lower = query.to_ascii_lowercase();
                let matches: Vec<ConnectedProfileInfo> = profiles
                    .into_iter()
                    .filter(|p| p.profile_label.to_ascii_lowercase() == q_lower)
                    .collect();
                match matches.len() {
                    1 => Ok(matches
                        .into_iter()
                        .next()
                        .ok_or(ChromeBridgeError::ExtensionNotConnected)?),
                    0 => Err(ChromeBridgeError::ProfileNotFound(query.to_owned())),
                    _ => Err(ChromeBridgeError::ProfileSelectionRequired { profiles: matches }),
                }
            }
        }
    }

    /// Send a `lifecycle.req` frame to the specified profile and await `lifecycle.res`.
    pub async fn send_lifecycle_req(
        &self,
        profile_key: &str,
        op: &str,
        payload: Value,
        deadline: Instant,
    ) -> Result<Value, ChromeBridgeError> {
        let req_id = self.next_req_id();
        let budget_ms = remaining_budget_ms(deadline);
        let deadline_ms = now_unix_ms().saturating_add(budget_ms);
        let frame = json!({
            "v": PROTOCOL_VERSION,
            "t": "lifecycle.req",
            "reqId": req_id,
            "deadlineMs": deadline_ms,
            "budgetMs": budget_ms,
            "op": op,
            "payload": payload,
        });
        self.send_rpc(profile_key, req_id, frame, deadline, None, false, None)
            .await
    }

    /// Send a `cdp.call` frame to the specified profile/tab/(optional child sessionId) and await `cdp.res`.
    pub async fn send_cdp_call(
        &self,
        profile_key: &str,
        tab_id: i64,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, ChromeBridgeError> {
        let target_url_origin = params
            .get("url")
            .and_then(Value::as_str)
            .and_then(crate::secrets::normalize_secret_origin);
        // Enforce live per-session origin grants on navigation, fetch, and DOM observe/reads.
        if let Some(ref target_origin) = target_url_origin
            && let Err(err) = self
                .inner
                .origin_grants
                .check_origin(profile_key, target_origin)
        {
            return Err(ChromeBridgeError::Remote {
                code: err.wire_code().to_owned(),
                cdp_code: None,
                message: err.to_string(),
                nothing_sent: true,
                next_step: Some("Grant access to this origin before navigating or reading.".into()),
            });
        }
        let tracked_origin = self
            .inner
            .tab_origins
            .lock()
            .ok()
            .and_then(|map| map.get(&(profile_key.to_owned(), tab_id)).cloned());
        if let Some(ref origin) = tracked_origin {
            if let Err(err) = self.inner.origin_grants.check_origin(profile_key, origin) {
                return Err(ChromeBridgeError::Remote {
                    code: err.wire_code().to_owned(),
                    cdp_code: None,
                    message: err.to_string(),
                    nothing_sent: true,
                    next_step: Some(
                        "Grant access to this origin before accessing this tab.".into(),
                    ),
                });
            }
        } else if self.inner.origin_grants.has_restrictions(profile_key)
            && method != "Page.navigate"
        {
            // Fail closed when scoped grants or revocations are active and the tab's origin is not yet tracked.
            return Err(ChromeBridgeError::Remote {
                code: crate::direct_cdp::origin_grants::ORIGIN_GRANT_REVOKED_CODE.to_owned(),
                cdp_code: None,
                message: "Tab origin is unknown while scoped origin grants are active.".to_owned(),
                nothing_sent: true,
                next_step: Some(
                    "Wait for the tab's origin to be verified or navigate to a granted origin."
                        .into(),
                ),
            });
        }
        let is_read = is_cdp_read_method(method);
        let req_id = self.next_req_id();
        let budget_ms = remaining_budget_ms(deadline);
        let deadline_ms = now_unix_ms().saturating_add(budget_ms);
        let mut frame = json!({
            "v": PROTOCOL_VERSION,
            "t": "cdp.call",
            "reqId": req_id,
            "deadlineMs": deadline_ms,
            "budgetMs": budget_ms,
            "tabId": tab_id,
            "method": method,
            "params": params,
        });
        if let Some(sid) = session_id
            && let Some(obj) = frame.as_object_mut()
        {
            obj.insert("sessionId".to_owned(), Value::String(sid.to_owned()));
        }
        let checked_origin = tracked_origin.or(target_url_origin);
        self.send_rpc(
            profile_key,
            req_id,
            frame,
            deadline,
            Some(tab_id),
            is_read,
            checked_origin,
        )
        .await
    }

    fn next_req_id(&self) -> String {
        let n = self.inner.next_req_id.fetch_add(1, Ordering::Relaxed);
        format!("req_{n}")
    }

    #[allow(clippy::too_many_arguments)] // reason: carries tab/origin grant recheck state into pending RPC registration
    async fn send_rpc(
        &self,
        profile_key: &str,
        req_id: String,
        frame: Value,
        deadline: Instant,
        tab_id: Option<i64>,
        is_read: bool,
        checked_origin: Option<String>,
    ) -> Result<Value, ChromeBridgeError> {
        let serialized =
            serde_json::to_string(&frame).map_err(|e| ChromeBridgeError::Framing(e.to_string()))?;
        let wire_frames = encode_host_outbound_frames(&serialized)
            .map_err(|e| ChromeBridgeError::Framing(e.to_string()))?;

        let (out_tx, pending_map) = {
            let guard = self
                .inner
                .sessions
                .lock()
                .map_err(|_| ChromeBridgeError::Disconnected)?;
            let session = guard
                .get(profile_key)
                .ok_or_else(|| ChromeBridgeError::ProfileNotFound(profile_key.to_owned()))?;
            (session.out_tx.clone(), session.pending.clone())
        };

        let (tx, rx) = oneshot::channel();
        {
            let mut guard = pending_map
                .lock()
                .map_err(|_| ChromeBridgeError::Disconnected)?;
            guard.insert(
                req_id.clone(),
                PendingRpc {
                    tx,
                    tab_id,
                    is_read,
                },
            );
            // Re-verify live origin grants AFTER registering in `pending_map` to close the
            // revoke-vs-register race window before any frame is written to the wire.
            let current_origin = tab_id
                .and_then(|tid| {
                    self.inner
                        .tab_origins
                        .lock()
                        .ok()
                        .and_then(|map| map.get(&(profile_key.to_owned(), tid)).cloned())
                })
                .or(checked_origin);
            let revoked_after_insert = match current_origin.as_deref() {
                Some(origin) => self
                    .inner
                    .origin_grants
                    .check_origin(profile_key, origin)
                    .is_err(),
                None => tab_id.is_some() && self.inner.origin_grants.has_restrictions(profile_key),
            };
            if revoked_after_insert {
                guard.remove(&req_id);
                return Err(ChromeBridgeError::Remote {
                    code: crate::direct_cdp::origin_grants::ORIGIN_GRANT_REVOKED_CODE.to_owned(),
                    cdp_code: None,
                    message: "Origin grant was revoked before the CDP call could be dispatched."
                        .to_owned(),
                    nothing_sent: true,
                    next_step: Some("Re-grant access to this origin before retrying.".into()),
                });
            }
        }

        for chunk in wire_frames {
            match tokio::time::timeout_at(deadline, out_tx.send(chunk)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => {
                    if let Ok(mut guard) = pending_map.lock() {
                        guard.remove(&req_id);
                    }
                    return Err(ChromeBridgeError::Disconnected);
                }
                Err(_) => {
                    if let Ok(mut guard) = pending_map.lock() {
                        guard.remove(&req_id);
                    }
                    return Err(ChromeBridgeError::Timeout);
                }
            }
        }

        match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(ChromeBridgeError::Disconnected),
            Err(_) => {
                if let Ok(mut guard) = pending_map.lock() {
                    guard.remove(&req_id);
                }
                Err(ChromeBridgeError::Timeout)
            }
        }
    }
}

/// Owned broker instance running the IPC accept loop in a background task.
pub struct ChromeBridgeBroker {
    handle: ChromeBridgeBrokerHandle,
    token_path: PathBuf,
    shutdown_tx: watch::Sender<bool>,
    accept_task: JoinHandle<()>,
}

impl ChromeBridgeBroker {
    /// Start the broker: write a fresh `0600` per-host-start bridge secret, load the `0600` pair
    /// store, bind the OS-hardened local IPC listener, and spawn the accept loop.
    pub fn start(
        data_dir: &Path,
        host_version: impl Into<String>,
    ) -> Result<Self, ChromeBridgeError> {
        let bridge_secret = write_fresh_bridge_secret(data_dir)
            .map_err(|e| ChromeBridgeError::Startup(e.to_string()))?;
        let token_path = bridge_token_path(data_dir);
        let pair_store =
            PairKeyStore::load(data_dir).map_err(|e| ChromeBridgeError::Startup(e.to_string()))?;
        let mut listener = IpcListener::bind(data_dir)
            .map_err(|e: IpcError| ChromeBridgeError::Startup(e.to_string()))?;
        let endpoint_display = listener.endpoint_display();
        let inner = Arc::new(BrokerInner {
            epoch: generate_epoch(),
            host_version: host_version.into(),
            bridge_secret,
            pair_store: AsyncMutex::new(pair_store),
            sessions: StdMutex::new(HashMap::new()),
            instance_to_profile: StdMutex::new(HashMap::new()),
            next_req_id: AtomicU64::new(1),
            events: EventBus::new(),
            origin_grants: crate::direct_cdp::origin_grants::OriginGrantTable::new(),
            state_seal_key: Arc::new(
                goat2_host_secrets::state_seal::StateSealKey::generate()
                    .map_err(|e| ChromeBridgeError::Startup(e.to_string()))?,
            ),
            state_consents: crate::direct_cdp::state_handoff::StateHandoffConsentRegistry::new(),
            tab_origins: StdMutex::new(HashMap::new()),
        });
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let accept_inner = inner.clone();
        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok(stream) => {
                                let conn_inner = accept_inner.clone();
                                let conn_shutdown = shutdown_rx.clone();
                                tokio::spawn(async move {
                                    handle_connection(conn_inner, stream, conn_shutdown).await;
                                });
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "chrome bridge IPC accept failed");
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            handle: ChromeBridgeBrokerHandle {
                inner,
                endpoint_display,
            },
            token_path,
            shutdown_tx,
            accept_task,
        })
    }

    /// Obtain a clonable handle to this broker.
    pub fn handle(&self) -> ChromeBridgeBrokerHandle {
        self.handle.clone()
    }

    /// Gracefully stop accepting new connections, close active sessions, and remove the live token.
    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut guard) = self.handle.inner.sessions.lock() {
            for (_, session) in guard.drain() {
                let _ = session.cancel_tx.send(Some("host_shutdown"));
                fail_all_pending(&session.pending);
            }
        }
        let _ = self.accept_task.await;
        let _ = std::fs::remove_file(&self.token_path);
    }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn handle_connection(
    inner: Arc<BrokerInner>,
    mut stream: IpcStream,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    // Phase 0: Verify local shim preamble (authenticated with per-host-start bridgeSecret).
    let shim_ext_id = match tokio::time::timeout(
        Duration::from_secs(5),
        read_frame_async(&mut stream, MAX_PRE_AUTH_FRAME_BYTES),
    )
    .await
    {
        Ok(Ok(raw)) => match parse_pre_auth_frame::<ShimAuthPreamble>(&raw)
            .and_then(|p| p.verify(&inner.bridge_secret))
        {
            Ok(ext_id) => ext_id,
            Err(err) => {
                send_auth_error(&mut stream, &err).await;
                return;
            }
        },
        _ => return,
    };

    // Phase 1: Receive Extension `hello` (<= 16 KiB, duplicate-key checked).
    let hello = match tokio::time::timeout(
        Duration::from_secs(10),
        read_frame_async(&mut stream, MAX_PRE_AUTH_FRAME_BYTES),
    )
    .await
    {
        Ok(Ok(raw)) => match parse_pre_auth_frame::<HelloFrame>(&raw) {
            Ok(h) => h,
            Err(err) => {
                send_auth_error(&mut stream, &err).await;
                return;
            }
        },
        _ => return,
    };

    // Phase 2: Validate `hello` strictly BEFORE looking up or generating any pair secret.
    if let Err(err) = validate_hello(&hello, Some(&shim_ext_id)) {
        send_auth_error(&mut stream, &err).await;
        return;
    }

    // Look up existing pair key or generate an ephemeral bootstrap secret (NOT persisted until
    // Step 4 verifies the extension's HMAC `client_proof`).
    let existing_secret = {
        let store = inner.pair_store.lock().await;
        store.get(&hello.extension_id, &hello.instance_id)
    };
    let (pair_secret, is_ephemeral_bootstrap) = match existing_secret {
        Some(secret) => (secret, false),
        None => (BridgeSecret::generate(), true),
    };
    let bootstrap_key = is_ephemeral_bootstrap.then(|| pair_secret.to_base64url());

    let (pending_challenge, challenge_frame) = match begin_handshake(
        hello,
        Some(&shim_ext_id),
        &inner.host_version,
        &inner.epoch,
        pair_secret.clone(),
        bootstrap_key,
        now_unix_ms(),
    ) {
        Ok(res) => res,
        Err(err) => {
            send_auth_error(&mut stream, &err).await;
            return;
        }
    };
    let Ok(challenge_bytes) = serde_json::to_vec(&challenge_frame) else {
        return;
    };
    if write_frame_async(&mut stream, &challenge_bytes, MAX_PRE_AUTH_FRAME_BYTES)
        .await
        .is_err()
    {
        return;
    }

    // Phase 3: Receive `auth.response` within 10s TTL (<= 16 KiB, duplicate-key checked).
    let response = match tokio::time::timeout(
        Duration::from_secs(12),
        read_frame_async(&mut stream, MAX_PRE_AUTH_FRAME_BYTES),
    )
    .await
    {
        Ok(Ok(raw)) => match parse_pre_auth_frame::<AuthResponseFrame>(&raw) {
            Ok(r) => r,
            Err(err) => {
                send_auth_error(&mut stream, &err).await;
                return;
            }
        },
        _ => return,
    };

    // Phase 4: Complete mutual HMAC verification, persist verified bootstrap key, and send `auth.ok`.
    let (verified, ok_frame) = match complete_handshake(pending_challenge, response, now_unix_ms())
    {
        Ok(res) => res,
        Err(err) => {
            send_auth_error(&mut stream, &err).await;
            return;
        }
    };
    if is_ephemeral_bootstrap {
        let mut store = inner.pair_store.lock().await;
        if let Err(err) =
            store.insert_verified(&verified.extension_id, &verified.instance_id, pair_secret)
        {
            send_auth_error(&mut stream, &err).await;
            return;
        }
    }
    let Ok(ok_bytes) = serde_json::to_vec(&ok_frame) else {
        return;
    };
    if write_frame_async(&mut stream, &ok_bytes, MAX_PRE_AUTH_FRAME_BYTES)
        .await
        .is_err()
    {
        return;
    }

    run_authenticated_session(inner, verified, stream, &mut shutdown_rx).await;
}

async fn run_authenticated_session(
    inner: Arc<BrokerInner>,
    verified: VerifiedSession,
    stream: IpcStream,
    shutdown_rx: &mut watch::Receiver<bool>,
) {
    let profile_key = verified.profile_key.clone();
    let instance_id = verified.instance_id.clone();
    let info = ConnectedProfileInfo {
        profile_key: verified.profile_key.clone(),
        profile_label: verified.profile_label.clone(),
        instance_id: verified.instance_id.clone(),
        extension_id: verified.extension_id.clone(),
        extension_version: verified.extension_version.clone(),
        browser_family: verified.browser_family.clone(),
        chrome_version: verified.chrome_version.clone(),
        negotiated_capabilities: verified.negotiated_capabilities.clone(),
        attached_tabs: Vec::new(),
    };

    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(128);
    let pending: Arc<StdMutex<HashMap<String, PendingRpc>>> =
        Arc::new(StdMutex::new(HashMap::new()));
    let attached_tabs: Arc<StdMutex<Vec<i64>>> = Arc::new(StdMutex::new(Vec::new()));
    let (cancel_tx, mut cancel_rx) = watch::channel::<Option<&'static str>>(None);

    // Supersede any existing session for the same `instanceId` cleanly.
    let superseded = {
        let mut sessions = match inner.sessions.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let mut by_inst = match inner.instance_to_profile.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let prev = by_inst
            .insert(instance_id.clone(), profile_key.clone())
            .and_then(|old_key| sessions.remove(&old_key));
        sessions.insert(
            profile_key.clone(),
            ActiveSession {
                info: info.clone(),
                out_tx: out_tx.clone(),
                pending: pending.clone(),
                attached_tabs: attached_tabs.clone(),
                cancel_tx,
            },
        );
        prev
    };
    if let Some(old) = superseded {
        let _ = old.cancel_tx.send(Some("replaced_by_newer_connection"));
        fail_all_pending(&old.pending);
    }
    inner.events.emit(ChromeBridgeEvent::ProfileConnected(info));

    let (mut ipc_read, mut ipc_write) = tokio::io::split(stream);
    // Dedicated reader task ensures `read_frame_async` is never cancelled mid-frame by `select!`.
    let (ipc_tx, mut ipc_rx) = mpsc::channel::<Result<Vec<u8>, FramingError>>(32);
    let _reader_guard = AbortOnDrop(tokio::spawn(async move {
        loop {
            let res = read_frame_async(&mut ipc_read, MAX_CLIENT_FRAME_BYTES).await;
            let is_err = res.is_err();
            if ipc_tx.send(res).await.is_err() || is_err {
                break;
            }
        }
    }));

    let mut reassembler = ChunkReassembler::new();
    let mut heartbeat = HeartbeatTracker::new(now_unix_ms());
    let mut ping_interval = tokio::time::interval(Duration::from_millis(HEARTBEAT_INTERVAL_MS));
    ping_interval.tick().await; // consume initial immediate tick

    let disconnect_reason: String = loop {
        tokio::select! {
            biased;
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break "host_shutdown".to_owned();
                }
            }
            changed = cancel_rx.changed() => {
                if changed.is_err() {
                    break "disconnected".to_owned();
                }
                let cancel_code = *cancel_rx.borrow();
                if let Some(code) = cancel_code {
                    let err_frame = json!({
                        "v": PROTOCOL_VERSION,
                        "t": "error",
                        "code": code,
                        "message": "connection superseded"
                    });
                    if let Ok(bytes) = serde_json::to_vec(&err_frame) {
                        let _ = write_frame_async(&mut ipc_write, &bytes, MAX_HOST_FRAME_BYTES).await;
                    }
                    break code.to_owned();
                }
            }
            maybe_out = out_rx.recv() => {
                match maybe_out {
                    Some(frame) => {
                        if write_frame_async(&mut ipc_write, &frame, MAX_HOST_FRAME_BYTES).await.is_err() {
                            break "write_failed".to_owned();
                        }
                    }
                    None => break "channel_closed".to_owned(),
                }
            }
            _ = ping_interval.tick() => {
                let now = now_unix_ms();
                if !heartbeat.check_liveness(now) {
                    break "heartbeat_timeout".to_owned();
                }
                let ping = json!({
                    "v": PROTOCOL_VERSION,
                    "t": "ping",
                    "ts": now,
                    "epoch": inner.epoch,
                });
                if let Ok(bytes) = serde_json::to_vec(&ping)
                    && write_frame_async(&mut ipc_write, &bytes, MAX_HOST_FRAME_BYTES).await.is_err()
                {
                    break "ping_write_failed".to_owned();
                }
            }
            maybe_in = ipc_rx.recv() => {
                match maybe_in {
                    Some(Ok(raw)) => {
                        let now = now_unix_ms();
                        heartbeat.record_activity(now);
                        match decode_inbound_json(&raw, &mut reassembler, now) {
                            Ok(Some(val)) => {
                                handle_inbound_message(
                                    &inner,
                                    &profile_key,
                                    &pending,
                                    &attached_tabs,
                                    &out_tx,
                                    val,
                                ).await;
                            }
                            Ok(None) => {} // waiting for more chunks
                            Err(err) => {
                                tracing::warn!(error = %err, "chrome bridge rejected invalid inbound frame");
                                break "invalid_frame".to_owned();
                            }
                        }
                    }
                    Some(Err(_)) | None => break "eof".to_owned(),
                }
            }
        }
    };

    // Only remove from broker maps and emit ProfileDisconnected if this session was NOT superseded.
    let was_current = if let Ok(mut sessions) = inner.sessions.lock() {
        let is_current = sessions
            .get(&profile_key)
            .is_some_and(|s| Arc::ptr_eq(&s.pending, &pending));
        if is_current {
            sessions.remove(&profile_key);
            if let Ok(mut by_inst) = inner.instance_to_profile.lock()
                && by_inst.get(&instance_id).map(String::as_str) == Some(profile_key.as_str())
            {
                by_inst.remove(&instance_id);
            }
        }
        is_current
    } else {
        false
    };
    fail_all_pending(&pending);
    if was_current {
        inner.events.emit(ChromeBridgeEvent::ProfileDisconnected {
            profile_key,
            reason: disconnect_reason,
        });
    }
}

fn decode_inbound_json(
    raw: &[u8],
    reassembler: &mut ChunkReassembler,
    now_ms: u64,
) -> Result<Option<Value>, FramingError> {
    let val: Value =
        serde_json::from_slice(raw).map_err(|_| FramingError::InvalidJson("malformed JSON"))?;
    if val.get("t").and_then(Value::as_str) == Some("chunk") {
        let chunk: ChunkFrame = serde_json::from_value(val)
            .map_err(|_| FramingError::InvalidChunk("invalid chunk fields"))?;
        match reassembler.feed(chunk, now_ms)? {
            Some(reassembled) => {
                let parsed: Value = serde_json::from_str(&reassembled)
                    .map_err(|_| FramingError::InvalidJson("reassembled chunk is not JSON"))?;
                Ok(Some(parsed))
            }
            None => Ok(None),
        }
    } else {
        Ok(Some(val))
    }
}

async fn handle_inbound_message(
    inner: &BrokerInner,
    profile_key: &str,
    pending: &Arc<StdMutex<HashMap<String, PendingRpc>>>,
    attached_tabs: &Arc<StdMutex<Vec<i64>>>,
    out_tx: &mpsc::Sender<Vec<u8>>,
    msg: Value,
) {
    let Some(t) = msg.get("t").and_then(Value::as_str) else {
        return;
    };
    match t {
        "ping" => {
            update_attached_tabs(attached_tabs, &msg);
            let pong = json!({
                "v": PROTOCOL_VERSION,
                "t": "pong",
                "ts": msg.get("ts").and_then(Value::as_u64).unwrap_or_else(now_unix_ms),
                "epoch": inner.epoch,
            });
            if let Ok(bytes) = serde_json::to_vec(&pong) {
                let _ = out_tx.try_send(bytes);
            }
        }
        "pong" => {
            update_attached_tabs(attached_tabs, &msg);
        }
        "lifecycle.res" | "cdp.res" => {
            let Some(req_id) = msg.get("reqId").and_then(Value::as_str) else {
                return;
            };
            let waiter = pending.lock().ok().and_then(|mut g| g.remove(req_id));
            let Some(waiter) = waiter else {
                return;
            };
            let ok = msg.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let outcome = if ok {
                let value = msg
                    .get("result")
                    .or_else(|| msg.get("value"))
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                Ok(value)
            } else {
                let err_obj = msg.get("error");
                Err(ChromeBridgeError::Remote {
                    code: err_obj
                        .and_then(|e| e.get("code"))
                        .and_then(Value::as_str)
                        .unwrap_or("remote_error")
                        .to_owned(),
                    cdp_code: err_obj
                        .and_then(|e| e.get("cdpCode"))
                        .and_then(Value::as_i64),
                    message: err_obj
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("bridge operation failed")
                        .to_owned(),
                    nothing_sent: err_obj
                        .and_then(|e| e.get("nothingSent"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    next_step: err_obj
                        .and_then(|e| e.get("nextStep"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                })
            };
            let _ = waiter.tx.send(outcome);
        }
        "cdp.event" => {
            if let (Some(tab_id), Some(method)) = (
                msg.get("tabId").and_then(Value::as_i64),
                msg.get("method").and_then(Value::as_str),
            ) {
                inner.events.emit(ChromeBridgeEvent::CdpEvent {
                    profile_key: profile_key.to_owned(),
                    tab_id,
                    session_id: msg
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    method: method.to_owned(),
                    params: msg.get("params").cloned().unwrap_or_else(|| json!({})),
                });
            }
        }
        "cdp.detach" => {
            if let Some(tab_id) = msg.get("tabId").and_then(Value::as_i64) {
                let reason = match msg.get("reason").and_then(Value::as_str) {
                    Some("canceled_by_user") => ChromeDetachReason::CanceledByUser,
                    Some("replaced_with_devtools") => ChromeDetachReason::ReplacedWithDevtools,
                    Some("target_closed") => ChromeDetachReason::TargetClosed,
                    _ => ChromeDetachReason::TransportLost,
                };
                inner.events.emit(ChromeBridgeEvent::CdpDetach {
                    profile_key: profile_key.to_owned(),
                    tab_id,
                    reason,
                });
            }
        }
        "human.yield" => {
            if let Some(tab_id) = msg.get("tabId").and_then(Value::as_i64) {
                inner.events.emit(ChromeBridgeEvent::HumanYield {
                    profile_key: profile_key.to_owned(),
                    tab_id,
                    reason: msg
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("take_over_button")
                        .to_owned(),
                    at_ms: msg
                        .get("atMs")
                        .and_then(Value::as_u64)
                        .unwrap_or_else(now_unix_ms),
                });
            }
        }
        "human.resume" => {
            if let Some(tab_id) = msg.get("tabId").and_then(Value::as_i64) {
                inner.events.emit(ChromeBridgeEvent::HumanResume {
                    profile_key: profile_key.to_owned(),
                    tab_id,
                });
            }
        }
        "download.event" => {
            inner.events.emit(ChromeBridgeEvent::DownloadEvent {
                profile_key: profile_key.to_owned(),
                tab_id: msg.get("tabId").and_then(Value::as_i64),
                download_id: msg
                    .get("downloadId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                filename: msg
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                state: msg
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("in_progress")
                    .to_owned(),
                mime: msg.get("mime").and_then(Value::as_str).map(str::to_owned),
                total_bytes: msg.get("totalBytes").and_then(Value::as_u64),
            });
        }
        "tab.updated" => {
            if let Some(tab_id) = msg.get("tabId").and_then(Value::as_i64) {
                let url = msg.get("url").and_then(Value::as_str).map(str::to_owned);
                if let Some(ref u) = url
                    && let Some(origin) = crate::secrets::normalize_secret_origin(u)
                    && let Ok(mut map) = inner.tab_origins.lock()
                {
                    map.insert((profile_key.to_owned(), tab_id), origin);
                }
                inner.events.emit(ChromeBridgeEvent::TabUpdated {
                    profile_key: profile_key.to_owned(),
                    tab_id,
                    url,
                    title: msg.get("title").and_then(Value::as_str).map(str::to_owned),
                    status: msg.get("status").and_then(Value::as_str).map(str::to_owned),
                    discarded: msg
                        .get("discarded")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    minimized: msg
                        .get("minimized")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                });
            }
        }
        "tab.removed" => {
            if let Some(tab_id) = msg.get("tabId").and_then(Value::as_i64) {
                inner.events.emit(ChromeBridgeEvent::TabRemoved {
                    profile_key: profile_key.to_owned(),
                    tab_id,
                });
            }
        }
        _ => {}
    }
}

fn update_attached_tabs(attached_tabs: &Arc<StdMutex<Vec<i64>>>, msg: &Value) {
    if let Some(arr) = msg.get("attachedTabs").and_then(Value::as_array) {
        let tabs: Vec<i64> = arr.iter().filter_map(Value::as_i64).collect();
        if let Ok(mut guard) = attached_tabs.lock() {
            *guard = tabs;
        }
    }
}

async fn send_auth_error(stream: &mut IpcStream, err: &AuthError) {
    let payload = json!({
        "v": PROTOCOL_VERSION,
        "t": "auth.error",
        "code": err.wire_code(),
        "message": err.to_string(),
    });
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = write_frame_async(stream, &bytes, MAX_PRE_AUTH_FRAME_BYTES).await;
    }
}

fn fail_all_pending(pending: &Arc<StdMutex<HashMap<String, PendingRpc>>>) {
    if let Ok(mut guard) = pending.lock() {
        for (_, rpc) in guard.drain() {
            let _ = rpc.tx.send(Err(ChromeBridgeError::Disconnected));
        }
    }
}

fn is_cdp_read_method(method: &str) -> bool {
    if matches!(
        method,
        "Page.captureScreenshot"
            | "Page.captureSnapshot"
            | "Page.printToPDF"
            | "Page.getFrameTree"
            | "Page.getNavigationHistory"
            | "Page.getResourceContent"
            | "Page.getResourceTree"
            | "Page.getLayoutMetrics"
    ) {
        return true;
    }
    method.starts_with("Runtime.")
        || method.starts_with("DOM.")
        || method.starts_with("DOMSnapshot.")
        || method.starts_with("Accessibility.")
        || method.starts_with("Network.")
        || method.starts_with("Storage.")
        || method.starts_with("Fetch.")
        || method.starts_with("CSS.")
        || method.starts_with("IndexedDB.")
        || method.starts_with("CacheStorage.")
        || method.starts_with("Log.")
        || method.starts_with("Audits.")
        || method.starts_with("Performance.")
}

fn remaining_budget_ms(deadline: Instant) -> u64 {
    let now = Instant::now();
    deadline
        .saturating_duration_since(now)
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
