//! Remote surface paths with `host` (remote host MCP parity Slice 2, devlog
//! 2026-12-09-symmetric-remote-host-mcp-parity-slice2.md): a thread's diff, workspace files,
//! worktree and pull requests, and the scheduled tasks of another machine. The calling machine
//! checks its caller and sends [PeerRpcBody::SurfaceRead] or [PeerRpcBody::SurfaceWrite] to a peer
//! advertising the path's capability ([goat2_host_peer::remote_surface]); the owning machine lets
//! a thread be read by its launcher or any full peer (as `thread.read`), and the schedules be read
//! and changed by full peers only, writes never above the caller's runtime mode.

use super::remote_queue::{CallerOp, caller_op_remote};
use super::*;
use crate::bot::runtime::RoutineChange;
use goat2_host_peer::remote_surface::{machine_arg, surface_path};
use goat2_host_ports::remote_symmetry::{
    decode_surface_call, dispatch_thread_read, surface_args, surface_capability_and_repo_target,
    surface_op_labels,
};

/// Calling machine: `path` whose machine argument (`host`; `machine` on `pull_request.list`) names
/// a peer runs there. `None` runs it here: not a remote surface path, no machine named, or this one.
pub async fn surface_with_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Option<SurfaceResult> {
    let entry = surface_path(path)?;
    let peer_host = match resolve_target_host(host, args.get(machine_arg(path))?.as_str()) {
        Ok(peer) => peer?,
        Err(e) => return Some(e),
    };
    let sent = surface_args(path, args.clone());
    if let Err(m) = decode_surface_call(path, entry.write, &sent) {
        return Some(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            m,
            false,
        ));
    }
    // Reading another thread's turns needs the caller's history capability, as it does here.
    if path == "thread.turn_diff"
        && goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_none()
        && !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id).history
        && !crate::bot::capabilities::owner_interactive_remote_launch_cross_thread(
            host,
            &caller.thread_id,
            &caller.run_id,
        )
        .await
    {
        return Some(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot read other conversation history.",
            false,
        ));
    }
    let (changes, reconcile) = surface_op_labels(path);
    let (capability, recheck_repo_map) =
        surface_capability_and_repo_target(path, entry.capability, &sent);
    let op = CallerOp {
        capability,
        changes,
        reaches: path,
        reconcile,
        redact: true,
        recheck_history: path == "thread.turn_diff",
        recheck_repo_map,
    };
    let (created, path, args) = (path == "schedule.create", path.to_owned(), sent);
    let body = move |caller_thread_id, mode| match mode {
        Some(caller_runtime_mode) => PeerRpcBody::SurfaceWrite {
            caller_thread_id,
            caller_runtime_mode,
            path,
            args,
            exchange: None,
        },
        None => PeerRpcBody::SurfaceRead {
            caller_thread_id,
            path,
            args,
        },
    };
    let answer = caller_op_remote(host, caller, &peer_host, &op, entry.write, body).await;
    // A bot run that scheduled its follow-up on another machine has backed its promise, as here.
    if created && caller.kind == ThreadKind::Bot && matches!(answer, SurfaceResult::Ok { .. }) {
        crate::bot::guards::schedule_created(host, &caller.run_id);
    }
    Some(answer)
}

/// Where the agent on another machine that writes a schedule here stands in a bot-to-bot exchange: what the routine sends
/// other bots counts there.
pub(super) struct RoutinePlace {
    caller: ThreadId,
    /// The routine. None: the call makes it.
    task: Option<String>,
    change: RoutineChange,
    at: Box<goat2_host_peer::rpc::PeerExchange>,
}

impl RoutinePlace {
    pub(super) fn of(
        path: &str,
        args: &Value,
        caller: &ThreadId,
        at: Option<Box<goat2_host_peer::rpc::PeerExchange>>,
    ) -> Option<Self> {
        let named = |field: &str| args.get(field).and_then(Value::as_str).map(str::to_owned);
        let (task, change) = match path {
            "schedule.create" => (None, RoutineChange::Created),
            "schedule.update" => {
                let change = match args.get("schedule").is_some_and(|s| !s.is_null()) {
                    true => RoutineChange::Schedule,
                    false => RoutineChange::Other,
                };
                (Some(named("scheduledTaskId")?), change)
            }
            "schedule.run" => (Some(named("taskId")?), RoutineChange::RunNow),
            _ => return None,
        };
        Some(Self {
            caller: caller.clone(),
            task,
            change,
            at: at?,
        })
    }

    fn store(&self, host: &Host, node: &str, task: &str) {
        (host.bot_runtime()).routine_arrives(host, node, &self.caller, task, self.change, &self.at);
    }

    /// Before the call: starting the routine fires it at once.
    pub(super) fn before(&self, host: &Host, node: &str) {
        if let (RoutineChange::RunNow, Some(task)) = (self.change, &self.task) {
            self.store(host, node, task);
        }
    }

    /// After the call. One that was refused leaves the routine as it was.
    pub(super) fn after(self, host: &Host, node: &str, result: &SurfaceResult) {
        if let (RoutineChange::RunNow, Some(task)) = (self.change, &self.task) {
            return host.bot_runtime().routine_ran(host, task);
        }
        let SurfaceResult::Ok { value, .. } = result else {
            return;
        };
        let made = value.get("scheduledTaskId").and_then(Value::as_str);
        if let Some(task) = self.task.as_deref().or(made) {
            self.store(host, node, task);
        }
    }
}

/// Owning machine: a thread-scoped read for the thread's launcher or, for a full peer, any thread,
/// answered by the local read with that thread as its caller (each of these reads uses its caller
/// only to find that one thread); the schedules for full peers only, a write under
/// `caller_runtime_mode`. The answer is redacted with this machine's secrets before it leaves.
pub async fn handle_remote_surface(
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
    let thread = match decode_surface_call(&path, caller_runtime_mode.is_some(), &args) {
        Ok(thread) => thread,
        Err(message) => {
            return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false);
        }
    };
    let full_peer =
        access.is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::RemoteThreads));
    let mut result = match (thread, caller_runtime_mode) {
        (Some(thread), Some(mode)) if path == "thread.set_model" => {
            let (card, ceiling, _) = match remote_write_target(
                host,
                peer,
                &caller_thread_id,
                Some(mode),
                &thread,
                access,
            ) {
                Ok(target) => target,
                Err(e) => return *e,
            };
            match crate::bot::pool_brain::call_deadline_refusal() {
                Some(refused) => refused,
                None => match serde_json::from_value::<crate::api::ThreadSetModelArgs>(args) {
                    Ok(d) => {
                        let key = goat2_host_ports::remote_symmetry::remote_command_key(
                            &peer.node_id,
                            &caller_thread_id,
                            "thread.set_model",
                            &d.client_request_id,
                        );
                        host.apply_thread_set_model(
                            &card.id,
                            d.model_selection,
                            key,
                            ceiling,
                            false,
                        )
                        .await
                    }
                    Err(e) => SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        e.to_string(),
                        false,
                    ),
                },
            }
        }
        (Some(thread), _) => {
            let card = match peer_readable_card(host, peer, &caller_thread_id, &thread, access) {
                Ok(card) => card,
                Err(e) => return *e,
            };
            let as_thread = Caller {
                thread_id: card.id,
                run_id: RunId::new(format!("peer:{}", peer.node_id)),
                process_generation: 0,
                kind: card.kind,
            };
            match host.mcp_tools() {
                Ok(tools) => dispatch_thread_read(tools.as_ref(), &as_thread, &path, args).await,
                Err(refused) => refused,
            }
        }
        (None, None)
            if path == "repo.map"
                && full_peer
                && access
                    .is_some_and(|a| a.peer_may(&peer.node_id, PeerCapability::ControlThreads)) =>
        {
            match host.mcp_tools() {
                Ok(t) => t.peer_repo_map(&peer.node_id, args).await,
                Err(e) => e,
            }
        }
        (None, _) if !full_peer || path == "repo.map" => {
            let msg = if path == "repo.map" {
                "Peer caller is not authorized to map this machine's projects or external paths"
            } else {
                "Peer caller is not authorized to reach this machine's scheduled tasks"
            };
            SurfaceResult::err(ErrorCode::PermissionDenied, "not_authorized", msg, false)
        }
        (None, None) => host.peer_schedule_read(&path, args).await,
        (None, Some(mode)) => match crate::bot::pool_brain::call_deadline_refusal() {
            Some(refused) => refused,
            None => host.peer_schedule_write(&path, args, mode).await,
        },
    };
    if let SurfaceResult::Ok { value, .. } = &mut result {
        crate::control::redact_host_value(host, value);
    }
    result
}
