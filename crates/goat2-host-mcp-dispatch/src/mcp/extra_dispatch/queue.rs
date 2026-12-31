//! The queue.* tools.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;
use crate::core::scope_ceiling;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use goat2_host_ports::remote_symmetry::{RemoteQueueCall, as_outside_edit, without_host};

// ------------------------------------------------------------------ Queue

/// Whether `call` changes what the thread runs or when. Reading, removing and holding do not; releasing a hold does.
fn decides_what_runs(call: &RemoteQueueCall) -> bool {
    match call {
        RemoteQueueCall::List(_) | RemoteQueueCall::Read(_) | RemoteQueueCall::Cancel(_) => false,
        RemoteQueueCall::Hold(args) => args.held == Some(false),
        _ => true,
    }
}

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
    let call = match RemoteQueueCall::decode(path, args.clone()) {
        Ok(call) => call,
        Err(message) => return Some(invalid_params(message)),
    };
    if decides_what_runs(&call)
        && let Err(refused) = scope_ceiling::refuse_other_machine(host, caller)
    {
        return Some(refused.into());
    }
    if ExtraWritePolicy::for_path(path).is_some()
        && let Err(res) = enforce_extra_write_approval(host, caller, path).await
    {
        return Some(res);
    }
    Some(crate::mcp::remote_dispatch::queue_remote(host, caller, &peer, path, args, write).await)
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
    if decides_what_runs(&call)
        && let Err(refused) = scope_ceiling::refuse_wider_thread(host, caller, &card)
    {
        return refused.into();
    }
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
    // The new text is the caller's, and the queued message then runs on the other thread's model.
    if matches!(call, RemoteQueueCall::Edit(_))
        && let Err(refusal) = host.admit_from_senders(&card.id, [&caller.thread_id])
    {
        return refusal.into();
    }
    let is_edit = matches!(call, RemoteQueueCall::Edit(_));
    let key = |k: &str| mcp_command_key(caller, path, k);
    let effect = queue_effect(host, &card, call, &key);
    if is_edit && !crate::cua::desk::is_inside_run(host, &caller.thread_id, &caller.run_id).await {
        return as_outside_edit(effect).await;
    }
    effect.await
}

pub(super) async fn handle_queue_hold(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    match serde_json::from_value::<QueueHoldArgs>(args) {
        Ok(args) => {
            let thread = args.thread_id.clone();
            queue_write(
                host,
                caller,
                "queue.hold",
                thread,
                RemoteQueueCall::Hold(args),
            )
            .await
        }
        Err(err) => invalid_params(err.to_string()),
    }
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
