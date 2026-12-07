//! The queue.* tools.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

// ------------------------------------------------------------------ Queue

pub(super) fn handle_queue_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let fold = host.store().fold(&card.id).unwrap_or_default();
    let held = host.is_queue_held(&card.id);
    SurfaceResult::ok(json!({
        "threadId": card.id,
        "queuedRuns": fold.queued_inputs,
        "items": fold.queued_inputs,
        "held": held,
    }))
}

pub(super) fn handle_queue_read(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    let fold = host.store().fold(&card.id).unwrap_or_default();
    let Some(item) = fold
        .queued_inputs
        .into_iter()
        .find(|q| q.input_id == args.queued_run_id)
    else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "not_found",
            format!(
                "Queued run '{}' was not found on thread '{}'.",
                args.queued_run_id, card.id
            ),
            false,
        );
    };
    SurfaceResult::ok(json!({
        "threadId": card.id,
        "queuedRun": item,
        "item": item,
        "held": host.is_queue_held(&card.id),
    }))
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

pub(super) async fn handle_queue_edit(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: QueueEditArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.text.trim().is_empty() {
        return invalid_params("text must not be empty.");
    }
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "queue.edit").await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let client_request_id = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "queue.edit", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_qedit"));
    let reply = WsHost::command(
        host,
        Command::EditQueued {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id,
            input_id: args.queued_run_id,
            text: args.text,
        },
    )
    .await;
    command_surface(reply)
}

pub(super) async fn handle_queue_cancel(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: QueueCancelArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "queue.cancel").await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let client_request_id = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "queue.cancel", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_qcancel"));
    let reply = WsHost::command(
        host,
        Command::CancelQueued {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id,
            input_id: args.queued_run_id,
        },
    )
    .await;
    command_surface(reply)
}

pub(super) async fn handle_queue_reorder(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: QueueReorderArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.queued_run_id.is_some() == args.queued_run_ids.is_some() {
        return invalid_params(
            "Provide either queuedRunId (with optional beforeRunId) or queuedRunIds.",
        );
    }
    if args.before_run_id.is_some() && args.queued_run_id.is_none() {
        return invalid_params("beforeRunId can only be used with queuedRunId.");
    }
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = validate_queue_reorder_args(&args) {
        return res;
    }
    if let Err(res) = enforce_extra_write_approval(host, caller, "queue.reorder").await {
        return res;
    }
    let input_ids = if let Some(moving_id) = args.queued_run_id {
        let fold = host.store().fold(&card.id).unwrap_or_default();
        let mut order: Vec<InputId> = fold.queued_inputs.into_iter().map(|q| q.input_id).collect();
        let Some(pos) = order.iter().position(|id| id == &moving_id) else {
            return SurfaceResult::err(
                ErrorCode::Conflict,
                "not_queued",
                format!("Run '{moving_id}' is not queued."),
                false,
            );
        };
        order.remove(pos);
        if let Some(ref target_id) = args.before_run_id {
            let Some(target_pos) = order.iter().position(|id| id == target_id) else {
                return SurfaceResult::err(
                    ErrorCode::Conflict,
                    "not_queued",
                    format!("Queue target '{target_id}' is not queued."),
                    false,
                );
            };
            order.insert(target_pos, moving_id);
        } else {
            order.push(moving_id);
        }
        order
    } else {
        args.queued_run_ids.unwrap_or_default()
    };
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let client_request_id = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "queue.reorder", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_qreorder"));
    let reply = WsHost::command(
        host,
        Command::ReorderQueued {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id,
            input_ids,
        },
    )
    .await;
    command_surface(reply)
}

pub(super) async fn handle_queue_resume(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: QueueResumeArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "queue.resume").await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let client_request_id = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "queue.resume", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_qresume"));
    let reply = WsHost::command(
        host,
        Command::ResumeQueue {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id,
            thread_id: card.id,
        },
    )
    .await;
    command_surface(reply)
}
