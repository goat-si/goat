//! Remote `queue.*`, `queued_run.start`, `project.list` and `project.read` (`host` names another
//! machine; owner directive 2026-12-09: open between trusted Pen 2 peers by default, a narrower peer
//! role closes it). The calling machine checks its caller and sends [PeerRpcBody::QueueRead],
//! [PeerRpcBody::QueueWrite] or [PeerRpcBody::ProjectRead] to a peer advertising the capability; the
//! owning machine decides who may: the thread's launcher, or a full peer
//! ([PeerCapability::RemoteThreads]) for any thread, writes never above the caller's runtime mode,
//! checked in the thread's actor in the same step as the effect.

use super::*;
use goat2_host_peer::peer::{MESH_CAP_REMOTE_PROJECTS, MESH_CAP_REMOTE_QUEUE};
use goat2_host_ports::remote_symmetry::{
    RemoteQueueCall, RemoteRepoMapTarget, remote_command_key, remote_project_summary,
    with_call_ceiling,
};

/// `path` (a queue path, `args` without `host`, already decoded here) sent to `peer_host`. A write
/// carries the caller's runtime mode and brain stamp; any failure after it was sent is an unknown
/// outcome to check with `queue.list`, never a plain retry.
pub async fn queue_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    path: &str,
    args: Value,
    write: bool,
) -> SurfaceResult {
    let op = CallerOp {
        capability: MESH_CAP_REMOTE_QUEUE,
        changes: "another machine's queue",
        reaches: "its queues",
        reconcile: "read the queue with queue.list and host",
        redact: false,
        recheck_history: false,
        recheck_repo_map: None,
    };
    let path = path.to_owned();
    caller_op_remote(
        host,
        caller,
        peer_host,
        &op,
        write,
        move |caller_thread_id, mode| match mode {
            Some(caller_runtime_mode) => PeerRpcBody::QueueWrite {
                caller_thread_id,
                caller_runtime_mode,
                path,
                args,
            },
            None => PeerRpcBody::QueueRead {
                caller_thread_id,
                path,
                args,
            },
        },
    )
    .await
}

async fn check_repo_map(
    h: &Host,
    c: &Caller,
    t: Option<&RemoteRepoMapTarget>,
) -> Result<(), SurfaceResult> {
    match t {
        Some(t) => h.mcp_tools()?.authorize_remote_repo_map(c, t).await,
        None => Ok(()),
    }
}

/// How one caller operation sent to another machine names itself in its refusals.
pub(super) struct CallerOp<'a> {
    /// The capability the peer must advertise; without it nothing is sent (`remote_outdated`).
    pub capability: &'a str,
    /// What a caller in Plan mode may not change (`another machine's queue`).
    pub changes: &'a str,
    /// What an older peer cannot serve (`its queues`).
    pub reaches: &'a str,
    /// How the caller learns a write's outcome after an unknown one.
    pub reconcile: &'a str,
    /// The answer is redacted with this machine's secrets too.
    pub redact: bool,
    /// Re-verify cross-thread history capability right before writing the RPC frame (#5975).
    pub recheck_history: bool,
    /// Re-verify remote `repo.map` project/external-path authorization right before send.
    pub recheck_repo_map: Option<RemoteRepoMapTarget>,
}

/// One caller operation on `peer_host`: a live caller; a write takes the caller's runtime mode,
/// refuses Plan mode, is checked again after the handshake and carries the brain stamp; `body` gets
/// the calling thread and that mode. Any failure of a write after it may have left is
/// `unknown_outcome`, never a plain retry. The answer names the peer in `host`.
pub(super) async fn caller_op_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    op: &CallerOp<'_>,
    write: bool,
    body: impl FnOnce(ThreadId, Option<RuntimeMode>) -> PeerRpcBody,
) -> SurfaceResult {
    if let Err(e) = verify_caller_active(host, caller).await {
        return e;
    }
    if let Err(e) = check_repo_map(host, caller, op.recheck_repo_map.as_ref()).await {
        return e;
    }
    let mode = if write {
        match remote_send_ceiling(host, caller) {
            Ok(mode) => Some(mode),
            Err(e) => return e,
        }
    } else {
        None
    };
    if write && (host.is_caller_in_plan_mode(caller)) {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "plan_mode",
            format!("Plan mode cannot change {}; nothing was sent.", op.changes),
            false,
        );
    }
    let mut client =
        match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), peer_host).await {
            Ok(client) => client,
            Err(err) => return err,
        };
    if !client.supports(op.capability) {
        // An older peer would refuse the operation as a bad frame; nothing was sent.
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Update GOAT 2 on {} to reach {} from another machine; nothing was sent there",
                client.peer_name, op.reaches
            ),
            false,
        );
    }
    let stamp = match &mode {
        // After the handshake: still live, in the same mode, out of Plan, the brain permit good.
        Some(mode) => match recheck_caller(host, caller, mode).await {
            Err(e) => return e,
            Ok(()) => match caller_brain_stamp(host, caller) {
                Ok(stamp) => stamp,
                Err(e) => return e,
            },
        },
        None => BrainStamp::NotGated,
    };
    if let Err(e) = client.stamp(stamp).await {
        return e;
    }
    if let Err(e) = check_repo_map(host, caller, op.recheck_repo_map.as_ref()).await {
        return e;
    }
    let capability_fence = if op.recheck_history {
        match crate::bot::capabilities::remote_cross_thread_write_fence(
            host,
            caller,
            false,
            "capability_denied",
            "This thread cannot read other conversation history.",
        )
        .await
        {
            Ok(fence) => fence,
            Err(refused) => return refused,
        }
    } else {
        None
    };
    let mut body = body(caller.thread_id.clone(), mode);
    // A routine an agent sets up there counts with this run's bot-to-bot exchange.
    if let PeerRpcBody::SurfaceWrite { path, exchange, .. } = &mut body
        && path.starts_with("schedule.")
        && client.supports(goat2_host_peer::peer::MESH_CAP_BOT_EXCHANGE)
        && goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_none()
    {
        let (thread, run, id) = (&caller.thread_id, &caller.run_id, new_id("sched"));
        *exchange = (host.bot_runtime())
            .place_elsewhere(host, thread, run, &client.peer_node_id, &id)
            .map(Box::new);
    }
    match send_peer_rpc_releasing(client, body, capability_fence).await {
        Ok((mut resp, node, peer_name)) if resp.ok => {
            if op.redact
                && let Some(value) = resp.value.as_mut()
            {
                crate::control::redact_host_value(host, value);
            }
            super::remote_read::finish_peer_rpc_with_host(Ok((resp, node, peer_name)))
        }
        Err(SurfaceResult::Error { error }) if write && error.retryable => SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            format!(
                "The change may have reached {peer_host} ({}); {} before trying again",
                error.message, op.reconcile
            ),
            false,
        ),
        other => super::remote_read::finish_peer_rpc_with_host(other),
    }
}

/// Right before a write that carries `mode` leaves for another machine (after the handshake, as
/// `thread_send_remote` checks it): the caller is still live, still in `mode` and not in Plan mode.
/// Nothing was sent when this refuses.
pub async fn recheck_caller(
    host: &Host,
    caller: &Caller,
    mode: &RuntimeMode,
) -> Result<(), SurfaceResult> {
    verify_caller_active(host, caller).await?;
    if &remote_send_ceiling(host, caller)? != mode {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "caller_changed",
            "This thread's runtime mode changed during the call; nothing was sent.",
            false,
        ));
    }
    if host.is_caller_in_plan_mode(caller) {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "caller_changed",
            "This thread switched to Plan mode during the call; nothing was sent.",
            false,
        ));
    }
    Ok(())
}

/// Peer side of [queue_remote]: a read for the thread's launcher or any thread for a full peer; a
/// write for the thread a remote send reaches ([remote_write_target]), run under its ceiling.
pub async fn handle_remote_queue(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    caller_runtime_mode: Option<RuntimeMode>,
    path: String,
    args: Value,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    let call = match RemoteQueueCall::decode(&path, args) {
        Ok(call) if call.is_write() == caller_runtime_mode.is_some() => call,
        Ok(_) => {
            return invalid_params("a queue read and a queue write travel as their own operations");
        }
        Err(message) => return invalid_params(message),
    };
    let thread = call.thread_id().clone();
    let Some(mode) = caller_runtime_mode else {
        return match peer_readable_card(host, peer, &caller_thread_id, &thread, access) {
            Ok(card) => {
                crate::core::queue_ops::queue_effect(host, &card, call, &|_| String::new()).await
            }
            Err(e) => *e,
        };
    };
    if matches!(call, RemoteQueueCall::PromoteToSteer(_))
        && matches!(
            mode,
            RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_)
        )
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Promoting a queued run to steer is not allowed in approval-required runtime mode.",
            false,
        );
    }
    let (card, ceiling, _) =
        match remote_write_target(host, peer, &caller_thread_id, Some(mode), &thread, access) {
            Ok(target) => target,
            Err(e) => return *e,
        };
    if let Some(refused) = crate::bot::pool_brain::call_deadline_refusal() {
        return refused;
    }
    let key = |k: &str| remote_command_key(&peer.node_id, &caller_thread_id, &path, k);
    let effect = crate::core::queue_ops::queue_effect(host, &card, call, &key);
    with_call_ceiling(ceiling, effect).await
}

/// `project.list` or `project.read` (`args` without `host`) read on `peer_host`, its answer redacted
/// here too.
pub async fn project_remote(
    host: &Host,
    caller: &Caller,
    peer_host: &str,
    path: &str,
    args: Value,
) -> SurfaceResult {
    let op = CallerOp {
        capability: MESH_CAP_REMOTE_PROJECTS,
        changes: "another machine's projects",
        reaches: "its projects",
        reconcile: "read them with project.list and host",
        redact: true,
        recheck_history: false,
        recheck_repo_map: None,
    };
    let path = path.to_owned();
    caller_op_remote(
        host,
        caller,
        peer_host,
        &op,
        false,
        |caller_thread_id, _| PeerRpcBody::ProjectRead {
            caller_thread_id,
            path,
            args,
        },
    )
    .await
}

/// Peer side of [project_remote]: full peers only. Projects leave as [remote_project_summary] (no
/// script commands), redacted with this machine's secrets.
pub async fn handle_remote_projects(
    host: &Host,
    peer: &Peer,
    caller_thread_id: ThreadId,
    path: String,
    args: Value,
    access: Option<&PeerAccess>,
) -> SurfaceResult {
    if let Err(e) = authorize_bound_peer(host, peer, &caller_thread_id) {
        return e;
    }
    if !access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads)) {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_authorized",
            "Peer caller is not authorized to read this machine's projects",
            false,
        );
    }
    let projects = match host.inner.forge.projects() {
        Ok(projects) => projects,
        Err(reason) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "projects_unavailable",
                format!("Projects service unavailable: {reason}"),
                true,
            );
        }
    };
    let mut value = match path.as_str() {
        "project.list" => {
            let input = match serde_json::from_value::<crate::api::ProjectListArgs>(args) {
                Ok(args) if args.input.host.is_none() => args.input,
                Ok(_) => return invalid_params("a peer's project read cannot target another host"),
                Err(e) => return invalid_params(e.to_string()),
            };
            let all = projects.list(false);
            let start = usize::try_from(input.cursor.unwrap_or(0)).unwrap_or(usize::MAX);
            let limit = input.limit.unwrap_or(20).clamp(1, 100) as usize;
            let page: Vec<Value> = all
                .iter()
                .skip(start)
                .take(limit)
                .map(remote_project_summary)
                .collect();
            let end = start.saturating_add(page.len());
            json!({
                "projects": page,
                "nextCursor": (end < all.len()).then_some(end as u64),
                "detail": "summary",
                "total": all.len(),
                "hasMore": end < all.len(),
            })
        }
        "project.read" => {
            let input = match serde_json::from_value::<goat2_contracts::ProjectReadInput>(args) {
                Ok(input) if input.host.is_none() => input,
                Ok(_) => return invalid_params("a peer's project read cannot target another host"),
                Err(e) => return invalid_params(e.to_string()),
            };
            match projects.get(&input.project_id, false) {
                Some(project) => json!({ "project": remote_project_summary(&project) }),
                None => {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "not_found",
                        "Project not found",
                        false,
                    );
                }
            }
        }
        "project.secrets_check" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct RemoteSecretsCheck {
                project_id: ProjectId,
                #[serde(default)]
                member_id: Option<String>,
                #[serde(default)]
                host: Option<String>,
            }
            let input = match serde_json::from_value::<RemoteSecretsCheck>(args) {
                Ok(i) if i.host.is_none() => i,
                Ok(_) => {
                    return invalid_params("a peer's secrets check cannot target another host");
                }
                Err(e) => return invalid_params(e.to_string()),
            };
            let Some(project) = projects.get(&input.project_id, false) else {
                return SurfaceResult::err(
                    ErrorCode::NotFound,
                    "not_found",
                    "Project not found",
                    false,
                );
            };
            let reader =
                goat2_host_secrets::HostReferenceReader::from_data_dir(&host.inner.opts.data_dir);
            match goat2_host_ports::check_project_secrets(
                &project,
                input.member_id.as_deref(),
                &reader,
            )
            .await
            {
                Ok(checks) => {
                    json!({ "projectId": input.project_id, "memberId": input.member_id, "checks": checks })
                }
                Err(e) => return invalid_params(e.to_string()),
            }
        }
        other => return invalid_params(format!("{other} is not a remote project path")),
    };
    crate::control::redact_host_value(host, &mut value);
    SurfaceResult::ok(value)
}

fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}
