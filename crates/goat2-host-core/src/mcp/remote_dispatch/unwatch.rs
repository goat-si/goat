//! `thread.unwatch`: a launcher stops the completion wakes of a thread it launched.
//!
//! A launch on this machine is followed by [spawn_local_completion_watcher] under its
//! [LocalLaunchBinding]; a launch on another machine reports its run ends back through
//! [handle_deliver_origin_report] under the [DispatchedThread] this machine kept. Both records
//! belong to the launching thread, and both live here, so unwatching needs no call to the other
//! machine and works while it is unreachable.
//!
//! Unwatching turns completion wakes off as a launch with `notifyOnCompletion: false` does: a
//! completed run end no longer wakes the launcher, while failed runs, questions and failed
//! workspace preparations still do (Defect C of #4182). The change is saved, so a restart keeps
//! it. The target thread keeps running. A task child is not a watch: it reports to its parent
//! when it ends, which `task.cancel` or `thread.stop` end.

use super::*;
use crate::api::ThreadUnwatchArgs;

/// The [crate::api::McpHost::thread_unwatch] effect.
pub(crate) async fn thread_unwatch(
    host: &Host,
    caller: &Caller,
    args: ThreadUnwatchArgs,
) -> SurfaceResult {
    if args.thread_id.as_str().trim().is_empty() {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "threadId must not be blank",
            false,
        );
    }
    let remote = match resolve_target_host(host, args.host.as_deref()) {
        Ok(remote) => remote,
        Err(refusal) => return refusal,
    };
    if let Err(refusal) = verify_caller_active(host, caller).await {
        return refusal;
    }
    host.inner
        .remote_dispatch
        .pause_point(&format!("unwatch-commit:{}", args.thread_id))
        .await;
    match remote {
        Some(peer) => unwatch_remote(host, caller, &args.thread_id, &peer).await,
        None => unwatch_local(host, caller, &args.thread_id).await,
    }
}

fn not_launcher(target: &ThreadId, on: Option<&str>) -> SurfaceResult {
    let place = on.map(|peer| format!(" on {peer}")).unwrap_or_default();
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "not_authorized",
        format!(
            "Only the thread that launched {target}{place} can stop its completion wakes, and this thread did not launch it."
        ),
        false,
    )
}

fn not_saved(error: &std::io::Error) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Internal,
        "internal",
        format!("could not save the unwatch: {error}"),
        true,
    )
}

async fn unwatch_local(host: &Host, caller: &Caller, target: &ThreadId) -> SurfaceResult {
    let dispatch = &host.inner.remote_dispatch;
    let (removed, correlation_id) = {
        let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(binding) = guard.persisted.local_launches.get_mut(target.as_str()) else {
            drop(guard);
            return match host.inner.store.card(target) {
                None => SurfaceResult::err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    format!("thread {target} not found"),
                    false,
                ),
                Some(card)
                    if card
                        .parent
                        .as_ref()
                        .is_some_and(|parent| parent.thread_id == caller.thread_id) =>
                {
                    SurfaceResult::err(
                        ErrorCode::FailedPrecondition,
                        "child_reports_to_parent",
                        format!(
                            "{target} is a child task of this thread: it reports to it when it ends, and thread.unwatch cannot stop that. End it with task.cancel or thread.stop."
                        ),
                        false,
                    )
                }
                Some(_) => not_launcher(target, None),
            };
        };
        if binding.launcher_thread_id != caller.thread_id {
            return not_launcher(target, None);
        }
        let removed = completion_wakes(binding.notify_on_completion, binding.report_delivery);
        let correlation_id = binding.correlation_id.clone();
        if binding.notify_on_completion {
            binding.notify_on_completion = false;
            if let Err(error) = dispatch.persist_checked(&guard.persisted) {
                if let Some(binding) = guard.persisted.local_launches.get_mut(target.as_str()) {
                    binding.notify_on_completion = true;
                }
                return not_saved(&error);
            }
        }
        (removed, correlation_id)
    };
    dispatch
        .pause_point(&format!("unwatch-saved:{target}"))
        .await;
    if removed {
        // The launcher no longer waits on this launch's result, and a completed run end the
        // watcher held for later is not sent.
        dispatch.settle_awaited(host, &correlation_id);
        if dispatch.completion_gate(target).held.is_some() {
            dispatch.set_held_completion(target, None);
        }
    }
    SurfaceResult::ok(json!({
        "threadId": target,
        "removed": removed,
    }))
}

async fn unwatch_remote(
    host: &Host,
    caller: &Caller,
    target: &ThreadId,
    peer: &str,
) -> SurfaceResult {
    let dispatch = &host.inner.remote_dispatch;
    // Correlations whose completion wakes this call turns off.
    let ended: Vec<String> = {
        let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        let persisted = &mut guard.persisted;
        let mut launched = false;
        let mut ended: Vec<String> = Vec::new();
        for d in persisted.dispatched.values_mut().filter(|d| {
            d.origin_thread_id == caller.thread_id
                && d.remote_thread_id.as_ref() == Some(target)
                && (d.remote_peer_node_id == peer
                    || d.remote_peer_name == peer
                    || d.remote_device_id.as_deref() == Some(peer))
        }) {
            launched = true;
            if completion_wakes(d.notify_on_completion, d.report_delivery) {
                d.notify_on_completion = false;
                ended.push(d.correlation_id.clone());
            }
        }
        if !launched {
            return not_launcher(target, Some(peer));
        }
        if !ended.is_empty() {
            persisted.unwatched_dispatches.extend(ended.iter().cloned());
            let dispatched = &persisted.dispatched;
            persisted
                .unwatched_dispatches
                .retain(|correlation_id| dispatched.contains_key(correlation_id));
            if let Err(error) = dispatch.persist_checked(&guard.persisted) {
                for correlation_id in &ended {
                    guard.persisted.unwatched_dispatches.remove(correlation_id);
                    if let Some(d) = guard.persisted.dispatched.get_mut(correlation_id) {
                        d.notify_on_completion = true;
                    }
                }
                return not_saved(&error);
            }
        }
        ended
    };
    dispatch
        .pause_point(&format!("unwatch-saved:{target}"))
        .await;
    for correlation_id in &ended {
        dispatch.settle_awaited(host, correlation_id);
    }
    SurfaceResult::ok(json!({
        "threadId": target,
        "host": peer,
        "removed": !ended.is_empty(),
    }))
}
