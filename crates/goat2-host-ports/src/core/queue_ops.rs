//! The effect of one queue call (queue.list, queue.read, queue.edit, queue.cancel, queue.reorder,
//! queue.resume) on a thread, after the caller's checks: shared by the queue.* MCP tools and a
//! peer's queue calls on this machine (remote dispatch).

use std::collections::HashSet;

use goat2_contracts::{InputId, RunId, ThreadCard, ThreadId};
use serde_json::json;

use crate::api::{Command, ErrorCode, Refusal, SurfaceError, SurfaceResult, WsHost};
use crate::mcp::extra_dispatch::*;
use crate::remote_symmetry::RemoteQueueCall;

/// What a queue call needs from the running host beyond [WsHost].
#[async_trait::async_trait]
pub trait QueueHost: WsHost {
    fn revision(&self, thread: &ThreadId) -> u64;
    fn held(&self, thread: &ThreadId) -> bool;
    /// Start a queued input now; the run it started, when it has one already.
    async fn start_now(&self, thread: &ThreadId, input: &InputId)
    -> Result<Option<RunId>, Refusal>;
}

/// One queue call's effect on `card`, after the caller's checks: here its own thread, child or
/// launch, approval and fence; from another machine remote dispatch under the
/// caller's ceiling. `key` turns the caller's clientRequestId into this machine's command key.
pub async fn queue_effect<H: QueueHost>(
    host: &H,
    card: &ThreadCard,
    call: RemoteQueueCall,
    key: &(dyn Fn(&str) -> String + Sync),
) -> SurfaceResult {
    let command_key = |k: Option<&String>, prefix: &str| {
        k.map(|k| key(k))
            .unwrap_or_else(|| crate::util::new_id(prefix))
    };
    if card.archived_at.is_some() && call.starts_queue() {
        let why = "the thread is archived; only the person can start its queue";
        return SurfaceResult::err(ErrorCode::PermissionDenied, "not_allowed", why, false);
    }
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
                expected_queue_revision: args.expected_queue_revision,
            }
        }
        RemoteQueueCall::Cancel(args) => Command::CancelQueued {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id: command_key(args.client_request_id.as_ref(), "mcp_qcancel"),
            thread_id: card.id.clone(),
            input_id: args.queued_run_id,
            expected_queue_revision: args.expected_queue_revision,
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
                expected_queue_revision: args.expected_queue_revision,
            }
        }
        RemoteQueueCall::Hold(args) => Command::HoldQueue {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id: command_key(args.client_request_id.as_ref(), "mcp_qhold"),
            thread_id: card.id.clone(),
            held: args.held,
            expected_queue_revision: args.expected_queue_revision,
        },
        RemoteQueueCall::Resume(args) => Command::ResumeQueue {
            machine: None,
            req_id: crate::util::new_id("mcp"),
            client_request_id: command_key(args.client_request_id.as_ref(), "mcp_qresume"),
            thread_id: card.id.clone(),
            expected_queue_revision: args.expected_queue_revision,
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
                "queueRevision": host.revision(&card.id),
            }));
        }
        RemoteQueueCall::Start(args) => {
            return match host.start_now(&card.id, &args.queued_run_id).await {
                Ok(run_id) => SurfaceResult::ok(json!({
                    "accepted": true,
                    "threadId": card.id,
                    "queuedRunId": args.queued_run_id,
                    "runId": run_id,
                    "queueRevision": host.revision(&card.id),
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

/// A queue read (`queue.list`, `queue.read`) of `card`, after the caller's checks.
pub fn queue_view<H: QueueHost>(
    host: &H,
    card: &ThreadCard,
    call: RemoteQueueCall,
) -> SurfaceResult {
    let fold = host.store().fold(&card.id).unwrap_or_default();
    let held = host.held(&card.id);
    let queue_revision = host.revision(&card.id);
    match call {
        RemoteQueueCall::List(_) => SurfaceResult::ok(json!({
            "threadId": card.id,
            "queuedRuns": fold.queued_inputs,
            "items": fold.queued_inputs,
            "held": held,
            "queueRevision": queue_revision,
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
                "queueRevision": queue_revision,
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

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub fn validate_queue_reorder_args(args: &QueueReorderArgs) -> Result<(), SurfaceResult> {
    if args.queued_run_id.is_some() == args.queued_run_ids.is_some() {
        return Err(invalid_params(
            "Provide either queuedRunId (with optional beforeRunId) or queuedRunIds.",
        ));
    }
    if args.before_run_id.is_some() && args.queued_run_id.is_none() {
        return Err(invalid_params(
            "beforeRunId can only be used with queuedRunId.",
        ));
    }
    if let Some(ref moving_id) = args.queued_run_id {
        if args.before_run_id.as_ref() == Some(moving_id) {
            return Err(invalid_params(
                "beforeRunId cannot be the same as queuedRunId.",
            ));
        }
    } else {
        let ids = args.queued_run_ids.as_deref().unwrap_or_default();
        if ids.is_empty() {
            return Err(invalid_params("queuedRunIds must not be empty."));
        }
        let mut seen = HashSet::with_capacity(ids.len());
        for id in ids {
            if !seen.insert(id) {
                return Err(invalid_params(format!(
                    "Duplicate queuedRunId '{id}' in queuedRunIds."
                )));
            }
        }
    }
    Ok(())
}

pub fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

pub fn command_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }
        .into(),
    }
}

/// Builds an `InputChanged` event cancelling a queued input.
pub fn cancel_input_event(input_id: goat2_contracts::InputId) -> goat2_contracts::LogEvent {
    goat2_contracts::LogEvent::InputChanged(goat2_contracts::InputChanged {
        input_id,
        text: None,
        mode: None,
        cancelled: Some(true),
        position: None,
        starts_run: None,
    })
}

/// Collects queued `InputSource::System` input IDs so callers can skip scanning the thread log
/// when no system wakes are pending.
pub fn pending_system_input_ids(
    pending: Vec<goat2_contracts::QueuedInput>,
) -> Vec<goat2_contracts::InputId> {
    pending
        .into_iter()
        .filter(|q| q.source == goat2_contracts::InputSource::System)
        .map(|q| q.input_id)
        .collect()
}

/// Filters thread log events for pending PR watch or scheduled wake inputs to cancel.
pub fn cancel_watch_wake_events(
    events: impl IntoIterator<Item = goat2_contracts::LogEvent>,
    pending_system_ids: &[goat2_contracts::InputId],
    wake_ids: Option<&[String]>,
    is_scheduled_wake: impl Fn(&str) -> bool,
) -> Vec<goat2_contracts::LogEvent> {
    events
        .into_iter()
        .filter_map(|event| match event {
            goat2_contracts::LogEvent::InputAccepted(input)
                if pending_system_ids.contains(&input.input_id)
                    && (input.client_request_id.starts_with("pr-watch:")
                        || (wake_ids.is_some() && is_scheduled_wake(&input.client_request_id)))
                    && wake_ids.is_none_or(|ids| ids.contains(&input.client_request_id)) =>
            {
                Some(cancel_input_event(input.input_id))
            }
            _ => None,
        })
        .collect()
}
