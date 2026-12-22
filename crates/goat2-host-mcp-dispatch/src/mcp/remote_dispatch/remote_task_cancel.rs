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
    if let Err(e) = verify_caller_active(host, caller).await {
        return RemoteCancelOutcome::NotSent(e);
    }
    let mut client =
        match open_and_handshake_peer_rpc(host.mesh_state().remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(e) => return RemoteCancelOutcome::NotSent(e),
        };
    if !client.supports_remote_cancel {
        // An older peer would refuse the operation as a bad frame; nothing was sent. Its stop is
        // not a cancel (the queue may start another run), so it is not offered as one.
        return RemoteCancelOutcome::NotSent(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {} to cancel its threads from another machine",
                client.peer_name
            ),
            false,
        ));
    }
    let stamp = match caller_brain_stamp(host, caller) {
        Ok(stamp) => stamp,
        Err(e) => return RemoteCancelOutcome::NotSent(e),
    };
    if let Err(e) = client.stamp(stamp).await {
        return RemoteCancelOutcome::NotSent(e);
    }
    let body = PeerRpcBody::CancelThread {
        caller_thread_id: caller.thread_id.clone(),
        thread_id: Some(task_id.clone()),
        correlation_id: None,
        reason: reason.clone(),
        stopped_by: None,
    };
    match send_peer_rpc(client, body).await {
        Ok((resp, _, peer_name)) if resp.ok => {
            let mut value = resp.value.unwrap_or_else(|| json!({}));
            if let Some(obj) = value.as_object_mut() {
                obj.insert("taskId".to_owned(), json!(task_id));
                obj.insert("reason".to_owned(), json!(reason));
                obj.insert("host".to_owned(), json!(peer_name));
            }
            RemoteCancelOutcome::Answered(SurfaceResult::ok(value))
        }
        Ok((resp, _, _)) => RemoteCancelOutcome::Answered(resp.into_surface()),
        Err(SurfaceResult::Error { error }) => RemoteCancelOutcome::Unknown(SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "The cancel may have reached {peer_host} ({}); read the task with goat_thread_status and host before cancelling again",
                error.message
            ),
            false,
        )),
        Err(other) => RemoteCancelOutcome::Unknown(other),
    }
}
