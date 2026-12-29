//! Shared Pen 2 peer RPC handshake, incarnation fencing, capability check, and WebSocket framing.

use std::fmt;

use serde::de::DeserializeOwned;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Utf8Bytes;

use super::*;

/// Failure opening a peer WebSocket stream and verifying its `mesh_hello`.
#[derive(Debug)]
pub(crate) enum PeerWsOpenError {
    HttpStatus(u16, String),
    IdentityMismatch,
    Unavailable(String),
}

impl fmt::Display for PeerWsOpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HttpStatus(_, msg) | Self::Unavailable(msg) => f.write_str(msg),
            Self::IdentityMismatch => f.write_str("peer identity mismatch"),
        }
    }
}

/// Failure reading a single WebSocket text frame from a peer RPC stream.
#[derive(Debug)]
pub(crate) enum WsTextError {
    Closed,
    Transport(String),
}

/// Opens a peer stream, upgrades it to WebSocket at `uri`, and verifies `mesh_hello`.
/// Closes the socket before returning any hello error.
pub(crate) async fn open_peer_ws_hello(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    uri: &str,
    expect_device: Option<String>,
) -> Result<(WebSocketStream<PeerIo>, PeerHello), PeerWsOpenError> {
    let stream = transport
        .open(target.clone())
        .await
        .map_err(|err| PeerWsOpenError::Unavailable(err.to_string()))?;
    let (mut socket, _) = match tokio_tungstenite::client_async_with_config(
        uri,
        stream,
        Some(crate::remote_links::ws_config()),
    )
    .await
    {
        Ok(pair) => pair,
        Err(err) => {
            if let tokio_tungstenite::tungstenite::Error::Http(ref resp) = err {
                return Err(PeerWsOpenError::HttpStatus(
                    resp.status().as_u16(),
                    err.to_string(),
                ));
            }
            return Err(PeerWsOpenError::Unavailable(err.to_string()));
        }
    };
    let check = HelloCheck { expect_device };
    match read_hello(&mut socket, &check).await {
        Ok(hello) => Ok((socket, hello)),
        Err(HelloError::Identity) => {
            let _ = socket.close(None).await;
            Err(PeerWsOpenError::IdentityMismatch)
        }
        Err(err) => {
            let _ = socket.close(None).await;
            Err(PeerWsOpenError::Unavailable(err.to_string()))
        }
    }
}

pub(crate) fn has_capability(hello: &PeerHello, capability: &str) -> bool {
    hello.hello.capabilities.iter().any(|c| c == capability)
}

/// Reads the next WebSocket text frame, skipping control/non-text frames (optionally answering Ping).
pub(crate) async fn read_ws_text_frame(
    socket: &mut WebSocketStream<PeerIo>,
    reply_ping: bool,
) -> Result<Utf8Bytes, WsTextError> {
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => return Ok(text),
            Some(Ok(Message::Ping(payload))) => {
                if reply_ping {
                    let _ = socket.send(Message::Pong(payload)).await;
                }
            }
            Some(Ok(Message::Close(_))) | None => return Err(WsTextError::Closed),
            Some(Ok(_)) => continue,
            Some(Err(err)) => return Err(WsTextError::Transport(err.to_string())),
        }
    }
}

pub(super) struct RpcMemberTarget {
    pub(super) target: ServiceTarget,
    pub(super) member_gen: u64,
    pub(super) offline: bool,
    pub(super) known_no_mux: bool,
}

pub(super) enum PeerCloseError {
    Unsupported(&'static str),
    Unreachable(&'static str),
}

pub(super) struct OneShotRpcSpec<'a> {
    pub(super) path: &'a str,
    pub(super) rpc_name: &'a str,
    pub(super) required_capability: Option<&'a str>,
    pub(super) close_error: PeerCloseError,
    pub(super) unreadable_msg: &'a str,
}

impl PenLinks {
    /// Resolves and authorizes `(pen_node_id, device_id)` before launching a peer RPC.
    pub(super) fn resolve_rpc_member(
        &self,
        pen_node_id: &str,
        device_id: &str,
    ) -> Result<RpcMemberTarget, PeerStatusError> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(PeerStatusError::NotFound);
        }
        let resolved = {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let Some(m) = held.get(pen_node_id) else {
                return Err(PeerStatusError::NotFound);
            };
            RpcMemberTarget {
                target: ServiceTarget {
                    node_id: m.info.node_id.clone(),
                    noise_pub: m.info.noise_pub.clone(),
                },
                member_gen: m.member_gen,
                offline: !m.info.online && !m.connected,
                known_no_mux: m
                    .last_hello
                    .as_ref()
                    .is_some_and(|h| !has_capability(h, MESH_CAP_MUX)),
            }
        };
        if self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
            || self.machine_enabled(device_id) != Some(true)
            || self.alerts.claimed(pen_node_id).is_some()
        {
            return Err(PeerStatusError::NotFound);
        }
        Ok(resolved)
    }

    /// Admits a dial slot and re-verifies incarnation right after admission before marking started.
    pub(super) async fn admit_rpc_slot(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        tracker: Option<&RemoteAttemptTracker>,
    ) -> Result<goat2_mesh::connect::DialSlot, PeerStatusError> {
        let slot = self
            .links
            .gate()
            .admit(self.dial_rank_for_node(pen_node_id))
            .await;
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(PeerStatusError::NotFound);
        }
        if let Some(tracker) = tracker {
            tracker.mark_started();
        }
        Ok(slot)
    }

    /// Validates `mesh_hello` and fires `on_rpc_identity_refused` / `on_rpc_version_mismatch` on mismatch.
    pub(super) async fn read_rpc_hello(
        &self,
        socket: &mut WebSocketStream<PeerIo>,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        rpc_name: &str,
    ) -> Result<PeerHello, PeerStatusError> {
        let check = HelloCheck {
            expect_device: Some(device_id.to_owned()),
        };
        match read_hello(socket, &check).await {
            Ok(hello) => Ok(hello),
            Err(HelloError::Identity) => {
                self.on_rpc_identity_refused(
                    pen_node_id,
                    device_id,
                    member_gen,
                    &format!("{rpc_name} peer hello refused: device id mismatch"),
                );
                Err(PeerStatusError::IdentityMismatch)
            }
            Err(HelloError::Version) => {
                self.on_rpc_version_mismatch(pen_node_id, device_id, member_gen);
                Err(PeerStatusError::VersionMismatch)
            }
            Err(e) => Err(PeerStatusError::Unreachable(e.to_string())),
        }
    }

    /// Defense-in-depth check that payload machine id matches the bound device id.
    pub(super) fn verify_rpc_payload_device(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        payload_node_id: &str,
        rpc_name: &str,
    ) -> Result<(), PeerStatusError> {
        if payload_node_id != device_id {
            self.on_rpc_identity_refused(
                pen_node_id,
                device_id,
                member_gen,
                &format!("{rpc_name} payload machine id did not match bound device id"),
            );
            return Err(PeerStatusError::IdentityMismatch);
        }
        Ok(())
    }

    /// Runs an admitted single-response JSON peer RPC: incarnation check, dial, `mesh_hello`,
    /// optional capability check, WS text frame decode, payload device binding, and post-decode
    /// incarnation verification.
    #[allow(clippy::too_many_arguments)] // reason: bundles peer incarnation, target, spec, and dial slot
    pub(super) async fn fetch_one_shot_peer_json_admitted<T: DeserializeOwned>(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        target: &ServiceTarget,
        spec: OneShotRpcSpec<'_>,
        extract_node_id: impl FnOnce(&T) -> &str,
        _slot: &goat2_mesh::connect::DialSlot,
    ) -> Result<(PeerHello, T, u64), PeerStatusError> {
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(PeerStatusError::NotFound);
        }
        let mut socket = dial_path(&self.transport, target, spec.path)
            .await
            .map_err(|e| PeerStatusError::Unreachable(e.to_string()))?;
        let hello = self
            .read_rpc_hello(
                &mut socket,
                pen_node_id,
                device_id,
                member_gen,
                spec.rpc_name,
            )
            .await?;
        if let Some(cap) = spec.required_capability
            && !has_capability(&hello, cap)
        {
            return Err(PeerStatusError::Unsupported(format!(
                "remote host does not advertise {cap} capability"
            )));
        }
        let payload_text =
            read_ws_text_frame(&mut socket, false)
                .await
                .map_err(|err| match err {
                    WsTextError::Closed => match spec.close_error {
                        PeerCloseError::Unsupported(msg) => {
                            PeerStatusError::Unsupported(msg.into())
                        }
                        PeerCloseError::Unreachable(msg) => {
                            PeerStatusError::Unreachable(msg.into())
                        }
                    },
                    WsTextError::Transport(msg) => PeerStatusError::Unreachable(msg),
                })?;
        let payload_bytes = payload_text.len() as u64;
        let payload: T = serde_json::from_str(&payload_text)
            .map_err(|_| PeerStatusError::Unsupported(spec.unreadable_msg.into()))?;
        self.verify_rpc_payload_device(
            pen_node_id,
            device_id,
            member_gen,
            extract_node_id(&payload),
            spec.rpc_name,
        )?;
        if !self.is_valid_rpc_incarnation(pen_node_id, device_id, member_gen) {
            return Err(PeerStatusError::NotFound);
        }
        Ok((hello, payload, payload_bytes))
    }

    // Fence the entire outbound future, including time queued on the shared dial gate.
    pub(super) async fn guard_peer_rpc<T>(
        &self,
        node: &str,
        device: &str,
        generation: u64,
        future: impl Future<Output = Result<T, PeerStatusError>>,
    ) -> Result<T, PeerStatusError> {
        let mut changed = self.state_tx.subscribe();
        if !self.is_valid_rpc_incarnation(node, device, generation) {
            return Err(PeerStatusError::NotFound);
        }
        tokio::pin!(future);
        loop {
            tokio::select! {
                biased;
                result = changed.changed() => {
                    if result.is_err() || !self.is_valid_rpc_incarnation(node, device, generation) {
                        return Err(PeerStatusError::NotFound);
                    }
                }
                result = &mut future => {
                    let _guard = self.reconcile_lock.lock().unwrap_or_else(|p| p.into_inner());
                    let current = self.is_current_rpc_incarnation_locked(node, device, generation);
                    // The request itself can raise an identity alert. Preserve that refusal only
                    // while the same enabled binding and member incarnation still exist.
                    let allowed = current && (matches!(&result, Err(PeerStatusError::IdentityMismatch))
                        || self.alerts.claimed(node).is_none());
                    return if allowed { result } else { Err(PeerStatusError::NotFound) };
                },
            }
        }
    }

    pub(super) async fn run_guarded_peer_rpc_until<T>(
        &self,
        node: &str,
        device: &str,
        generation: u64,
        deadline: tokio::time::Instant,
        future: impl Future<Output = Result<T, PeerStatusError>>,
    ) -> Result<Result<T, PeerStatusError>, tokio::time::error::Elapsed> {
        tokio::time::timeout_at(
            deadline,
            self.guard_peer_rpc(node, device, generation, future),
        )
        .await
    }

    pub(super) async fn run_guarded_peer_rpc_timeout<T>(
        &self,
        node: &str,
        device: &str,
        generation: u64,
        timeout: Duration,
        timeout_msg: &str,
        future: impl Future<Output = Result<T, PeerStatusError>>,
    ) -> Result<T, PeerStatusError> {
        let deadline = tokio::time::Instant::now() + timeout;
        self.run_guarded_peer_rpc_until(node, device, generation, deadline, future)
            .await
            .unwrap_or_else(|_| Err(PeerStatusError::Unreachable(timeout_msg.into())))
    }

    /// Caller must hold `self.reconcile_lock`.
    pub(super) fn is_valid_rpc_incarnation_locked(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        self.is_current_rpc_incarnation_locked(pen_node_id, device_id, member_gen)
            && self.alerts.claimed(pen_node_id).is_none()
    }

    /// Caller must hold `self.reconcile_lock`; identity alerts do not change membership.
    pub(super) fn is_current_rpc_incarnation_locked(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        !self.stopped.load(Ordering::SeqCst)
            && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
            && self.machine_enabled(device_id) == Some(true)
            && self
                .members
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(pen_node_id)
                .is_some_and(|m| m.member_gen == member_gen)
    }

    pub(super) fn is_valid_rpc_incarnation(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) -> bool {
        let _reconcile = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.is_valid_rpc_incarnation_locked(pen_node_id, device_id, member_gen)
    }
}
