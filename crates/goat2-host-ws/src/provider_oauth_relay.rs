//! Home-host automatic loopback relay for remote provider browser OAuth sign-in.
//!
//! When a local Desktop/Web UI connection (`phone.is_none()`) starts a **new** sign-in flow on a
//! remote machine (`auth_flow_created == Some(true)`) and that flow emits a loopback OAuth URL
//! (`http://localhost:<port>/...` or `http://127.0.0.1:<port>/...` with a non-empty `state`),
//! this module binds a short-lived, single-use loopback listener on the user's home machine so the
//! browser redirect lands cleanly and is forwarded over the authenticated Pen 2 channel via
//! `ClientFrame::ProviderAuthComplete`.
//!
//! Security invariants (C4):
//! - **Explicit flow-creation authority (P1-2):** passive `subscribe_providers` feeds, paired
//!   phones (`phone.is_some()`), and second connections joining an existing flow
//!   (`auth_flow_created != Some(true)`) NEVER arm a listener.
//! - **Host-shared single state machine (P1-3):** slots live on `App`, tied to `owner_conn_id` so
//!   WebSocket disconnect tears down owned listeners, while manual `ProviderAuthComplete`,
//!   `ProviderAuthCancel`, or `ProviderAuthLogout` from any connection atomically cancels the slot.
//! - **Atomic dual-stack bind (P1-3):** `localhost` binds `127.0.0.1:<port>` then `[::1]:<port>`;
//!   if `[::1]` is busy (`AddrInUse`), IPv4 is dropped immediately and `PortBusy` is reported.
//! - **SSRF & DoS caps:** strict `GET`-only, single exact `Host` header, exact path & constant-time
//!   `state` match (requires non-empty `state`), non-consuming rejection on mismatch, max 8 active
//!   listeners per host, max 4 concurrent connections / 32 total requests per listener, 3 s read
//!   timeout, 16 KiB request cap, and CSP-locked no-script HTML responses.
//! - **Lost-reply safety (P1-3):** if the remote RPC times out after claiming the callback, the
//!   code is NEVER replayed; a best-effort remote `RefreshProviders` reconciles UI state.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, MachineRef, ProviderAuthInteraction, ProviderAuthPhase, ProviderAuthState,
    ProviderInstanceId, ProviderLoopbackRelayState,
};
use goat2_engine_api::loopback_callback::{
    LoopbackCallback, LoopbackHostFamily, checked_target, is_matching_error_callback,
    parse_loopback_callback,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinHandle;

use crate::api::WsHost;

/// Maximum concurrent active loopback listeners across this home host.
pub const MAX_ACTIVE_LISTENERS: usize = 8;
/// Maximum concurrent incoming TCP connections per listener.
const MAX_CONCURRENT_CONNS: usize = 4;
/// Maximum total HTTP requests handled by one listener before tearing down.
const MAX_TOTAL_REQUESTS: usize = 32;
/// Maximum HTTP request head bytes read per connection.
const MAX_REQUEST_BYTES: usize = 16 * 1024;
/// Maximum time allowed to read an HTTP request head.
const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// Maximum lifetime of an armed relay listener (6 minutes).
const SLOT_TTL: Duration = Duration::from_secs(360);
/// Upper bound waiting for the remote machine's `ProviderAuthComplete` RPC reply.
const REMOTE_COMPLETE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RelayKey {
    node_id: String,
    instance_id: String,
    flow_id: String,
}

#[derive(Clone, Debug)]
struct AuthorizedFlow {
    owner_conn_id: u64,
    machine: MachineRef,
    created_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotPhase {
    Armed,
    PortBusy,
    Delivering,
    Completed,
    Cancelled,
}

struct SlotInner {
    owner_conn_id: u64,
    port: u16,
    phase: Mutex<SlotPhase>,
    cancel: Notify,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl SlotInner {
    fn phase(&self) -> SlotPhase {
        *self.phase.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn cancel_now(&self) {
        let should_abort = {
            let mut phase = self.phase.lock().unwrap_or_else(|p| p.into_inner());
            if matches!(*phase, SlotPhase::Armed | SlotPhase::PortBusy) {
                *phase = SlotPhase::Cancelled;
                self.cancel.notify_waiters();
                true
            } else {
                // Never abort a task that is already `Delivering`: let the in-flight remote RPC
                // and browser HTTP response finish cleanly (it calls `cleanup_slot` on exit).
                false
            }
        };
        if should_abort
            && let Some(handle) = self.task.lock().unwrap_or_else(|p| p.into_inner()).take()
        {
            handle.abort();
        }
    }
}

#[derive(Default)]
struct RelayState {
    authorized: HashMap<RelayKey, AuthorizedFlow>,
    slots: HashMap<RelayKey, Arc<SlotInner>>,
}

/// Host-shared coordinator for home-side remote provider OAuth loopback listeners.
#[derive(Default)]
pub struct ProviderOAuthRelay {
    state: Arc<Mutex<RelayState>>,
}

impl ProviderOAuthRelay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that local UI connection `conn_id` explicitly created `(machine, instance_id, flow_id)`
    /// (`auth_flow_created == Some(true)`). Passive observers and phones must never call this.
    pub fn record_created_flow(
        &self,
        conn_id: u64,
        machine: &MachineRef,
        instance_id: &str,
        flow_id: &str,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        prune_stale_authorized(&mut state);
        // Cancel any superseded slot for the same `(node_id, instance_id)` with a different flow.
        let stale_keys: Vec<RelayKey> = state
            .slots
            .keys()
            .filter(|k| {
                k.node_id == machine.node_id && k.instance_id == instance_id && k.flow_id != flow_id
            })
            .cloned()
            .collect();
        for key in stale_keys {
            if let Some(slot) = state.slots.remove(&key) {
                slot.cancel_now();
            }
            state.authorized.remove(&key);
        }
        state.authorized.insert(
            RelayKey {
                node_id: machine.node_id.clone(),
                instance_id: instance_id.to_owned(),
                flow_id: flow_id.to_owned(),
            },
            AuthorizedFlow {
                owner_conn_id: conn_id,
                machine: machine.clone(),
                created_at: Instant::now(),
            },
        );
    }

    /// Cancel and tear down any relay slot(s) owned by `conn_id` when its UI WebSocket closes.
    pub fn release_connection(&self, conn_id: u64) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state
            .authorized
            .retain(|_, flow| flow.owner_conn_id != conn_id);
        let doomed: Vec<RelayKey> = state
            .slots
            .iter()
            .filter(|(_, slot)| slot.owner_conn_id == conn_id)
            .map(|(key, _)| key.clone())
            .collect();
        for key in doomed {
            if let Some(slot) = state.slots.remove(&key) {
                slot.cancel_now();
            }
        }
    }

    /// Atomically cancel relay slot(s) for `(node_id, instance_id)` (optionally narrowed to
    /// `flow_id`) when manual `ProviderAuthComplete`, `ProviderAuthCancel`, or `ProviderAuthLogout`
    /// is sent from any connection.
    pub fn cancel_flow(&self, node_id: &str, instance_id: &str, flow_id: Option<&str>) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let matches = |k: &RelayKey| {
            k.node_id == node_id
                && k.instance_id == instance_id
                && flow_id.is_none_or(|id| k.flow_id == id)
        };
        state.authorized.retain(|k, _| !matches(k));
        let doomed: Vec<RelayKey> = state.slots.keys().filter(|k| matches(k)).cloned().collect();
        for key in doomed {
            if let Some(slot) = state.slots.remove(&key) {
                slot.cancel_now();
            }
        }
    }

    /// Synchronize a single remote `ProviderAuthState` (from a `command_result` or `providers`
    /// entry), arming an authorized loopback listener if needed and stamping `loopback_relay`.
    pub fn sync_auth_state(
        &self,
        host: Arc<dyn WsHost>,
        machine: &MachineRef,
        auth: &mut ProviderAuthState,
        local_ui: bool,
    ) {
        let instance_id = auth.instance_id.as_str().to_owned();
        let Some(flow_id) = auth.flow_id.clone().filter(|id| !id.is_empty()) else {
            if auth.phase != ProviderAuthPhase::Waiting {
                self.cancel_flow(&machine.node_id, &instance_id, None);
            }
            auth.loopback_relay = None;
            return;
        };

        if auth.phase != ProviderAuthPhase::Waiting {
            self.cancel_flow(&machine.node_id, &instance_id, Some(&flow_id));
            auth.loopback_relay = None;
            return;
        }

        let Some(auth_url) = callback_accepting_url(auth) else {
            auth.loopback_relay = None;
            return;
        };
        let allow_state_suffix = url::Url::parse(auth_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .is_some_and(|h| {
                h == "auth.openai.com"
                    || h.ends_with(".openai.com")
                    || h == "chatgpt.com"
                    || h.ends_with(".chatgpt.com")
            });
        let Some(callback) = parse_loopback_callback(auth_url, allow_state_suffix) else {
            auth.loopback_relay = None;
            return;
        };

        if !local_ui {
            auth.loopback_relay = Some(ProviderLoopbackRelayState::Unsupported);
            return;
        }

        let key = RelayKey {
            node_id: machine.node_id.clone(),
            instance_id: instance_id.clone(),
            flow_id: flow_id.clone(),
        };

        // Fast path: check existing slot or authorization under lock.
        let owner = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            prune_stale_authorized(&mut state);
            if let Some(slot) = state.slots.get(&key) {
                let phase = slot.phase();
                if slot.port == callback.port {
                    auth.loopback_relay = match phase {
                        SlotPhase::Armed => Some(ProviderLoopbackRelayState::Active),
                        SlotPhase::PortBusy => Some(ProviderLoopbackRelayState::PortBusy),
                        SlotPhase::Delivering | SlotPhase::Completed | SlotPhase::Cancelled => None,
                    };
                    return;
                }
                if let Some(old) = state.slots.remove(&key) {
                    old.cancel_now();
                }
            }
            let Some(authorized) = state.authorized.get(&key).cloned() else {
                // Passive observer or second connection that did not create this flow: never arm.
                auth.loopback_relay = None;
                return;
            };
            let active_count = state
                .slots
                .values()
                .filter(|slot| slot.phase() == SlotPhase::Armed)
                .count();
            if active_count >= MAX_ACTIVE_LISTENERS {
                auth.loopback_relay = Some(ProviderLoopbackRelayState::PortBusy);
                return;
            }
            authorized
        };

        // Bind loopback listener(s) synchronously via std::net (non-blocking) so we can report
        // Active vs PortBusy immediately before emitting the frame to the UI.
        let listeners = match bind_loopback_listeners(callback.host_family, callback.port) {
            Ok(listeners) => listeners,
            Err(_) => {
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                state.slots.insert(
                    key,
                    Arc::new(SlotInner {
                        owner_conn_id: owner.owner_conn_id,
                        port: callback.port,
                        phase: Mutex::new(SlotPhase::PortBusy),
                        cancel: Notify::new(),
                        task: Mutex::new(None),
                    }),
                );
                auth.loopback_relay = Some(ProviderLoopbackRelayState::PortBusy);
                return;
            }
        };

        let slot = Arc::new(SlotInner {
            owner_conn_id: owner.owner_conn_id,
            port: callback.port,
            phase: Mutex::new(SlotPhase::Armed),
            cancel: Notify::new(),
            task: Mutex::new(None),
        });

        let inserted = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if !state.authorized.contains_key(&key) {
                false
            } else if let Some(existing) = state.slots.get(&key) {
                auth.loopback_relay = match existing.phase() {
                    SlotPhase::Armed => Some(ProviderLoopbackRelayState::Active),
                    SlotPhase::PortBusy => Some(ProviderLoopbackRelayState::PortBusy),
                    _ => None,
                };
                return;
            } else {
                state.slots.insert(key.clone(), Arc::clone(&slot));
                true
            }
        };

        if !inserted {
            drop(listeners);
            auth.loopback_relay = None;
            return;
        }

        let relay_state = Arc::clone(&self.state);
        let slot_for_task = Arc::clone(&slot);
        let handle = tokio::spawn(async move {
            run_listener_task(
                relay_state,
                key,
                slot_for_task,
                host,
                owner.machine,
                callback,
                listeners,
            )
            .await;
        });
        *slot.task.lock().unwrap_or_else(|p| p.into_inner()) = Some(handle);
        auth.loopback_relay = Some(ProviderLoopbackRelayState::Active);
    }

    /// Synchronize every provider entry in a forwarded remote `providers` JSON frame.
    /// Zero allocations when no entry carries a `waiting` `authFlow` and no active slot exists for
    /// `machine`.
    pub fn sync_providers_frame_json(
        &self,
        host: Arc<dyn WsHost>,
        machine: &MachineRef,
        frame_value: &mut serde_json::Value,
        local_ui: bool,
    ) {
        let Some(entries) = frame_value
            .get_mut("providers")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return;
        };
        let has_slots_for_machine = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.slots.keys().any(|k| k.node_id == machine.node_id)
                || state
                    .authorized
                    .keys()
                    .any(|k| k.node_id == machine.node_id)
        };
        for entry in entries {
            let Some(auth_val) = entry.get_mut("authFlow") else {
                continue;
            };
            if auth_val.is_null() {
                continue;
            }
            let is_waiting =
                auth_val.get("phase").and_then(serde_json::Value::as_str) == Some("waiting");
            if !is_waiting && !has_slots_for_machine {
                continue;
            }
            let Ok(mut auth_state) = serde_json::from_value::<ProviderAuthState>(auth_val.clone())
            else {
                continue;
            };
            let prev_relay = auth_state.loopback_relay;
            self.sync_auth_state(Arc::clone(&host), machine, &mut auth_state, local_ui);
            if auth_state.loopback_relay != prev_relay
                && let Ok(updated) = serde_json::to_value(&auth_state)
            {
                *auth_val = updated;
            }
        }
    }

    #[cfg(test)]
    pub fn active_listener_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .slots
            .values()
            .filter(|s| s.phase() == SlotPhase::Armed)
            .count()
    }
}

fn prune_stale_authorized(state: &mut RelayState) {
    let now = Instant::now();
    state
        .authorized
        .retain(|_, flow| now.saturating_duration_since(flow.created_at) < SLOT_TTL);
}

fn callback_accepting_url(auth: &ProviderAuthState) -> Option<&str> {
    match auth.interaction.as_ref().and_then(Option::as_ref) {
        Some(ProviderAuthInteraction::Browser {
            url,
            accepts_callback: Some(true),
            ..
        }) => Some(url.as_str()),
        Some(ProviderAuthInteraction::Terminal {
            accepts_callback: Some(true),
            ..
        }) => auth.authorization_url.as_deref(),
        _ => None,
    }
}

fn bind_tcp_nonblocking(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let std_listener = std::net::TcpListener::bind(addr)?;
    std_listener.set_nonblocking(true)?;
    TcpListener::from_std(std_listener)
}

/// Bind loopback listener(s) atomically for `host_family`.
/// For `Localhost`, binds IPv4 first then IPv6; if IPv6 returns `AddrNotAvailable` or
/// `Unsupported` (IPv4-only machine), keeps IPv4; if IPv6 returns `AddrInUse` (or any other
/// error), drops IPv4 immediately and returns the error.
fn bind_loopback_listeners(
    family: LoopbackHostFamily,
    port: u16,
) -> std::io::Result<Vec<TcpListener>> {
    match family {
        LoopbackHostFamily::Ipv4Only => {
            let v4 =
                bind_tcp_nonblocking(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)))?;
            Ok(vec![v4])
        }
        LoopbackHostFamily::Ipv6Only => {
            let v6 = bind_tcp_nonblocking(SocketAddr::V6(SocketAddrV6::new(
                Ipv6Addr::LOCALHOST,
                port,
                0,
                0,
            )))?;
            Ok(vec![v6])
        }
        LoopbackHostFamily::Localhost => {
            let v4 =
                bind_tcp_nonblocking(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)))?;
            match bind_tcp_nonblocking(SocketAddr::V6(SocketAddrV6::new(
                Ipv6Addr::LOCALHOST,
                port,
                0,
                0,
            ))) {
                Ok(v6) => Ok(vec![v4, v6]),
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::AddrNotAvailable | ErrorKind::Unsupported
                    ) =>
                {
                    Ok(vec![v4])
                }
                Err(err) => {
                    drop(v4);
                    Err(err)
                }
            }
        }
    }
}

async fn run_listener_task(
    relay_state: Arc<Mutex<RelayState>>,
    key: RelayKey,
    slot: Arc<SlotInner>,
    host: Arc<dyn WsHost>,
    machine: MachineRef,
    callback: LoopbackCallback,
    listeners: Vec<TcpListener>,
) {
    let conn_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));
    let (claim_tx, mut claim_rx) = tokio::sync::mpsc::channel::<(TcpStream, String)>(1);
    let mut handled_requests: usize = 0;
    let deadline = tokio::time::sleep(SLOT_TTL);
    tokio::pin!(deadline);

    let claimed: Option<(TcpStream, String)> = loop {
        match slot.phase() {
            SlotPhase::Delivering => {
                // A connection task already won the atomic claim and is delivering the stream
                // over `claim_tx`; wait bounded by `deadline` instead of dropping it.
                break tokio::select! {
                    _ = &mut deadline => None,
                    maybe_won = claim_rx.recv() => maybe_won,
                };
            }
            SlotPhase::Armed if handled_requests < MAX_TOTAL_REQUESTS => {}
            _ => break None,
        }
        tokio::select! {
            _ = &mut deadline => break None,
            _ = slot.cancel.notified() => break None,
            maybe_won = claim_rx.recv() => break maybe_won,
            res = accept_any(&listeners) => {
                let Ok(mut stream) = res else {
                    break None;
                };
                let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
                    let _ = write_html_response(
                        &mut stream,
                        "429 Too Many Requests",
                        "Too many sign-in callback attempts.",
                    )
                    .await;
                    continue;
                };
                handled_requests += 1;
                let cb_clone = callback.clone();
                let slot_clone = Arc::clone(&slot);
                let tx_clone = claim_tx.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let reconstructed_url = match read_and_validate_request(&mut stream, &cb_clone).await {
                        RequestCheck::Valid(url) => url,
                        RequestCheck::Reject { status, message } => {
                            let _ = write_html_response(&mut stream, status, message).await;
                            return;
                        }
                        RequestCheck::Drop => return,
                    };
                    // Atomic single-use claim: Armed -> Delivering.
                    let won = {
                        let mut phase = slot_clone.phase.lock().unwrap_or_else(|p| p.into_inner());
                        if *phase == SlotPhase::Armed {
                            *phase = SlotPhase::Delivering;
                            true
                        } else {
                            false
                        }
                    };
                    if !won {
                        let _ = write_html_response(
                            &mut stream,
                            "409 Conflict",
                            "This sign-in flow is no longer waiting for a browser callback.",
                        )
                        .await;
                        return;
                    }
                    let _ = tx_clone.send((stream, reconstructed_url)).await;
                });
            }
        }
    };

    // Release listening port(s) immediately before awaiting remote RPC.
    drop(listeners);

    let Some((mut stream, callback_url)) = claimed else {
        cleanup_slot(&relay_state, &key, &slot, SlotPhase::Cancelled);
        return;
    };

    // Re-check owner connection authority before sending across Pen 2.
    let still_authorized = {
        let state = relay_state.lock().unwrap_or_else(|p| p.into_inner());
        state
            .authorized
            .get(&key)
            .is_some_and(|flow| flow.owner_conn_id == slot.owner_conn_id)
    };
    if !still_authorized {
        let _ = write_html_response(
            &mut stream,
            "410 Gone",
            "Sign-in was cancelled. Return to GOAT to start again.",
        )
        .await;
        cleanup_slot(&relay_state, &key, &slot, SlotPhase::Cancelled);
        return;
    }

    let deterministic_id = format!(
        "relay:{}:{}:{}",
        machine.node_id, key.instance_id, key.flow_id
    );
    let Ok(callback_url) = serde_json::from_value::<goat2_contracts::SignInCallbackUrl>(
        serde_json::Value::String(callback_url),
    ) else {
        let _ = write_html_response(&mut stream, "400 Bad Request", "Invalid callback URL.").await;
        cleanup_slot(&relay_state, &key, &slot, SlotPhase::Cancelled);
        return;
    };
    let complete_frame = ClientFrame::ProviderAuthComplete {
        req_id: format!("relay-complete-{}", uuid::Uuid::new_v4().simple()),
        client_request_id: deterministic_id,
        instance_id: ProviderInstanceId::new(key.instance_id.clone()),
        flow_id: key.flow_id.clone(),
        callback_url,
        machine: None,
    };

    match tokio::time::timeout(
        REMOTE_COMPLETE_TIMEOUT,
        Box::pin(host.remote_settings_rpc(&machine, complete_frame)),
    )
    .await
    {
        Ok(Ok(_)) => {
            let _ = write_html_response(
                &mut stream,
                "200 OK",
                "Sign-in forwarded to your remote machine. You can close this tab and return to GOAT.",
            )
            .await;
        }
        Ok(Err(_)) => {
            let _ = write_html_response(
                &mut stream,
                "400 Bad Request",
                "Sign-in could not be completed automatically. Return to GOAT to check status or paste the callback URL manually.",
            )
            .await;
        }
        Err(_) => {
            // Lost RPC reply: NEVER blindly replay an OAuth code. Trigger a best-effort remote
            // provider refresh so the UI reconciles the owner's true state.
            let refresh_host = Arc::clone(&host);
            let refresh_machine = machine.clone();
            let refresh_instance = ProviderInstanceId::new(key.instance_id.clone());
            tokio::spawn(async move {
                let refresh = ClientFrame::RefreshProviders {
                    req_id: format!("relay-refresh-{}", uuid::Uuid::new_v4().simple()),
                    client_request_id: format!("relay-refresh-{}", uuid::Uuid::new_v4().simple()),
                    instance_id: Some(refresh_instance),
                    cwd: None,
                    refresh_models: None,
                    machine: None,
                };
                let _ = tokio::time::timeout(
                    Duration::from_secs(15),
                    Box::pin(refresh_host.remote_settings_rpc(&refresh_machine, refresh)),
                )
                .await;
            });
            let _ = write_html_response(
                &mut stream,
                "202 Accepted",
                "Sign-in was forwarded to your remote machine, but confirmation timed out. Return to GOAT to check your provider status.",
            )
            .await;
        }
    }

    cleanup_slot(&relay_state, &key, &slot, SlotPhase::Completed);
}

fn cleanup_slot(
    relay_state: &Arc<Mutex<RelayState>>,
    key: &RelayKey,
    slot: &Arc<SlotInner>,
    terminal: SlotPhase,
) {
    {
        let mut phase = slot.phase.lock().unwrap_or_else(|p| p.into_inner());
        if !matches!(*phase, SlotPhase::Completed | SlotPhase::Cancelled) {
            *phase = terminal;
        }
    }
    let mut state = relay_state.lock().unwrap_or_else(|p| p.into_inner());
    if state
        .slots
        .get(key)
        .is_some_and(|current| Arc::ptr_eq(current, slot))
    {
        state.slots.remove(key);
    }
    state.authorized.remove(key);
}

async fn accept_any(listeners: &[TcpListener]) -> std::io::Result<TcpStream> {
    match listeners {
        [only] => only.accept().await.map(|(s, _)| s),
        [first, second, ..] => {
            tokio::select! {
                res = first.accept() => res.map(|(s, _)| s),
                res = second.accept() => res.map(|(s, _)| s),
            }
        }
        [] => Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "no listeners bound",
        )),
    }
}

enum RequestCheck {
    Valid(String),
    Reject {
        status: &'static str,
        message: &'static str,
    },
    Drop,
}

async fn read_and_validate_request(
    stream: &mut TcpStream,
    callback: &LoopbackCallback,
) -> RequestCheck {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let head_end = match tokio::time::timeout(READ_TIMEOUT, async {
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            if buf.len() + n > MAX_REQUEST_BYTES {
                return Some(Err(()));
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Some(Ok(pos));
            }
        }
    })
    .await
    {
        Ok(Some(Ok(pos))) => pos,
        Ok(Some(Err(()))) => {
            return RequestCheck::Reject {
                status: "431 Request Header Fields Too Large",
                message: "Callback request header is too large.",
            };
        }
        _ => return RequestCheck::Drop,
    };

    let Ok(head) = std::str::from_utf8(&buf[..head_end]) else {
        return RequestCheck::Reject {
            status: "400 Bad Request",
            message: "Invalid HTTP request encoding.",
        };
    };
    let mut lines = head.split("\r\n");
    let Some(request_line) = lines.next() else {
        return RequestCheck::Reject {
            status: "400 Bad Request",
            message: "Missing HTTP request line.",
        };
    };
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return RequestCheck::Reject {
            status: "400 Bad Request",
            message: "Malformed HTTP request line.",
        };
    };
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return RequestCheck::Reject {
            status: "505 HTTP Version Not Supported",
            message: "Unsupported HTTP version.",
        };
    }
    if method != "GET" {
        return RequestCheck::Reject {
            status: "405 Method Not Allowed",
            message: "Only GET sign-in callbacks are accepted.",
        };
    }
    if !target.starts_with('/') || target.contains('\r') || target.contains('\n') {
        return RequestCheck::Reject {
            status: "400 Bad Request",
            message: "Invalid callback request target.",
        };
    }

    // Require exactly one `Host` header matching the expected loopback host family + port.
    let mut host_header: Option<&str> = None;
    for line in lines {
        let Some((name, val)) = line.split_once(':') else {
            return RequestCheck::Reject {
                status: "400 Bad Request",
                message: "Malformed HTTP header.",
            };
        };
        if name.trim().eq_ignore_ascii_case("host") {
            if host_header.is_some() {
                return RequestCheck::Reject {
                    status: "400 Bad Request",
                    message: "Duplicate Host header rejected.",
                };
            }
            host_header = Some(val.trim());
        }
    }
    let Some(host_val) = host_header else {
        return RequestCheck::Reject {
            status: "400 Bad Request",
            message: "Missing Host header.",
        };
    };
    if !host_matches_callback(host_val, callback) {
        return RequestCheck::Reject {
            status: "400 Bad Request",
            message: "Host header does not match expected loopback callback.",
        };
    }

    let canonical_host = match callback.host_family {
        LoopbackHostFamily::Localhost => "localhost",
        LoopbackHostFamily::Ipv4Only => "127.0.0.1",
        LoopbackHostFamily::Ipv6Only => "[::1]",
    };
    let reconstructed = format!("http://{canonical_host}:{}{target}", callback.port);
    if checked_target(&reconstructed, callback).is_some() {
        RequestCheck::Valid(reconstructed)
    } else if is_matching_error_callback(&reconstructed, callback) {
        // Non-consuming rejection: never burn the one-shot slot before a valid code arrives.
        RequestCheck::Reject {
            status: "400 Bad Request",
            message: "Sign-in was denied or returned an error. Return to GOAT to try again.",
        }
    } else if target.starts_with("/favicon.ico") {
        RequestCheck::Reject {
            status: "404 Not Found",
            message: "Not found.",
        }
    } else {
        RequestCheck::Reject {
            status: "400 Bad Request",
            message: "This callback does not match the active sign-in flow.",
        }
    }
}

fn host_matches_callback(host_val: &str, callback: &LoopbackCallback) -> bool {
    let port = callback.port;
    let host_lc = host_val.to_ascii_lowercase();
    match callback.host_family {
        LoopbackHostFamily::Localhost => {
            host_lc == format!("localhost:{port}")
                || host_lc == format!("127.0.0.1:{port}")
                || host_lc == format!("[::1]:{port}")
        }
        LoopbackHostFamily::Ipv4Only => host_lc == format!("127.0.0.1:{port}"),
        LoopbackHostFamily::Ipv6Only => host_lc == format!("[::1]:{port}"),
    }
}

async fn write_html_response(
    stream: &mut TcpStream,
    status: &str,
    message: &str,
) -> std::io::Result<()> {
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>GOAT Sign-In</title>\
<style>body{{font-family:-apple-system,BlinkMacSystemFont,sans-serif;background:#111;color:#f2f2f2;\
display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;padding:24px}}\
main{{max-width:440px;padding:24px;border:1px solid #2a2a2a;border-radius:12px;background:#171717}}\
h1{{font-size:16px;margin:0 0 8px}}p{{font-size:14px;line-height:1.5;margin:0;color:#b8b8b8}}</style>\
</head><body><main><h1>GOAT</h1><p>{message}</p></main></body></html>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\n\
Content-Type: text/html; charset=utf-8\r\n\
Content-Length: {}\r\n\
Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\n\
X-Content-Type-Options: nosniff\r\n\
Referrer-Policy: no-referrer\r\n\
Cache-Control: no-store\r\n\
Connection: close\r\n\r\n\
{body}",
        body.len()
    );
    let _ = tokio::time::timeout(READ_TIMEOUT, stream.write_all(response.as_bytes())).await;
    let _ = stream.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_header_matching_is_strict_per_family_and_port() {
        let cb_localhost = parse_loopback_callback(
            "https://auth.example.com/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&state=nonce-123",
            false,
        )
        .unwrap();
        assert!(host_matches_callback("localhost:1455", &cb_localhost));
        assert!(host_matches_callback("127.0.0.1:1455", &cb_localhost));
        assert!(host_matches_callback("[::1]:1455", &cb_localhost));
        assert!(!host_matches_callback("evil.com:1455", &cb_localhost));
        assert!(!host_matches_callback("localhost:9999", &cb_localhost));
        assert!(!host_matches_callback("localhost", &cb_localhost));

        let cb_ipv4 = parse_loopback_callback(
            "https://auth.example.com/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A1456%2Fcb&state=nonce-123",
            false,
        )
        .unwrap();
        assert!(host_matches_callback("127.0.0.1:1456", &cb_ipv4));
        assert!(!host_matches_callback("localhost:1456", &cb_ipv4));
        assert!(!host_matches_callback("[::1]:1456", &cb_ipv4));
    }

    #[tokio::test]
    async fn localhost_dual_bind_fails_atomically_when_ipv6_is_busy() {
        let Ok(v6_occupant) = bind_tcp_nonblocking(SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::LOCALHOST,
            0,
            0,
            0,
        ))) else {
            // Host has no IPv6 loopback; skip.
            return;
        };
        let port = v6_occupant.local_addr().unwrap().port();
        // Verify IPv4 is free while IPv6 is busy, then ensure bind_loopback_listeners(Localhost)
        // refuses cleanly and does not leak the IPv4 bind.
        let err = bind_loopback_listeners(LoopbackHostFamily::Localhost, port);
        assert!(err.is_err(), "dual bind must fail when IPv6 port is busy");
        // Confirm IPv4 port was released immediately.
        let v4_after =
            bind_tcp_nonblocking(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)));
        assert!(
            v4_after.is_ok(),
            "IPv4 listener must be dropped immediately when IPv6 bind fails"
        );
        drop(v4_after);
        drop(v6_occupant);
    }
}
