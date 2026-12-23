//! The OpenCodex Child link over Pen 2 (peer RPC `opencodex_child_link`) as `/mesh/rpc` serves it: who may ask, which
//! Pen identity the forward is bound to, and where the programs are. The supervision itself is
//! [goat2_host_service::service::opencodex_child_link].
//!
//! The asker must be a full peer (`RemoteUpdate`) and a bound Pen member of this machine, and its request must arrive
//! on a Pen session whose proven Noise key is the one this machine's view holds for it: the forward is bound to
//! exactly that node and key, so a request can never aim the tunnel at another machine. The same check runs again
//! before every forward restart and while the link is attached.

use std::sync::Arc;

use goat2_contracts::opencodex_child_link::{OpenCodexChildLinkRequest, OpenCodexChildLinkStatus};
use goat2_host_service::service::opencodex_child_link::{
    AttachRequest, ChildLinkPrograms, ChildLinkSupervisor, LinkOwner, OwnerCheck, Refusal,
    effective_codex_home, effective_opencodex_home, locate_ocx_child, ocx_user_home,
};

use crate::api::{ErrorCode, WsHost};
use crate::mcp::remote_dispatch::PeerRpcResponse;
use crate::pen_links::PenLinks;
use crate::ws::peer::{Peer, PeerAccess, PeerCapability};

/// The supervisor a host serves the link with ([WsHost::opencodex_child_link]).
pub type Handle = Arc<ChildLinkSupervisor>;

/// A refusal on the wire: code, reason, message, retryable.
pub type LinkError = (ErrorCode, &'static str, String, bool);

fn refusal(r: Refusal) -> LinkError {
    let code = match r {
        Refusal::InvalidRequest => ErrorCode::InvalidRequest,
        Refusal::NotOwner => ErrorCode::PermissionDenied,
        Refusal::Busy
        | Refusal::ShuttingDown
        | Refusal::ForwardFailed
        | Refusal::OcxChildStateUnknown => ErrorCode::Unavailable,
        _ => ErrorCode::FailedPrecondition,
    };
    (code, r.reason(), r.message(), r.retryable())
}

fn not_allowed() -> LinkError {
    (
        ErrorCode::PermissionDenied,
        "not_allowed",
        "Only a full peer may link this machine to its OpenCodex Home".to_owned(),
        false,
    )
}

fn not_pen_member() -> LinkError {
    (
        ErrorCode::PermissionDenied,
        "not_pen_member",
        "Only a bound Pen member of this machine, asking over its own Pen session, may link it to OpenCodex".to_owned(),
        false,
    )
}

/// The asker as this machine knows it now: bound to a device both ways, enabled, without an identity alert, and with
/// exactly `noise_pub` in this machine's Pen view. None when any of that does not hold.
#[must_use]
pub fn verified_owner(links: &Arc<PenLinks>, node_id: &str, noise_pub: &str) -> Option<LinkOwner> {
    let device = links.bound_device_for_node(node_id)?;
    if device.trim().is_empty()
        || noise_pub.is_empty()
        || links.resolve_bound_device(&device).as_deref() != Some(node_id)
        || !links.is_authorized_bound_peer(node_id)
        || links.machine_enabled(&device) != Some(true)
        || links.alerts().iter().any(|a| {
            a.holder
                .as_ref()
                .is_some_and(|h| h.node_id == device || h.node_id == node_id)
        })
    {
        return None;
    }
    let resolved = links.resolve_peer(node_id)?;
    (resolved.target.node_id == node_id
        && resolved.expect_device.as_deref() == Some(device.as_str())
        && resolved.target.noise_pub == noise_pub)
        .then(|| LinkOwner {
            node_id: node_id.to_owned(),
            device_id: device,
            noise_pub: noise_pub.to_owned(),
        })
}

/// The owner check the supervisor runs before each forward restart and while attached: still a full peer, still the
/// same bound member with the same key, read from the host's current Pen session each time (each Pen run makes a new
/// access handle). It holds the host until the supervisor stops (host shutdown).
struct HostOwnerCheck {
    host: Arc<dyn WsHost>,
}

impl OwnerCheck for HostOwnerCheck {
    fn still_owner(&self, owner: &LinkOwner) -> bool {
        let full_peer = self
            .host
            .memory()
            .and_then(|memory| memory.peer_access())
            .is_some_and(|access| access.peer_may(&owner.node_id, PeerCapability::RemoteUpdate));
        full_peer
            && self
                .host
                .pen_links()
                .and_then(|links| verified_owner(&links, &owner.node_id, &owner.noise_pub))
                .as_ref()
                == Some(owner)
    }
}

/// This channel's `goat2-pen` and node, `ocx-child`, and the locks of the homes `ocx-child` changes.
fn programs(supervisor: &ChildLinkSupervisor) -> Option<ChildLinkPrograms> {
    let node = goat2_host_peer::pen::pen_node(supervisor.data_dir()?);
    let user_home = goat2_engine_api::home::host_home();
    // The homes ocx-child changes, as ocx-child itself resolves them; the lock is inside each.
    let ocx_home = ocx_user_home()
        .or_else(|| user_home.clone())
        .unwrap_or_default();
    let lock_homes = vec![
        effective_opencodex_home(&ocx_home),
        effective_codex_home(&ocx_home),
    ];
    Some(ChildLinkPrograms {
        pen: crate::pen_links::pen_binary(node.channel),
        pen_home_env: node.channel.home_env(),
        pen_home: node.dir,
        ocx_child: locate_ocx_child(user_home.as_deref()),
        lock_homes,
    })
}

/// Serves one `opencodex_child_link` request that arrived on a Pen session proving `proven_noise` for `peer`.
pub async fn serve(
    host: Arc<dyn WsHost>,
    peer: &Peer,
    proven_noise: Option<&str>,
    access: &Arc<PeerAccess>,
    request: OpenCodexChildLinkRequest,
) -> Result<OpenCodexChildLinkStatus, LinkError> {
    if !access.peer_may(&peer.node_id, PeerCapability::RemoteUpdate) {
        return Err(not_allowed());
    }
    let owner = proven_noise
        .zip(host.pen_links())
        .and_then(|(noise, links)| verified_owner(&links, &peer.node_id, noise))
        .ok_or_else(not_pen_member)?;
    let supervisor = host
        .opencodex_child_link()
        .ok_or_else(|| refusal(Refusal::ShuttingDown))?;
    let check: Arc<dyn OwnerCheck> = Arc::new(HostOwnerCheck {
        host: Arc::clone(&host),
    });
    let programs = programs(&supervisor);
    if let OpenCodexChildLinkRequest::Status {} = request {
        // After the one-time restore: a restarted machine reports its recorded link (decommission detaches by it).
        return Ok(match &programs {
            Some(programs) => supervisor.restored_status(&owner, programs, check).await,
            None => supervisor.status(&owner),
        });
    }
    let programs = programs.ok_or_else(|| refusal(Refusal::RecordUnwritable))?;
    supervisor.restore_once(&programs, Arc::clone(&check)).await;
    match request {
        OpenCodexChildLinkRequest::Attach {
            link_id,
            api_key_id,
            key,
            tunnel_port,
            home_listener_port,
        } => {
            let request = AttachRequest {
                link_id,
                api_key_id,
                key,
                tunnel_port,
                home_listener_port,
            };
            supervisor
                .attach(owner.clone(), request, &programs, check)
                .await
        }
        OpenCodexChildLinkRequest::Detach { link_id } => {
            supervisor.detach(&owner, &link_id, &programs, check).await
        }
        OpenCodexChildLinkRequest::Status {} => Ok(supervisor.status(&owner)),
    }
    .map_err(refusal)
}

/// [serve] as a `/mesh/rpc` answer.
pub async fn serve_rpc(
    host: Arc<dyn WsHost>,
    peer: &Peer,
    proven_noise: Option<&str>,
    access: &Arc<PeerAccess>,
    req_id: String,
    request: OpenCodexChildLinkRequest,
) -> PeerRpcResponse {
    match serve(host, peer, proven_noise, access, request).await {
        Ok(status) => match serde_json::to_value(&status) {
            Ok(value) => PeerRpcResponse::ok(req_id, value),
            Err(_) => PeerRpcResponse::err(
                req_id,
                ErrorCode::Internal,
                "internal",
                "could not encode the status",
                false,
            ),
        },
        Err((code, reason, message, retryable)) => {
            PeerRpcResponse::err(req_id, code, reason, message, retryable)
        }
    }
}

/// When this host starts serving its Pen peers: once this machine's Pen links know their members (at most two
/// minutes), the supervised link is picked up again (its forward restarted). Runs once per host. The wait holds the
/// host (and with it its store), so the host's shutdown ends it at once: a restarted host can reopen its data folder.
pub fn restore_when_ready(host: Arc<dyn WsHost>) {
    let Some(supervisor) = host.opencodex_child_link() else {
        return;
    };
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    runtime.spawn(async move {
        let ready = async {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
            while tokio::time::Instant::now() < deadline
                && host
                    .pen_links()
                    .is_none_or(|links| links.bound_members().is_empty())
            {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        };
        tokio::select! {
            biased;
            () = supervisor.closed() => return,
            () = ready => {}
        }
        // read once Pen's links are up, so a host that fell back to Go meanwhile restarts the forward with Go
        let Some(programs) = programs(&supervisor) else {
            return;
        };
        let check: Arc<dyn OwnerCheck> = Arc::new(HostOwnerCheck { host });
        supervisor.restore_once(&programs, check).await;
    });
}

#[cfg(test)]
#[path = "opencodex_child_link_tests.rs"]
mod tests;
