//! The queue.* tools.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;
use goat2_host_ports::remote_symmetry::{RemoteQueueCall, without_host};

// ------------------------------------------------------------------ Queue

/// `queue.*` and `queued_run.start` with `host` naming another machine (owner directive 2026-12-09):
/// sent there after this machine's own checks (the write approval, as [authorize_extra_write]
/// asked it), and decided there for the thread's launcher or a full peer under the caller's mode.
/// None for a call on this machine.
pub(crate) async fn queue_with_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: &Value,
) -> Option<SurfaceResult> {
    let write = RemoteQueueCall::path_is_write(path)?;
    let named = args.get("host")?.as_str();
    let peer = match crate::mcp::remote_dispatch::resolve_target_host(host, named) {
        Ok(Some(peer)) => peer,
        Ok(None) => return None,
        Err(refused) => return Some(refused),
    };
    let args = without_host(args.clone());
    if let Err(message) = RemoteQueueCall::decode(path, args.clone()) {
        return Some(invalid_params(message));
    }
    if ExtraWritePolicy::for_path(path).is_some()
        && let Err(res) = enforce_extra_write_approval(host, caller, path).await
    {
        return Some(res);
    }
    Some(crate::mcp::remote_dispatch::queue_remote(host, caller, &peer, path, args, write).await)
}

/// One queue call's effect on `card`, after the caller's checks: here its own thread, child or
/// launch, approval and fence; from another machine [crate::mcp::remote_dispatch] under the
/// caller's ceiling. `key` turns the caller's clientRequestId into this machine's command key.
pub(crate) async fn queue_effect(
    host: &Host,
    card: &ThreadCard,
    call: RemoteQueueCall,
    key: &(dyn Fn(&str) -> String + Sync),
) -> SurfaceResult {
    let command_key = |k: Option<&String>, prefix: &str| {
        k.map(|k| key(k))
            .unwrap_or_else(|| crate::util::new_id(prefix))
    };
    let fold = || host.store().fold(&card.id).unwrap_or_default();
    let not_found = |id: &InputId| {
        SurfaceResult::err(
            ErrorCode::NotFound,
            "not_found",
            format!("Queued run '{id}' was not found on thread '{}'.", card.id),
            false,
        )
    };
    let command = match call {
        call @ (RemoteQueueCall::List(_) | RemoteQueueCall::Read(_)) => {
            return queue_view(host, card, call);
        }
        RemoteQueueCall::Edit(args) => {
            if args.text.trim().is_empty() {
                return invalid_params("text must not be empty.");
            }
            Command::EditQueued {
                machine: None,
                req_id: crate::util::new_id("mcp"),
                client_request_id: command_key(args.client_request_id.as_ref(), "mcp_qedit"),
                thread_id: card.id.clone(),
                input_id: args.queued_run_id,
                text: args.text,
            }
        }
        RemoteQueueCall::Cancel(args) => Command::CancelQueued {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id: command_key(args.client_request_id.as_ref(), "mcp_qcancel"),
            thread_id: card.id.clone(),
            input_id: args.queued_run_id,
        },
        RemoteQueueCall::Reorder(args) => {
            if let Err(res) = validate_queue_reorder_args(&args) {
                return res;
            }
            let input_ids = match &args.queued_run_id {
                Some(moving_id) => {
                    let mut order: Vec<InputId> = fold()
                        .queued_inputs
                        .into_iter()
                        .map(|q| q.input_id)
                        .collect();
                    let not_queued = |id: &InputId, what: &str| {
                        SurfaceResult::err(
                            ErrorCode::Conflict,
                            "not_queued",
                            format!("{what} '{id}' is not queued."),
                            false,
                        )
                    };
                    let Some(pos) = order.iter().position(|id| id == moving_id) else {
                        return not_queued(moving_id, "Run");
                    };
                    order.remove(pos);
                    match &args.before_run_id {
                        Some(target_id) => match order.iter().position(|id| id == target_id) {
                            Some(target_pos) => order.insert(target_pos, moving_id.clone()),
                            None => return not_queued(target_id, "Queue target"),
                        },
                        None => order.push(moving_id.clone()),
                    }
                    order
                }
                None => args.queued_run_ids.clone().unwrap_or_default(),
            };
            Command::ReorderQueued {
                machine: None,
                req_id: crate::util::new_id("mcp"),
                client_request_id: command_key(args.client_request_id.as_ref(), "mcp_qreorder"),
                thread_id: card.id.clone(),
                input_ids,
            }
        }
        RemoteQueueCall::Resume(args) => Command::ResumeQueue {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id: command_key(args.client_request_id.as_ref(), "mcp_qresume"),
            thread_id: card.id.clone(),
        },
        RemoteQueueCall::PromoteToSteer(args) => {
            let before = fold();
            if !before.queued_inputs.iter().any(|q| {
                q.input_id == args.queued_run_id
                    && !before.active_run_input_ids.contains(&q.input_id)
            }) {
                return not_found(&args.queued_run_id);
            }
            let reply = WsHost::command(
                host,
                Command::PromoteToSteer {
                    machine: None,
                    req_id: crate::util::new_id("mcp"),
                    client_request_id: key(&args.client_request_id),
                    thread_id: card.id.clone(),
                    input_id: args.queued_run_id.clone(),
                },
            )
            .await;
            if let Err(err) = reply {
                return command_surface(Err(err));
            }
            let after = fold();
            let remaining_queued = after
                .queued_inputs
                .iter()
                .filter(|q| !after.active_run_input_ids.contains(&q.input_id))
                .count();
            return SurfaceResult::ok(json!({
                "promoted": true,
                "threadId": card.id,
                "queuedRunId": args.queued_run_id,
                "mode": "steer",
                "remainingQueued": remaining_queued,
            }));
        }
        RemoteQueueCall::Start(args) => {
            return match host.start_queued_input(&card.id, &args.queued_run_id).await {
                Ok(started) => SurfaceResult::ok(json!({
                    "accepted": true,
                    "threadId": card.id,
                    "queuedRunId": args.queued_run_id,
                    "runId": started.run_id,
                })),
                Err(r) => {
                    let e = crate::api::command_error(r.code, r.message);
                    SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
                }
            };
        }
    };
    command_surface(WsHost::command(host, command).await)
}

pub(super) fn handle_queue_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(card) => queue_view(host, &card, RemoteQueueCall::List(args)),
        Err(err) => (*err).into(),
    }
}

pub(super) fn handle_queue_read(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(card) => queue_view(host, &card, RemoteQueueCall::Read(args)),
        Err(err) => (*err).into(),
    }
}

/// A queue read (`queue.list`, `queue.read`) of `card`, after the caller's checks.
fn queue_view(host: &Host, card: &ThreadCard, call: RemoteQueueCall) -> SurfaceResult {
    let fold = host.store().fold(&card.id).unwrap_or_default();
    let held = host.is_queue_held(&card.id);
    match call {
        RemoteQueueCall::List(_) => SurfaceResult::ok(json!({
            "threadId": card.id,
            "queuedRuns": fold.queued_inputs,
            "items": fold.queued_inputs,
            "held": held,
        })),
        RemoteQueueCall::Read(args) => match fold
            .queued_inputs
            .into_iter()
            .find(|q| q.input_id == args.queued_run_id)
        {
            Some(item) => SurfaceResult::ok(json!({
                "threadId": card.id,
                "queuedRun": item,
                "item": item,
                "held": held,
            })),
            None => SurfaceResult::err(
                ErrorCode::NotFound,
                "not_found",
                format!(
                    "Queued run '{}' was not found on thread '{}'.",
                    args.queued_run_id, card.id
                ),
                false,
            ),
        },
        _ => invalid_params("not a queue read"),
    }
}

pub(super) async fn fence_for_target_actor(
    host: &Host,
    caller: &Caller,
    target: &ThreadId,
) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, Box<SurfaceResult>> {
    let guard = host.fence(caller).await?;
    // Never hold the caller's own fence while awaiting the caller's own actor: a concurrent
    // Stop or finish_run acquires the same fence inside the actor loop (ABBA deadlock).
    // Checking the fence still rejects an ended run; for child/launched targets we keep
    // holding the guard across the actor call (matching `thread_stop` and `task_cancel`).
    if target == &caller.thread_id {
        drop(guard);
        Ok(None)
    } else {
        Ok(Some(guard))
    }
}

/// A local queue write: the caller's own thread, child or launch, its approval and fence, then
/// [queue_effect] under the caller's command key.
async fn queue_write(
    host: &Host,
    caller: &Caller,
    path: &'static str,
    thread: Option<ThreadId>,
    call: RemoteQueueCall,
) -> SurfaceResult {
    let card = match resolve_thread_target(host, caller, thread.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let RemoteQueueCall::Reorder(args) = &call
        && let Err(res) = validate_queue_reorder_args(args)
    {
        return res;
    }
    if let Err(res) = enforce_extra_write_approval(host, caller, path).await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    queue_effect(host, &card, call, &|k| mcp_command_key(caller, path, k)).await
}

pub(super) async fn handle_queue_edit(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    match serde_json::from_value::<QueueEditArgs>(args) {
        Ok(args) if args.text.trim().is_empty() => invalid_params("text must not be empty."),
        Ok(args) => {
            let thread = args.thread_id.clone();
            queue_write(
                host,
                caller,
                "queue.edit",
                thread,
                RemoteQueueCall::Edit(args),
            )
            .await
        }
        Err(err) => invalid_params(err.to_string()),
    }
}

pub(super) async fn handle_queue_cancel(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    match serde_json::from_value::<QueueCancelArgs>(args) {
        Ok(args) => {
            let thread = args.thread_id.clone();
            queue_write(
                host,
                caller,
                "queue.cancel",
                thread,
                RemoteQueueCall::Cancel(args),
            )
            .await
        }
        Err(err) => invalid_params(err.to_string()),
    }
}

pub(super) async fn handle_queue_reorder(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    match serde_json::from_value::<QueueReorderArgs>(args) {
        Ok(args) => {
            let thread = args.thread_id.clone();
            queue_write(
                host,
                caller,
                "queue.reorder",
                thread,
                RemoteQueueCall::Reorder(args),
            )
            .await
        }
        Err(err) => invalid_params(err.to_string()),
    }
}

pub(super) async fn handle_queue_resume(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    match serde_json::from_value::<QueueResumeArgs>(args) {
        Ok(args) => {
            let thread = args.thread_id.clone();
            queue_write(
                host,
                caller,
                "queue.resume",
                thread,
                RemoteQueueCall::Resume(args),
            )
            .await
        }
        Err(err) => invalid_params(err.to_string()),
    }
}
