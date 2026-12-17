//! This host's side of the OpenCodex Child link over Pen 2 (peer RPC `opencodex_child_link`): who may ask, which Pen
//! identity the forward is bound to, and where the programs are. The supervision itself is
//! [goat2_host_service::service::opencodex_child_link].
//!
//! The asker must be a full peer (`RemoteUpdate`) and a bound Pen member of this machine, and its request must arrive
//! on a Pen session whose proven Noise key is the one this machine's view holds for it: the forward is bound to
//! exactly that node and key, so a request can never aim the tunnel at another machine. The same check runs again
//! before every forward restart and while the link is attached.

use std::sync::{Arc, Weak};

use goat2_contracts::opencodex_child_link::{OpenCodexChildLinkRequest, OpenCodexChildLinkStatus};
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::peer::PeerCapability;
use goat2_host_service::service::opencodex_child_link::{
    AttachRequest, ChildLinkPrograms, LinkOwner, OwnerCheck, Refusal, effective_opencodex_home,
    locate_ocx_child, opencodex_home_lock,
};

use crate::api::ErrorCode;
use crate::core::{Host, Inner};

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
fn verified_owner(host: &Host, node_id: &str, noise_pub: &str) -> Option<LinkOwner> {
    verified_owner_in(&host.inner.mesh.pen_links()?, node_id, noise_pub)
}

fn verified_owner_in(
    links: &Arc<crate::pen_links::PenLinks>,
    node_id: &str,
    noise_pub: &str,
) -> Option<LinkOwner> {
    let device = links.bound_device_for_node(node_id)?;
    if device.trim().is_empty()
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
        && !noise_pub.is_empty()
        && resolved.target.noise_pub == noise_pub)
        .then(|| LinkOwner {
            node_id: node_id.to_owned(),
            device_id: device,
            noise_pub: noise_pub.to_owned(),
        })
}

/// The owner check the supervisor runs before each forward restart and while attached.
struct PeerOwnerCheck {
    inner: Weak<Inner>,
}

impl OwnerCheck for PeerOwnerCheck {
    fn still_owner(&self, owner: &LinkOwner) -> bool {
        let Some(inner) = self.inner.upgrade() else {
            return false;
        };
        let host = Host { inner };
        let full_peer = host
            .inner
            .secrets
            .memory()
            .peer_access()
            .is_some_and(|access| access.peer_may(&owner.node_id, PeerCapability::RemoteUpdate));
        full_peer && verified_owner(&host, &owner.node_id, &owner.noise_pub).as_ref() == Some(owner)
    }
}

fn owner_check(host: &Host) -> Arc<dyn OwnerCheck> {
    Arc::new(PeerOwnerCheck {
        inner: Arc::downgrade(&host.inner),
    })
}

/// This channel's `goat2-pen` and node, `ocx-child`, and the lock of the OpenCodex home `ocx-child` uses.
fn programs(host: &Host) -> ChildLinkPrograms {
    let node = goat2_host_peer::pen::pen_node(&host.inner.opts.data_dir);
    let user_home = goat2_engine_api::home::host_home();
    let home = user_home.clone().unwrap_or_default();
    ChildLinkPrograms {
        pen: crate::pen_links::pen_binary(node.channel),
        pen_home_env: node.channel.home_env(),
        pen_home: node.dir,
        ocx_child: locate_ocx_child(user_home.as_deref()),
        lock_file: opencodex_home_lock(&home, &effective_opencodex_home(&home)),
    }
}

/// Serves one `opencodex_child_link` request. `proven_noise` is the Noise key the Pen session this request arrived on
/// proved for its caller (None off a Pen session: refused).
pub async fn serve(
    host: &Host,
    node_id: &str,
    proven_noise: Option<&str>,
    access: Option<&Arc<PeerAccess>>,
    request: OpenCodexChildLinkRequest,
) -> Result<OpenCodexChildLinkStatus, LinkError> {
    if !access.is_some_and(|a| a.peer_may(node_id, PeerCapability::RemoteUpdate)) {
        return Err(not_allowed());
    }
    let owner = proven_noise
        .and_then(|noise| verified_owner(host, node_id, noise))
        .ok_or_else(not_pen_member)?;
    let supervisor = host.fleet_updater().child_link().clone();
    match request {
        OpenCodexChildLinkRequest::Status {} => Ok(supervisor.status(node_id)),
        OpenCodexChildLinkRequest::Attach {
            link_id,
            api_key_id,
            key,
            tunnel_port,
            home_listener_port,
        } => {
            let hold =
                crate::auto_update::hold_new_work(host).ok_or_else(|| refusal(Refusal::Busy))?;
            let request = AttachRequest {
                link_id,
                api_key_id,
                key,
                tunnel_port,
                home_listener_port,
            };
            supervisor
                .attach(owner, request, &programs(host), owner_check(host), hold)
                .await
                .map_err(refusal)
        }
        OpenCodexChildLinkRequest::Detach { link_id } => {
            let hold =
                crate::auto_update::hold_new_work(host).ok_or_else(|| refusal(Refusal::Busy))?;
            supervisor
                .detach(&owner, &link_id, &programs(host), hold)
                .await
                .map_err(refusal)
        }
    }
}

/// Host start: the record path, then (once this machine's Pen links know their members, at most two minutes) the
/// supervised link is picked up again.
pub(crate) fn start(host: &Host) {
    let supervisor = host.fleet_updater().child_link().clone();
    supervisor.set_record_path(
        host.inner
            .opts
            .data_dir
            .join(goat2_host_service::service::opencodex_child_link::RECORD_FILE),
    );
    let weak = Arc::downgrade(&host.inner);
    tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
        loop {
            let Some(inner) = weak.upgrade() else { return };
            let host = Host { inner };
            let ready = host
                .inner
                .mesh
                .pen_links()
                .is_some_and(|links| !links.bound_members().is_empty());
            if ready || tokio::time::Instant::now() >= deadline {
                supervisor
                    .restore(&programs(&host), owner_check(&host))
                    .await;
                return;
            }
            drop(host);
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
}
/// [serve] as a peer RPC result.
pub async fn surface(
    host: &Host,
    node_id: &str,
    proven_noise: Option<&str>,
    access: Option<&Arc<PeerAccess>>,
    request: OpenCodexChildLinkRequest,
) -> crate::api::SurfaceResult {
    match serve(host, node_id, proven_noise, access, request).await {
        Ok(status) => match serde_json::to_value(&status) {
            Ok(value) => crate::api::SurfaceResult::ok(value),
            Err(_) => crate::api::SurfaceResult::err(
                ErrorCode::Internal,
                "internal",
                "could not encode the status",
                false,
            ),
        },
        Err((code, reason, message, retryable)) => {
            crate::api::SurfaceResult::err(code, reason, message, retryable)
        }
    }
}

#[cfg(test)]
#[path = "opencodex_child_link_tests.rs"]
mod tests;
