//! Remote Phone Use over Pen 2 (`screen.phone({ host })`, S6 / 6C-3): this host's route to other
//! machines' phones. The owner's answer is `goat2_host_ports::remote_phone`.

use super::*;
use crate::screen::phone_port::{PhoneError, RemotePhoneTransport, RemotePhoneTransportError};
use goat2_contracts::remote_phone::{
    REMOTE_PHONE_CAPABILITY, RemotePhoneOutcome, RemotePhoneRequest,
};

/// Weak: the host owns the screen supervisor that owns this transport.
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
        resolve_target_host(&Host { inner }, Some(target)).map_err(|_| refused())
    }

    async fn call(
        &self,
        peer: &str,
        caller: &ThreadId,
        request: RemotePhoneRequest,
        deadline: tokio::time::Instant,
    ) -> Result<RemotePhoneOutcome, RemotePhoneTransportError> {
        let unsent = |code| RemotePhoneTransportError { sent: false, code };
        let sent = |code| RemotePhoneTransportError { sent: true, code };
        let host = Host {
            inner: self.0.upgrade().ok_or(unsent("peer_unreachable"))?,
        };
        // This machine's computer use emergency stop halts its agents' input everywhere.
        let input = request.method.need() == Some(goat2_contracts::LiveAccessMode::Control);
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
        let (resp, _, _) = send_peer_rpc(client, body)
            .await
            .map_err(|_| sent("peer_unreachable"))?;
        if !resp.ok {
            // Only refusals before the owner's handler runs are "nothing sent"; any other error frame
            // (an answer too large to send, say) may follow a call that already ran.
            let reason = resp.error.as_ref().map(|e| e.reason.as_str());
            return Err(match reason {
                Some(
                    "not_allowed"
                    | "too_many_requests"
                    | "bad_frame"
                    | "invalid_request"
                    | "brain_fence_mismatch"
                    | "brain_unverified"
                    | "brain_fenced",
                ) => unsent("remote_phone_refused"),
                _ => sent("remote_phone_failed"),
            });
        }
        serde_json::from_value(resp.value.unwrap_or_default())
            .map_err(|_| sent("remote_phone_failed"))
    }
}
