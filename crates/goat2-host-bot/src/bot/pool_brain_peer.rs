//! The receiving side of the Pool main bot's fenced dispatch (#6312): which machine a Pen-proved
//! sender is, how a receiver confirms its brain fence, and how the sender answers a receiver that
//! is outside its Pool record.
//!
//! A receiver whose control record lists the sender (a voter or learner of the Pool's record)
//! checks the fence against that record, as before. A receiver outside it (a machine of a larger
//! fleet with its own record, or none) has no copy of the lease, so it asks the sending machine
//! (`brain_fence_confirm`, capability `remote_dispatch.brain_fence_confirm/1`) to check its own
//! fence with the Pool's quorum, and counts the answer from before it asked.
use super::*;
use goat2_host_core::mcp::remote_dispatch::{open_and_handshake_peer_rpc, rpc_round_trip};
use goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE_CONFIRM;
use goat2_host_peer::rpc::{BrainFenceConfirmation, PeerRpcBody};
use goat2_host_ports::brain_deadline::BrainDeadline;

/// How long a receiver outside the sender's Pool record waits for the sender's confirmation.
const CONFIRM_WAIT: Duration = Duration::from_secs(10);

/// Verify the Pen-proved sender's live lease before applying a fenced RPC. `peer` is the
/// sender's Pen node id. Its permit deadline bounds every write, including after waits and across
/// tasks.
pub async fn verify_peer_fence(
    host: &Host,
    peer: &str,
    fence: Option<&PeerBrainFence>,
) -> Result<Option<BrainDeadline>, PeerFenceRefusal> {
    let Some(fence) = fence else {
        return Ok(None);
    };
    let machine = sender_machine(host, peer);
    let verdict = if fence.machine != machine {
        Err(PeerFenceRefusal::Mismatch {
            claimed: fence.machine.clone(),
        })
    } else {
        let (pool_on, record) = record_of(host);
        let lists_sender = |node: &NodeBrain| {
            let view = node.0.metrics_view();
            view.voters
                .iter()
                .chain(&view.learners)
                .any(|m| *m == machine)
        };
        if pool_on && !record.as_ref().is_some_and(lists_sender) {
            confirm_with_sender(host, fence).await
        } else {
            verify_in_record(host, record.as_ref(), pool_on, &machine, fence).await
        }
    };
    match &verdict {
        Ok(_) => {
            tracing::debug!(target: "goat2_host_core::bot::pool_brain", %peer, fence = fence.fence, "pool brain: peer dispatch fence confirmed")
        }
        Err(refusal) => {
            tracing::info!(target: "goat2_host_core::bot::pool_brain", %peer, bot = %fence.bot_id, fence = fence.fence, %refusal, "pool brain: peer dispatch refused")
        }
    }
    verdict.map(|p| {
        Some(BrainDeadline {
            until: p.until,
            until_wall_ms: p.until_wall_ms,
        })
    })
}

/// The machine (device) id the Pen node `node` has in the Pool record, which its brain fence
/// names: the device bound to it when that binding holds both ways (an authorized bound member
/// whose device resolves back to this very node, as `fleet_hub` requires). Otherwise the Pen node
/// id unchanged, which a fence naming a device never matches.
fn sender_machine(host: &Host, node: &str) -> String {
    use crate::api::WsHost as _;
    host.peer_dialer()
        .filter(|dialer| dialer.is_bound_peer(node))
        .and_then(|dialer| {
            let (device, _) = dialer.bound_peer_identity(node)?;
            (!device.trim().is_empty()
                && device.trim() == device
                && dialer.resolve_ui_device(&device).as_deref() == Some(node))
            .then_some(device)
        })
        .unwrap_or_else(|| node.to_owned())
}

/// Whether the Pool is on here, and this machine's running control record.
fn record_of(host: &Host) -> (bool, Option<NodeBrain>) {
    let pool_on = host.bot_services().pool_on.load(Ordering::Relaxed);
    let cp = host.control_plane();
    let record = pool_on
        .then(|| cp.is_active().then(|| cp.node()).flatten())
        .flatten()
        .map(NodeBrain);
    (pool_on, record)
}

/// Check `fence` against this machine's own record, which holds the lease of `machine`.
async fn verify_in_record(
    host: &Host,
    record: Option<&NodeBrain>,
    pool_on: bool,
    machine: &str,
    fence: &PeerBrainFence,
) -> Result<BrainPermit, PeerFenceRefusal> {
    let authority = || auto::accepts_peer(host, &record?.0, fence);
    let stamp = if automatic(host) {
        Some(authority().ok_or(PeerFenceRefusal::Fenced { holder: None })?)
    } else {
        None
    };
    let verdict = verify_fence_with(record, pool_on, machine, fence).await;
    if stamp.is_some() && authority() != stamp {
        return Err(PeerFenceRefusal::Fenced { holder: None });
    }
    verdict
}

/// A receiver outside the sender's record: the sender confirms its own fence with its record's
/// quorum. The permit counts from before the question was sent and never exceeds one lease, so
/// it ends no later than the sender's own permit would (the rule of [permit_of]).
async fn confirm_with_sender(
    host: &Host,
    fence: &PeerBrainFence,
) -> Result<BrainPermit, PeerFenceRefusal> {
    let (sent, sent_wall_ms) = (Instant::now(), now_ms());
    let remaining_ms = match ask_sender(host, fence).await? {
        BrainFenceConfirmation::Live { remaining_ms } => remaining_ms,
        BrainFenceConfirmation::Fenced { holder } => {
            return Err(PeerFenceRefusal::Fenced {
                holder: holder.filter(|h| *h != fence.machine),
            });
        }
    };
    let left = remaining_ms.min(AUTO_BRAIN_TTL_MS.max(BRAIN_TTL_MS));
    let permit = BrainPermit {
        until: sent + Duration::from_millis(left),
        until_wall_ms: sent_wall_ms.saturating_add(left),
        fence: fence.fence,
    };
    if !permit.valid_at(Instant::now(), now_ms()) {
        return Err(PeerFenceRefusal::Unverified(
            "the sending machine's confirmation arrived after its time ran out".into(),
        ));
    }
    Ok(permit)
}

/// Asks `fence.machine` (by its device id) for a fresh quorum check of `fence`, within
/// [CONFIRM_WAIT] from dial to answer. Anything but a verdict is a refusal.
async fn ask_sender(
    host: &Host,
    fence: &PeerBrainFence,
) -> Result<BrainFenceConfirmation, PeerFenceRefusal> {
    let machine = fence.machine.as_str();
    let unverified = |why: String| PeerFenceRefusal::Unverified(why);
    let ask = async {
        let mut client = open_and_handshake_peer_rpc(&host.remote_dispatch(), machine)
            .await
            .map_err(|e| {
                unverified(format!(
                    "{machine} could not be asked: {}",
                    surface_message(&e)
                ))
            })?;
        if client.peer_device_id != machine {
            return Err(unverified(format!("{machine}'s identity changed")));
        }
        if !client
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE_CONFIRM)
        {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return Err(unverified(format!(
                "{} cannot confirm its brain fence to a machine outside its Pool; update GOAT 2 there",
                client.peer_name
            )));
        }
        let deadline = client
            .deadline
            .max(tokio::time::Instant::now() + CONFIRM_WAIT);
        let body = PeerRpcBody::BrainFenceConfirm {
            fence: fence.clone(),
        };
        let response = rpc_round_trip(&mut client, body, deadline).await;
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        let response = response.map_err(|e| {
            unverified(format!(
                "{machine}'s answer was lost: {}",
                surface_message(&e)
            ))
        })?;
        if response.ok {
            return response
                .value
                .and_then(|v| serde_json::from_value(v).ok())
                .ok_or_else(|| unverified(format!("{machine} answered something unreadable")));
        }
        Err(match response.error {
            Some(error) if error.reason == "brain_fence_mismatch" => PeerFenceRefusal::Mismatch {
                claimed: fence.machine.clone(),
            },
            Some(error) => unverified(format!(
                "{machine} did not confirm: {}",
                one_line(&error.message)
            )),
            None => unverified(format!("{machine} refused without a reason")),
        })
    };
    tokio::time::timeout(CONFIRM_WAIT, ask)
        .await
        .unwrap_or_else(|_| Err(unverified(format!("{machine} did not answer in time"))))
}

fn surface_message(result: &crate::api::SurfaceResult) -> String {
    match result {
        crate::api::SurfaceResult::Error { error } => one_line(&error.message),
        _ => "no answer".to_owned(),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Hook (`/mesh/rpc` `brain_fence_confirm`): a machine outside this machine's Pool record received
/// a write under `fence` and asks whether it still holds. Only this machine's own fence is
/// answered, after the check a receiver in the record makes (a fresh quorum check with
/// [BRAIN_CHECK_MARGIN_MS] to spare, and the automatic Hub's authority). `remainingMs` is what that
/// permit has left when the answer is sent.
pub async fn confirm_own_fence(
    host: &Host,
    fence: &PeerBrainFence,
) -> Result<serde_json::Value, PeerFenceRefusal> {
    use crate::api::WsHost as _;
    if host.this_machine().map(|m| m.node_id).as_deref() != Some(fence.machine.as_str()) {
        return Err(PeerFenceRefusal::Mismatch {
            claimed: fence.machine.clone(),
        });
    }
    let (pool_on, record) = record_of(host);
    let answer = match verify_in_record(host, record.as_ref(), pool_on, &fence.machine, fence).await
    {
        Ok(permit) => {
            let left_mono = permit.until.saturating_duration_since(Instant::now());
            let remaining_ms = u64::try_from(left_mono.as_millis())
                .unwrap_or(u64::MAX)
                .min(permit.until_wall_ms.saturating_sub(now_ms()));
            if remaining_ms == 0 {
                return Err(PeerFenceRefusal::Unverified(
                    "the Pool's confirmation arrived after its time ran out".into(),
                ));
            }
            BrainFenceConfirmation::Live { remaining_ms }
        }
        Err(PeerFenceRefusal::Fenced { holder }) => BrainFenceConfirmation::Fenced { holder },
        Err(refusal) => return Err(refusal),
    };
    serde_json::to_value(answer).map_err(|e| PeerFenceRefusal::Unverified(e.to_string()))
}
