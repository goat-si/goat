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

pub(super) async fn receive(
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

/// A fresh authenticated RPC (first contact too) and whether the peer's hello carried board/1.
pub async fn fleet_hub_rpc(host: &Host, device_id: &str, request: Value) -> HubReply {
    if !valid_hub_request(&request) {
        return Err("Invalid Fleet Hub request".into());
    }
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
        let send = async {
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
            let body = PeerRpcBody::FleetHub {
                v: 1,
                scope: grant.scope_digest().to_owned(),
                request,
            };
            let (response, sender, _) = send_peer_rpc(client, body)
                .await
                .map_err(|_| "Fleet Hub reply unavailable")?;
            if sender != node || !grant.verified(host).await {
                return Err(DENIED);
            }
            if !response.ok || response.error.is_some() {
                return Err(match response.error {
                    Some(e) if e.reason == "hub_refused" => "Fleet Hub request declined",
                    _ => DENIED,
                });
            }
            let reply: Reply =
                serde_json::from_value(response.value.ok_or(DENIED)?).map_err(|_| DENIED)?;
            if reply.v != 1 || reply.scope != grant.scope_digest() || !bounded(&reply.reply) {
                return Err(DENIED);
            }
            Ok((reply.reply, features))
        };
        tokio::select! {
            biased;
            _ = grant.revoked(host) => Err(DENIED),
            result = send => result,
        }
    };
    tokio::time::timeout(TIMEOUT, operation)
        .await
        .unwrap_or(Err("Fleet Hub request timed out"))
        .map_err(str::to_owned)
}

#[cfg(test)]
#[path = "fleet_hub_tests.rs"]
mod tests;
