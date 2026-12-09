//! The owning side of Remote Phone Use over Pen 2 (`screen.phone({ host })`, S6 / 6C-3): a full
//! peer's agent runs one phone call here under this host's own policy. The rules live in
//! goat2-host-screen (`phone_remote.rs`); this file adds peer trust and this host's devices.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::ThreadId;
use goat2_contracts::remote_phone::{
    RemoteDeviceClass, RemotePhoneEffect, RemotePhoneOutcome, RemotePhoneRequest,
};
use goat2_host_api::ErrorCode;
use goat2_host_kit::live_access::LiveAccessFence;
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::peer::{Peer, PeerCapability};
use goat2_host_peer::rpc::PeerRpcResponse;

use crate::device::DeviceService;
use crate::screen::phone_port::{
    PhoneEngine, RemotePhoneCaller, RemotePhoneOwner, serve_remote_phone_call,
};

/// This host's phones as a remote call sees them: its device service, and whether its Phone Use
/// skill is turned off in its Settings (read when the call arrives).
pub struct DeviceRemotePhoneOwner {
    pub devices: Arc<DeviceService>,
    pub phone_use_disabled: bool,
}

#[async_trait]
impl RemotePhoneOwner for DeviceRemotePhoneOwner {
    async fn device_class(&self, device_id: &str) -> RemoteDeviceClass {
        self.devices.remote_phone_class(device_id).await
    }

    async fn default_virtual_device(&self) -> Option<String> {
        self.devices.remote_default_virtual_device().await
    }

    fn phone_use_disabled(&self) -> bool {
        self.phone_use_disabled
    }
}

/// One `PeerRpcBody::PhoneCall` as it arrived.
pub struct PeerPhoneCall {
    pub req_id: String,
    pub caller_thread_id: ThreadId,
    pub request: RemotePhoneRequest,
}

/// Answers a peer's phone call: a full peer (remote dispatch **and** thread control; workers,
/// voters and phones never), then this host's live access, devices and engine decide.
pub async fn answer_peer_phone_call(
    engine: Option<&Arc<dyn PhoneEngine>>,
    owner: &dyn RemotePhoneOwner,
    fence: Option<&LiveAccessFence>,
    access: Option<&PeerAccess>,
    peer: &Peer,
    call: PeerPhoneCall,
) -> PeerRpcResponse {
    let trusted = access.is_some_and(|a| {
        a.peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
            && a.peer_may(&peer.node_id, PeerCapability::ControlThreads)
    });
    if !trusted {
        return PeerRpcResponse::err(
            call.req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to use phones on this machine",
            false,
        );
    }
    let outcome = match engine {
        None => RemotePhoneOutcome::Refused {
            code: "phone_unavailable".into(),
            message: "This machine has no phone automation engine.".into(),
            next_step: None,
            effect: RemotePhoneEffect::NotSent,
            raw_code: None,
            detail: None,
            recovery_action: None,
            retry_after_ms: None,
        },
        Some(engine) => {
            let caller = RemotePhoneCaller {
                node_id: peer.node_id.clone(),
                thread_id: call.caller_thread_id,
            };
            tracing::info!(target: "goat2_host_ports::remote_phone", peer = %peer.name, method = ?call.request.method, "remote phone call");
            serve_remote_phone_call(engine.as_ref(), owner, fence, &caller, call.request).await
        }
    };
    PeerRpcResponse::ok(
        call.req_id,
        serde_json::to_value(outcome).unwrap_or_default(),
    )
}
