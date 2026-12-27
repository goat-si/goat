//! Hub traffic uses a dedicated Pen RPC upgrade. The client supplies only a scope digest
//! until the peer independently checks its own binding and advertises fleet.hub/1.
//! No generic command, caller-supplied device identity or cached authorization is used.

use super::*;
use goat2_host_peer::peer::{HubFeatures, MESH_CAP_FLEET_HUB, hub_features};
use goat2_host_peer::rpc::{hub_reply_bounded as bounded, valid_hub_request};
pub use goat2_host_ports::mcp::fleet_hub_grant::FleetHubGrant;

const DENIED: &str = "Fleet Hub authorization unavailable";
const TIMEOUT: Duration = Duration::from_secs(30);

fn refused(id: String) -> PeerRpcResponse {
    PeerRpcResponse::err(
        id,
        ErrorCode::PermissionDenied,
        "not_allowed",
        DENIED,
        false,
    )
}

/// The owner side of a Hub request from `peer` (its grant is checked before and after the Hub runs it).
pub async fn receive(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    id: String,
    v: u8,
    scope: String,
    request: Value,
) -> PeerRpcResponse {
    let Some(grant) = FleetHubGrant::inbound() else {
        return refused(id);
    };
    if v != 1
        || !valid_hub_request(&request)
        || !grant.is_for(&peer.node_id, &scope, access)
        || !grant.verified(host).await
    {
        return refused(id);
    }
    let result = host
        .bot_runtime()
        .fleet_hub_request(host, grant.device(), request)
        .await;
    if !grant.verified(host).await {
        return refused(id);
    }
    match result {
        Ok(value) if bounded(&value) => {
            PeerRpcResponse::ok(id, json!({"v":1,"scope":scope,"reply":value}))
        }
        _ => PeerRpcResponse::err(
            id,
            ErrorCode::FailedPrecondition,
            "hub_refused",
            "Fleet Hub request declined",
            false,
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    v: u8,
    scope: String,
    reply: Value,
}

async fn hub_handshake(
    service: &RemoteDispatchService,
    node: &str,
    device: &str,
    scope: &str,
) -> Result<PeerRpcClient, &'static str> {
    let client = peer_rpc::open_scoped_peer_rpc(service, node, Some(scope))
        .await
        .map_err(|_| "Fleet Hub handshake unavailable")?;
    if client.peer_device_id != device
        || client.peer_node_id != node
        || !client.supports(MESH_CAP_FLEET_HUB)
    {
        return Err(DENIED);
    }
    Ok(client)
}

type HubReply = Result<(Value, HubFeatures), String>;

/// A reusable authenticated Fleet Hub RPC session over a single `/mesh/rpc` Pen stream.
///
/// Reuses one `PeerRpcClient` across sequential Hub transfer requests (offer, proactive state,
/// and blocks) while still verifying grant liveness and handling revocation on every call.
pub struct FleetHubSession {
    client: PeerRpcClient,
    device_id: String,
    node: String,
    grant: FleetHubGrant,
    features: HubFeatures,
    poisoned: bool,
}

impl FleetHubSession {
    pub fn features(&self) -> HubFeatures {
        self.features
    }

    /// Opens and handshakes a single authenticated Fleet Hub stream to `device_id`.
    pub async fn open(host: &Host, device_id: &str) -> Result<Self, String> {
        let operation = async {
            let access = host.inner.secrets.memory().peer_access().ok_or(DENIED)?;
            let node = host
                .inner
                .mesh
                .pen_links()
                .and_then(|l| l.resolve_bound_device(device_id))
                .ok_or(DENIED)?;
            let grant = FleetHubGrant::open(host, &access, &node)
                .await
                .ok_or(DENIED)?;
            if grant.device() != device_id {
                return Err(DENIED);
            }
            let handshake = async {
                let client = hub_handshake(
                    host.inner.mesh.remote_dispatch(),
                    &node,
                    device_id,
                    grant.scope_digest(),
                )
                .await?;
                if !grant.verified(host).await {
                    return Err(DENIED);
                }
                let features = hub_features(|cap| client.supports(cap));
                Ok(Self {
                    client,
                    device_id: device_id.to_owned(),
                    node: node.clone(),
                    grant: grant.clone(),
                    features,
                    poisoned: false,
                })
            };
            tokio::select! {
                biased;
                _ = grant.revoked(host) => Err(DENIED),
                result = handshake => result,
            }
        };
        tokio::time::timeout(TIMEOUT, operation)
            .await
            .unwrap_or(Err("Fleet Hub request timed out"))
            .map_err(str::to_owned)
    }

    /// Sends one authenticated Fleet Hub request on this open session.
    ///
    /// Marks the session poisoned on transport, timeout, revocation, or framing errors so callers
    /// cannot reuse a desynchronized socket.
    pub async fn call(&mut self, host: &Host, request: Value) -> Result<Value, String> {
        if self.poisoned {
            return Err("Fleet Hub session closed".into());
        }
        if !valid_hub_request(&request) {
            return Err("Invalid Fleet Hub request".into());
        }
        if self.client.peer_device_id != self.device_id
            || self.client.peer_node_id != self.node
            || self.grant.device() != self.device_id
        {
            self.poisoned = true;
            return Err(DENIED.into());
        }
        // Poison pessimistically before awaiting so external cancellation/timeout mid-flight
        // cannot leave a desynchronized socket reusable; cleared only on a completed round-trip.
        self.poisoned = true;
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let operation = async {
            let send = async {
                if !self.grant.verified(host).await {
                    return Err((DENIED, true));
                }
                let body = PeerRpcBody::FleetHub {
                    v: 1,
                    scope: self.grant.scope_digest().to_owned(),
                    request,
                };
                let response = rpc_round_trip(&mut self.client, body, deadline)
                    .await
                    .map_err(|_| ("Fleet Hub reply unavailable", true))?;
                if !self.grant.verified(host).await {
                    return Err((DENIED, true));
                }
                if !response.ok || response.error.is_some() {
                    return Err(match response.error {
                        Some(e) if e.reason == "hub_refused" => {
                            ("Fleet Hub request declined", false)
                        }
                        _ => (DENIED, true),
                    });
                }
                let reply: Reply = serde_json::from_value(response.value.ok_or((DENIED, true))?)
                    .map_err(|_| (DENIED, true))?;
                if reply.v != 1
                    || reply.scope != self.grant.scope_digest()
                    || !bounded(&reply.reply)
                {
                    return Err((DENIED, true));
                }
                Ok(reply.reply)
            };
            tokio::select! {
                biased;
                _ = self.grant.revoked(host) => Err((DENIED, true)),
                result = send => result,
            }
        };
        match tokio::time::timeout_at(deadline, operation).await {
            Ok(Ok(reply)) => {
                self.poisoned = false;
                Ok(reply)
            }
            Ok(Err((msg, poison))) => {
                if !poison {
                    self.poisoned = false;
                }
                Err(msg.to_owned())
            }
            Err(_) => Err("Fleet Hub request timed out".into()),
        }
    }

    /// Cleanly closes the underlying peer WebSocket within a bounded 500 ms timeout.
    pub async fn close(mut self) {
        let _ =
            tokio::time::timeout(Duration::from_millis(500), self.client.socket.close(None)).await;
    }
}

/// A fresh authenticated RPC (first contact too) and whether the peer's hello carried board/1.
pub async fn fleet_hub_rpc(host: &Host, device_id: &str, request: Value) -> HubReply {
    if !valid_hub_request(&request) {
        return Err("Invalid Fleet Hub request".into());
    }
    let operation = async {
        let mut session = FleetHubSession::open(host, device_id).await?;
        let features = session.features();
        let reply = session.call(host, request).await;
        session.close().await;
        reply.map(|value| (value, features))
    };
    tokio::time::timeout(TIMEOUT, operation)
        .await
        .unwrap_or_else(|_| Err("Fleet Hub request timed out".into()))
}

#[cfg(test)]
#[path = "fleet_hub_tests.rs"]
mod tests;
