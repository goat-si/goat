//! Remote Phone Use over Pen 2 (`screen.phone({ host })`, S6 / 6C-3): this host's route to other
//! machines' phones ([PeerPhoneTransport]) and its answer to theirs ([handle_remote_phone]). The
//! rules live in goat2-host-screen `phone_remote.rs`; this file dials, stamps and answers.

use super::*;
use crate::screen::phone_port::{
    PhoneError, RemotePhoneCaller, RemotePhoneOwner, RemotePhoneTransport,
    RemotePhoneTransportError, serve_remote_phone_call,
};
use goat2_contracts::remote_phone::{
    REMOTE_PHONE_CAPABILITY, RemoteDeviceClass, RemotePhoneOutcome, RemotePhoneRequest,
};

/// The sending side. Weak: the host owns the screen supervisor that owns this transport.
pub(crate) struct PeerPhoneTransport(pub(crate) std::sync::Weak<crate::core::Inner>);

#[async_trait]
impl RemotePhoneTransport for PeerPhoneTransport {
    fn resolve(&self, target: &str) -> Result<Option<String>, PhoneError> {
        let refused = || {
            PhoneError::not_sent(
                "invalid_argument",
                "screen.phone({ host }) needs a machine name or id; nothing was sent.",
            )
        };
        let inner = self.0.upgrade().ok_or_else(refused)?;
        match resolve_target_host(&Host { inner }, Some(target)) {
            Ok(peer) => Ok(peer),
            Err(_) => Err(refused()),
        }
    }

    async fn call(
        &self,
        peer: &str,
        caller: &ThreadId,
        request: RemotePhoneRequest,
        deadline: tokio::time::Instant,
    ) -> Result<RemotePhoneOutcome, RemotePhoneTransportError> {
        let unsent = |code| RemotePhoneTransportError { sent: false, code };
        let host = Host {
            inner: self.0.upgrade().ok_or(unsent("peer_unreachable"))?,
        };
        let input = request.method.need() == Some(goat2_contracts::LiveAccessMode::Control);
        // This machine's computer use emergency stop halts its agents' input everywhere.
        if input
            && host
                .inner
                .screen
                .computer_use_state()
                .borrow()
                .emergency_stopped
        {
            return Err(unsent("computer_use_emergency_stopped"));
        }
        let mut client = open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer)
            .await
            .map_err(|_| unsent("peer_unreachable"))?;
        // An owner without both never receives the op (it would refuse it as a bad frame).
        if !client.supports(REMOTE_PHONE_CAPABILITY)
            || !client.supports(goat2_contracts::LIVE_ACCESS_CAPABILITY)
        {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return Err(unsent("remote_outdated"));
        }
        let stamp = match input.then(|| crate::bot::pool_brain::dispatch_fence(&host, caller)) {
            None | Some(Ok(None)) => BrainStamp::NotGated,
            Some(Ok(Some(fence))) => BrainStamp::Fenced(fence),
            Some(Err(_)) => return Err(unsent("brain_fenced")),
        };
        client
            .stamp(stamp)
            .await
            .map_err(|_| unsent("brain_fenced"))?;
        client.deadline = client.deadline.max(deadline + Duration::from_secs(2));
        let body = PeerRpcBody::PhoneCall {
            caller_thread_id: caller.clone(),
            request,
        };
        // From here the request may have been written: a lost answer is never "nothing sent".
        let sent = |code| RemotePhoneTransportError { sent: true, code };
        let (resp, _, _) = send_peer_rpc(client, body)
            .await
            .map_err(|_| sent("peer_unreachable"))?;
        if !resp.ok {
            // Only the owner's refusals before its handler runs are "nothing sent"; any other error
            // frame (an answer too large to send, say) may follow a call that already ran.
            let reason = resp.error.as_ref().map(|e| e.reason.as_str());
            let before_run = matches!(
                reason,
                Some(
                    "not_allowed"
                        | "bad_frame"
                        | "invalid_request"
                        | "brain_fence_mismatch"
                        | "brain_unverified"
                        | "brain_fenced"
                )
            );
            return Err(if before_run {
                unsent("remote_phone_refused")
            } else {
                sent("remote_phone_failed")
            });
        }
        serde_json::from_value(resp.value.unwrap_or_default())
            .map_err(|_| sent("remote_phone_failed"))
    }
}

/// The owning side's view of its own phones and switches.
struct HostRemotePhoneOwner<'a>(&'a Host);

#[async_trait]
impl RemotePhoneOwner for HostRemotePhoneOwner<'_> {
    async fn device_class(&self, device_id: &str) -> RemoteDeviceClass {
        self.0
            .inner
            .screen
            .devices()
            .remote_phone_class(device_id)
            .await
    }

    async fn default_virtual_device(&self) -> Option<String> {
        self.0
            .inner
            .screen
            .devices()
            .remote_default_virtual_device()
            .await
    }

    fn phone_use_disabled(&self) -> bool {
        let settings = self.0.inner.settings.get();
        settings
            .disabled_built_in_skills
            .iter()
            .any(|s| s == "phone-use")
    }
}

/// `PeerRpcBody::PhoneCall`: a full peer's agent (remote dispatch and thread control; workers,
/// voters and phones never) runs one phone call here under this host's own policy.
pub(super) async fn handle_remote_phone(
    host: &Host,
    peer: &Peer,
    access: Option<&Arc<PeerAccess>>,
    req_id: String,
    caller_thread_id: ThreadId,
    request: RemotePhoneRequest,
) -> PeerRpcResponse {
    let trusted = access.is_some_and(|a| {
        a.peer_may(&peer.node_id, PeerCapability::RemoteDispatch)
            && a.peer_may(&peer.node_id, PeerCapability::ControlThreads)
    });
    if !trusted {
        return PeerRpcResponse::err(
            req_id,
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Peer is not permitted to use phones on this machine",
            false,
        );
    }
    let outcome = match host.inner.opts.phone_engine.as_ref() {
        None => RemotePhoneOutcome::Refused {
            code: "phone_unavailable".into(),
            message: "This machine has no phone automation engine.".into(),
            next_step: None,
            effect: goat2_contracts::remote_phone::RemotePhoneEffect::NotSent,
            raw_code: None,
            detail: None,
            recovery_action: None,
        },
        Some(engine) => {
            let caller = RemotePhoneCaller {
                node_id: peer.node_id.clone(),
                thread_id: caller_thread_id,
            };
            tracing::info!(target: "goat2_host_core::mcp::remote_dispatch", peer = %peer.name, method = ?request.method, "remote phone call");
            let fence = crate::api::WsHost::live_access(host);
            let owner = HostRemotePhoneOwner(host);
            serve_remote_phone_call(engine.as_ref(), &owner, fence.as_ref(), &caller, request).await
        }
    };
    PeerRpcResponse::ok(req_id, serde_json::to_value(outcome).unwrap_or_default())
}
