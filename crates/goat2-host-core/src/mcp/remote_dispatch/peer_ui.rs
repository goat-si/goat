//! OpenCodex and fleet RPCs to other machines, and the peer workspace binding checks.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;

pub(super) use goat2_host_ports::mcp::remote_dispatch::thread_frames::selects_plan;

/// The Home asks one Child (by its Pen device id) for a fenced sync bound to `link_id` (P1-03.1). Anything after the
/// request went out, including an answer this build cannot read, is an unknown outcome: the sync may have run.
pub(crate) async fn opencodex_child_sync_rpc(
    host: &Host,
    device_id: &str,
    link_id: &str,
    deadline: Duration,
) -> goat2_host_service::service::opencodex_child_sync::ChildSyncAnswer {
    use goat2_contracts::OpenCodexSyncUnknownCauseKnown;
    use goat2_host_service::service::opencodex_child_sync::{
        ChildSyncAnswer, RPC_MARGIN, one_line,
    };
    let mut client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
            Ok(client) => client,
            Err(SurfaceResult::Error { error }) => {
                return ChildSyncAnswer::Unreachable(one_line(&error.message));
            }
            Err(_) => return ChildSyncAnswer::Unreachable("no answer to the handshake".to_owned()),
        };
    if client.peer_device_id != device_id {
        return ChildSyncAnswer::Unreachable("the machine's identity changed".to_owned());
    }
    if !client.supports_opencodex_child_sync {
        return ChildSyncAnswer::TooOld;
    }
    client.deadline = tokio::time::Instant::now() + deadline + RPC_MARGIN;
    let lost = || ChildSyncAnswer::Lost(OpenCodexSyncUnknownCauseKnown::StreamLost.into());
    let response = match send_peer_rpc(
        client,
        PeerRpcBody::OpencodexChildSync {
            link_id: link_id.to_owned(),
        },
    )
    .await
    {
        Ok((response, _, _)) => response,
        Err(SurfaceResult::Error { error }) if error.code == ErrorCode::Timeout => {
            return ChildSyncAnswer::Lost(OpenCodexSyncUnknownCauseKnown::TimedOut.into());
        }
        Err(_) => return lost(),
    };
    if !response.ok {
        // Refused before anything ran (no access, a malformed request): nothing changed there.
        let message = response
            .error
            .map_or_else(|| "refused".to_owned(), |e| e.message);
        return ChildSyncAnswer::Answered(goat2_contracts::OpenCodexChildSyncOutcome::Failed {
            error: one_line(&format!("the machine refused: {message}")),
        });
    }
    match response
        .value
        .map(serde_json::from_value::<goat2_contracts::OpenCodexChildSyncOutcome>)
    {
        Some(Ok(outcome)) => ChildSyncAnswer::Answered(outcome),
        _ => lost(),
    }
}

/// Asks one Pen member (by its device id) for its own update report (#4264), within `wait` from dial to answer.
pub(crate) async fn fleet_update_report_rpc(
    host: &Host,
    device_id: &str,
    include_runtimes: bool,
    wait: Duration,
    relayed: bool,
    hub: Option<bool>,
) -> goat2_host_service::service::fleet_member::MemberReport {
    use goat2_host_service::service::fleet_member::MemberReport;
    let one_line = goat2_host_service::service::opencodex_child_sync::one_line;
    let ask = async {
        let mut client =
            match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
                Ok(client) => client,
                Err(SurfaceResult::Error { error }) => {
                    return MemberReport::Unreachable(one_line(&error.message));
                }
                Err(_) => {
                    return MemberReport::Unreachable("no answer to the handshake".to_owned());
                }
            };
        if client.peer_device_id != device_id {
            return MemberReport::Unreachable("the machine's identity changed".to_owned());
        }
        if !client.supports_fleet_update_report
            || (hub.is_some() && !client.supports_fleet_update_hub)
        {
            return MemberReport::TooOld;
        }
        // A member that also applies its own updates over Pen keeps its rows as it marks them.
        let applies_itself = hub.is_none() && client.supports_fleet_update_apply;
        client.deadline = client.deadline.max(tokio::time::Instant::now() + wait);
        let body = PeerRpcBody::FleetUpdateReport {
            include_runtimes,
            fleet: hub.is_some(),
            force: hub.unwrap_or(false),
        };
        match send_peer_rpc(client, body).await {
            Ok((response, _, _)) => {
                MemberReport::from_response(response.fleet_answer(), applies_itself)
            }
            Err(SurfaceResult::Error { error }) if error.code == ErrorCode::Timeout => {
                MemberReport::NoAnswer { relayed }
            }
            Err(SurfaceResult::Error { error }) => {
                MemberReport::Unreachable(one_line(&error.message))
            }
            Err(_) => MemberReport::Unreachable("the answer was lost".to_owned()),
        }
    };
    tokio::time::timeout(wait, ask)
        .await
        .unwrap_or(MemberReport::NoAnswer { relayed })
}

/// What a member answered when this hub asked it to set its own drain state (#4438).
#[derive(Debug)]
pub enum MachineDrainAnswer {
    /// The member ran the transition on itself: its result, or its own refusal (`not_draining`, ...).
    Answered(Box<SurfaceResult>),
    /// The member runs a GOAT 2 without [goat2_host_peer::peer::MESH_CAP_MACHINE_DRAIN]; nothing was sent.
    Outdated,
    /// The member was not reached (dial, handshake or identity); nothing was sent.
    Unreachable(String),
    /// The request left but no answer came back: the member may or may not have applied it.
    Unknown(String),
}

/// Asks one Pen member (by its device id) to apply `action` to its own drain registry (#4438). It first reads the
/// member's drain fence, then sends the change naming that fence on the same stream: the member refuses it
/// (`drain_changed`) if anything changed in between, so a request that arrives late never undoes a later one.
pub async fn machine_drain_rpc(
    host: &Host,
    device_id: &str,
    action: goat2_host_peer::rpc::MachineDrainAction,
) -> MachineDrainAnswer {
    let mut client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
            Ok(client) => client,
            Err(SurfaceResult::Error { error }) if error.reason == "remote_outdated" => {
                return MachineDrainAnswer::Outdated;
            }
            Err(SurfaceResult::Error { error }) => {
                return MachineDrainAnswer::Unreachable(error.message);
            }
            Err(_) => {
                return MachineDrainAnswer::Unreachable("no answer to the handshake".to_owned());
            }
        };
    if client.peer_device_id != device_id {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Unreachable("the machine's identity changed".to_owned());
    }
    if !client.supports_machine_drain {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Outdated;
    }
    let deadline = client.deadline;
    let read = rpc_round_trip(
        &mut client,
        PeerRpcBody::MachineDrain {
            action: goat2_host_peer::rpc::MachineDrainAction::Read,
            if_fence: None,
        },
        deadline,
    )
    .await;
    let fence = match read {
        Ok(response) => match response.into_surface() {
            SurfaceResult::Ok { value, .. } => value
                .get("fence")
                .and_then(Value::as_str)
                .map(str::to_owned),
            refusal => {
                let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None))
                    .await;
                return MachineDrainAnswer::Answered(Box::new(refusal));
            }
        },
        // Nothing changed yet: the read failed before any change left.
        Err(SurfaceResult::Error { error }) => {
            return MachineDrainAnswer::Unreachable(error.message);
        }
        Err(_) => return MachineDrainAnswer::Unreachable("no answer to the read".to_owned()),
    };
    let Some(fence) = fence else {
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Unreachable(
            "the machine answered without a drain fence".to_owned(),
        );
    };
    let body = PeerRpcBody::MachineDrain {
        action,
        if_fence: Some(fence),
    };
    match send_peer_rpc(client, body).await {
        Ok((response, _, _)) => MachineDrainAnswer::Answered(Box::new(response.into_surface())),
        Err(SurfaceResult::Error { error }) => MachineDrainAnswer::Unknown(error.message),
        Err(_) => MachineDrainAnswer::Unknown("the answer was lost".to_owned()),
    }
}

/// Which fleet capability a [fleet_peer_call] needs the member to advertise (#4437).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FleetPeerCap {
    Decommission,
    Forget,
}

/// Sends one decommission-family request (#4437: [PeerRpcBody::MachineDecommission] or [PeerRpcBody::MachineForget])
/// to the Pen member `device_id`, which must advertise `cap`. A member without it gets nothing
/// ([MachineDrainAnswer::Outdated]); a request that left without an answer is [MachineDrainAnswer::Unknown].
pub async fn fleet_peer_call(
    host: &Host,
    device_id: &str,
    cap: FleetPeerCap,
    body: PeerRpcBody,
) -> MachineDrainAnswer {
    let client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
            Ok(client) => client,
            Err(SurfaceResult::Error { error }) if error.reason == "remote_outdated" => {
                return MachineDrainAnswer::Outdated;
            }
            Err(SurfaceResult::Error { error }) => {
                return MachineDrainAnswer::Unreachable(error.message);
            }
            Err(_) => {
                return MachineDrainAnswer::Unreachable("no answer to the handshake".to_owned());
            }
        };
    if client.peer_device_id != device_id {
        let mut client = client;
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Unreachable("the machine's identity changed".to_owned());
    }
    let supported = match cap {
        FleetPeerCap::Decommission => client.supports_machine_decommission,
        FleetPeerCap::Forget => client.supports_machine_forget,
    };
    if !supported {
        let mut client = client;
        let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        return MachineDrainAnswer::Outdated;
    }
    match send_peer_rpc(client, body).await {
        Ok((response, _, _)) => MachineDrainAnswer::Answered(Box::new(response.into_surface())),
        Err(SurfaceResult::Error { error }) => MachineDrainAnswer::Unknown(error.message),
        Err(_) => MachineDrainAnswer::Unknown("the answer was lost".to_owned()),
    }
}

/// Asks one Pen member (by its device id) to apply its own rows `server_ids` and `runtime_ids` (keyed `local:...`),
/// waiting at most `wait` from dial to answer. Anything after the request went out without an answer, including an
/// answer this build cannot read, is an unknown outcome: the updates may have run there.
pub(crate) async fn fleet_update_apply_rpc(
    host: &Host,
    device_id: &str,
    server_ids: Vec<String>,
    runtime_ids: Vec<String>,
    wait: Duration,
    force: bool,
    hub: bool,
) -> goat2_host_service::service::fleet_member::MemberApply {
    use goat2_host_service::service::fleet_member::MemberApply;
    let one_line = goat2_host_service::service::opencodex_child_sync::one_line;
    let deadline = tokio::time::Instant::now() + wait;
    let dial = tokio::time::timeout_at(
        deadline,
        open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id),
    );
    let mut client = match dial.await {
        Ok(Ok(client)) => client,
        Ok(Err(SurfaceResult::Error { error })) => {
            return MemberApply::NotRun(one_line(&error.message));
        }
        Ok(Err(_)) => return MemberApply::NotRun("no answer to the handshake".to_owned()),
        Err(_) => return MemberApply::NotRun("it did not answer the handshake in time".to_owned()),
    };
    if client.peer_device_id != device_id {
        return MemberApply::NotRun("the machine's identity changed".to_owned());
    }
    if hub && !client.supports_fleet_update_hub {
        return MemberApply::NotRun("its Hub runs an older GOAT 2 that cannot update the fleet for other machines; update GOAT 2 on the Hub".into());
    }
    if !client.supports_fleet_update_apply {
        return MemberApply::NotRun(
            "it runs an older GOAT 2 that cannot apply its updates over Pen; update GOAT 2 on that machine itself"
                .to_owned(),
        );
    }
    client.deadline = deadline;
    // #4750: only a member that holds its own threads may get an unforced apply; `force` goes only to one that
    // reads it (an older one rejects unknown fields, and runs every apply as forced anyway).
    if !force && !client.supports_fleet_update_idle_gate {
        return MemberApply::Waiting(
            "runs an older GOAT 2 that cannot wait for its threads during an update; use Force update now, or update GOAT 2 on that machine".to_owned(),
        );
    }
    let body = PeerRpcBody::FleetUpdateApply {
        fleet: hub,
        server_ids,
        runtime_ids,
        force: force && client.supports_fleet_update_idle_gate,
    };
    match send_peer_rpc(client, body).await {
        Ok((response, _, _)) => MemberApply::from_response(response.fleet_answer()),
        Err(SurfaceResult::Error { error }) if error.code == ErrorCode::Timeout => {
            MemberApply::Unknown(format!("no answer in {} s", wait.as_secs()))
        }
        Err(SurfaceResult::Error { error }) => MemberApply::Unknown(one_line(&error.message)),
        Err(_) => MemberApply::Unknown("the answer was lost".to_owned()),
    }
}

/// GOAT 1 #3148 (P1-03.4): a phone's command is checked when its frame arrives, but a write to another machine leaves
/// only after the peer dial (and an upload) that take time. Read the caller's authority again right before the request
/// goes out; a phone removed (or whose Pen session ended) meanwhile sends nothing. Outside a phone's command it always
/// allows ([goat2_host_mesh::caller_authority::still_allowed]).
pub(super) fn caller_authority_ended() -> Option<goat2_contracts::CommandError> {
    (!goat2_host_mesh::caller_authority::still_allowed()).then(|| {
        crate::api::command_error(
            crate::api::Reason::NotAllowed,
            "This device's access to this machine ended before the request was sent; nothing was sent",
        )
    })
}

/// Fail closed if the thread changed after its peer workspace boundary was checked.
pub fn check_peer_workspace_binding(
    card: &goat2_contracts::ThreadCard,
) -> Result<(), Box<goat2_contracts::CommandError>> {
    PEER_WORKSPACE_BINDING
        .try_with(|binding| {
            let expected = &binding.card;
            if expected.id != card.id
                || expected.workspace != card.workspace
                || expected.resolved_cwd() != card.resolved_cwd()
                || expected.project_id != card.project_id
            {
                Err(Box::new(crate::api::command_error(
                    crate::api::Reason::NotAllowed,
                    "Thread workspace changed during peer authorization",
                )))
            } else {
                Ok(())
            }
        })
        .unwrap_or(Ok(()))
}

pub fn check_peer_restore_project(
    project: &std::path::Path,
) -> Result<(), Box<goat2_contracts::CommandError>> {
    PEER_WORKSPACE_BINDING
        .try_with(|binding| {
            if binding.restore_project.as_deref() == Some(project) {
                Ok(())
            } else {
                Err(Box::new(crate::api::command_error(
                    crate::api::Reason::NotAllowed,
                    "Project workspace changed during peer authorization",
                )))
            }
        })
        .unwrap_or(Ok(()))
}
