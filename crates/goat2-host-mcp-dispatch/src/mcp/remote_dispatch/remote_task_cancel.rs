//! Remote `task.cancel` (`host` names another machine): the caller's cancel of a thread it
//! launched there, sent as [PeerRpcBody::CancelThread] to a peer with
//! [goat2_host_peer::peer::MESH_CAP_REMOTE_CANCEL]. The owning machine checks that the caller
//! launched the thread (`handle_remote_cancel`) and cancels it as a local `task.cancel` does
//! (typed stop, start withdrawn, queue held, and the threads it started there).

use super::*;

/// What one remote `task.cancel` did, for the caller's clientRequestId key.
#[derive(Debug)]
pub enum RemoteCancelOutcome {
    /// The owning machine answered: the cancel result, or its refusal (nothing ran there).
    Answered(SurfaceResult),
    /// Refused on this machine before anything was sent (caller no longer live, peer offline or
    /// too old, brain fence).
    NotSent(SurfaceResult),
    /// Sent, but the answer was lost: the cancel may have run there.
    Unknown(SurfaceResult),
}

/// Cancels `task_id`, a thread `caller` launched on `peer_host`. The caller's run is checked live
/// before the network (no fence held across it, as `thread.stop` with `host`), and its brain stamp
/// is taken after the handshake, right before the send.
pub async fn task_cancel_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    task_id: ThreadId,
    reason: Option<String>,
) -> RemoteCancelOutcome {
    let body = PeerRpcBody::CancelThread {
        caller_thread_id: caller.thread_id.clone(),
        thread_id: Some(task_id.clone()),
        correlation_id: None,
        reason: reason.clone(),
        stopped_by: None,
    };
    // An older peer without remote cancel is refused unsent (its stop is not a cancel).
    match dispatch_stamped_peer_rpc(
        host,
        caller,
        peer_host,
        |c| c.supports_remote_cancel,
        |name| format!("Update GOAT 2 on {name} to cancel its threads from another machine"),
        PeerRpcMode::WriteUnmoded,
        |_| async move { Ok((body, None)) },
    )
    .await
    {
        StampedPeerRpcOutcome::NotSent(e) => RemoteCancelOutcome::NotSent(e),
        StampedPeerRpcOutcome::Sent(Ok((resp, _, peer_name))) if resp.ok => {
            let mut value = resp.value.unwrap_or_else(|| json!({}));
            if let Some(obj) = value.as_object_mut() {
                obj.insert("taskId".to_owned(), json!(task_id));
                obj.insert("reason".to_owned(), json!(reason));
                obj.insert("host".to_owned(), json!(peer_name));
            }
            RemoteCancelOutcome::Answered(SurfaceResult::ok(value))
        }
        StampedPeerRpcOutcome::Sent(Ok((resp, _, _))) => {
            RemoteCancelOutcome::Answered(resp.into_surface())
        }
        StampedPeerRpcOutcome::Sent(Err(SurfaceResult::Error { error })) => {
            RemoteCancelOutcome::Unknown(unknown_outcome_err(
                "unknown_outcome",
                format!(
                    "The cancel may have reached {peer_host} ({}); read the task with goat_thread_status and host before cancelling again",
                    error.message
                ),
            ))
        }
        StampedPeerRpcOutcome::Sent(Err(other)) => RemoteCancelOutcome::Unknown(other),
    }
}
