//! Asking the sending machine to confirm its own brain fence (`brain_fence_confirm`, #6312): a
//! receiver outside the sender's Pool record has no copy of the lease to check it against. The
//! answering side is `bot::pool_brain::confirm_own_fence`.

use super::*;
use goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE_CONFIRM;
use goat2_host_peer::rpc::{BrainFenceConfirmation, PeerBrainFence};

use crate::bot::pool_brain::PeerFenceRefusal;

/// Asks `fence.machine` (its device id: the machine the fence names) for a fresh quorum check of
/// `fence`, within `wait` from dial to answer. Any failure to get a verdict is a refusal: nothing
/// runs unconfirmed.
pub async fn brain_fence_confirm_rpc(
    host: &Host,
    fence: &PeerBrainFence,
    wait: Duration,
) -> Result<BrainFenceConfirmation, PeerFenceRefusal> {
    let one_line = goat2_host_service::service::opencodex_child_sync::one_line;
    let machine = fence.machine.as_str();
    let unverified = |why: String| PeerFenceRefusal::Unverified(why);
    let ask = async {
        let mut client =
            match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), machine).await {
                Ok(client) => client,
                Err(SurfaceResult::Error { error }) => {
                    return Err(unverified(format!(
                        "{machine} could not be asked: {}",
                        one_line(&error.message)
                    )));
                }
                Err(_) => return Err(unverified(format!("{machine} did not answer"))),
            };
        if client.peer_device_id != machine {
            return Err(unverified(format!("{machine}'s identity changed")));
        }
        if !client.supports(MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE_CONFIRM) {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return Err(unverified(format!(
                "{} cannot confirm its brain fence to a machine outside its Pool; update GOAT 2 there",
                client.peer_name
            )));
        }
        client.deadline = client.deadline.max(tokio::time::Instant::now() + wait);
        let body = PeerRpcBody::BrainFenceConfirm {
            fence: fence.clone(),
        };
        match send_peer_rpc(client, body).await {
            Ok((response, _, _)) if response.ok => response
                .value
                .and_then(|v| serde_json::from_value::<BrainFenceConfirmation>(v).ok())
                .ok_or_else(|| unverified(format!("{machine} answered something unreadable"))),
            Ok((response, _, _)) => Err(match response.error {
                Some(error) if error.reason == "brain_fence_mismatch" => {
                    PeerFenceRefusal::Mismatch {
                        claimed: fence.machine.clone(),
                    }
                }
                Some(error) => unverified(format!(
                    "{machine} did not confirm: {}",
                    one_line(&error.message)
                )),
                None => unverified(format!("{machine} refused without a reason")),
            }),
            Err(SurfaceResult::Error { error }) => Err(unverified(one_line(&error.message))),
            Err(_) => Err(unverified(format!("{machine}'s answer was lost"))),
        }
    };
    tokio::time::timeout(wait, ask)
        .await
        .unwrap_or_else(|_| Err(unverified(format!("{machine} did not answer in time"))))
}
