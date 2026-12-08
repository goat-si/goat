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
//! workspace preparations still do (Defect C of #4182). The target thread keeps running. A task
//! child is not a watch: it reports to its parent when it ends, which `task.cancel` or
//! `thread.stop` end.
//!
//! An unwatch holds the launcher's wake admission lock ([RemoteDispatchService::wake_admission])
//! and then its caller fence through its write: a completed run-end wake checks again under the
//! same admission lock right before it is sent to the launcher's mailbox, so none is sent after
//! an unwatch answered, and the caller's run cannot end between the fence check and the write. A
//! wake sent before reaches the launcher when its actor takes it; the lock is never held while
//! the actor answers, so a busy launcher actor does not hold up an unwatch. The flag, the end of the
//! launcher's wait on the result and a held run end are saved in one write, so a restart never
//! finds an unwatched launch its launcher still waits on; a repeat unwatch ends a wait an older
//! state left behind.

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
    let dispatch = &host.inner.mesh.remote_dispatch();
    // Lock order: the wake admission lock first, then the caller's fence. A wake holding the
    // admission lock waits on the launcher's actor, which ends a run under that fence.
    let admission = dispatch.wake_admission(&caller.thread_id);
    let _admitted = admission.lock().await;
    let _fence = match fence_caller(host, caller).await {
        Ok(fence) => fence,
        Err(refusal) => return refusal,
    };
    dispatch
        .pause_point(&format!("unwatch-commit:{}", args.thread_id))
        .await;
    // Where the launcher's log stands now: a wait this unwatch ends is settled there.
    let settled_seq = host.inner.store.last_seq(&caller.thread_id).unwrap_or(0);
    let answer = match remote {
        Some(peer) => unwatch_remote(host, caller, &args.thread_id, &peer, settled_seq),
        None => unwatch_local(host, caller, &args.thread_id, settled_seq),
    };
    dispatch
        .pause_point(&format!("unwatch-saved:{}", args.thread_id))
        .await;
    answer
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

/// Ends `launcher`'s wait on the result of `correlation_id` at its log position `seq`, as
/// [RemoteDispatchService::settle_awaited] does, without saving. True when it was still waiting.
fn settle_wait(
    persisted: &mut PersistedState,
    correlation_id: &str,
    launcher: &ThreadId,
    seq: u64,
) -> bool {
    match persisted.awaited_results.get_mut(correlation_id) {
        Some(wait) if wait.settled_seq.is_none() && &wait.waiting_thread_id == launcher => {
            wait.settled_seq = Some(seq);
            true
        }
        _ => false,
    }
}

/// Drops the completed run end `target`'s watcher holds for later, without saving. The gate as
/// it was, when there was one.
fn drop_held(persisted: &mut PersistedState, target: &ThreadId) -> Option<CompletionGate> {
    let gate = persisted.completion_gates.get_mut(target.as_str())?;
    gate.held.as_ref()?;
    let before = gate.clone();
    gate.held = None;
    if gate.reported_runs.is_empty() {
        persisted.completion_gates.remove(target.as_str());
    }
    Some(before)
}

fn unwatch_local(host: &Host, caller: &Caller, target: &ThreadId, seq: u64) -> SurfaceResult {
    let dispatch = &host.inner.mesh.remote_dispatch();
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
    let was_on = binding.notify_on_completion;
    binding.notify_on_completion = false;
    let correlation_id = binding.correlation_id.clone();
    let persisted = &mut guard.persisted;
    let settled = settle_wait(persisted, &correlation_id, &caller.thread_id, seq);
    let held = drop_held(persisted, target);
    if (was_on || settled || held.is_some())
        && let Err(error) = dispatch.persist_checked(persisted)
    {
        if let Some(binding) = persisted.local_launches.get_mut(target.as_str()) {
            binding.notify_on_completion = was_on;
        }
        if settled && let Some(wait) = persisted.awaited_results.get_mut(&correlation_id) {
            wait.settled_seq = None;
        }
        if let Some(gate) = held {
            persisted
                .completion_gates
                .insert(target.as_str().to_owned(), gate);
        }
        return not_saved(&error);
    }
    SurfaceResult::ok(json!({
        "threadId": target,
        "removed": removed,
    }))
}

fn unwatch_remote(
    host: &Host,
    caller: &Caller,
    target: &ThreadId,
    peer: &str,
    seq: u64,
) -> SurfaceResult {
    let dispatch = &host.inner.mesh.remote_dispatch();
    let mut guard = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
    let persisted = &mut guard.persisted;
    let mine: Vec<String> = persisted
        .dispatched
        .values()
        .filter(|d| {
            d.origin_thread_id == caller.thread_id
                && d.remote_thread_id.as_ref() == Some(target)
                && (d.remote_peer_node_id == peer
                    || d.remote_peer_name == peer
                    || d.remote_device_id.as_deref() == Some(peer))
        })
        .map(|d| d.correlation_id.clone())
        .collect();
    if mine.is_empty() {
        return not_launcher(target, Some(peer));
    }
    // Dispatches whose completion wakes this call turns off, and waits it ends.
    let mut ended: Vec<String> = Vec::new();
    let mut settled: Vec<String> = Vec::new();
    for correlation_id in &mine {
        if let Some(d) = persisted.dispatched.get_mut(correlation_id)
            && completion_wakes(d.notify_on_completion, d.report_delivery)
        {
            d.notify_on_completion = false;
            persisted
                .unwatched_dispatches
                .insert(correlation_id.clone());
            ended.push(correlation_id.clone());
        }
        if settle_wait(persisted, correlation_id, &caller.thread_id, seq) {
            settled.push(correlation_id.clone());
        }
    }
    if !ended.is_empty() || !settled.is_empty() {
        persisted.prune_unwatched();
        if let Err(error) = dispatch.persist_checked(persisted) {
            for correlation_id in &ended {
                persisted.unwatched_dispatches.remove(correlation_id);
                if let Some(d) = persisted.dispatched.get_mut(correlation_id) {
                    d.notify_on_completion = true;
                }
            }
            for correlation_id in &settled {
                if let Some(wait) = persisted.awaited_results.get_mut(correlation_id) {
                    wait.settled_seq = None;
                }
            }
            return not_saved(&error);
        }
    }
    SurfaceResult::ok(json!({
        "threadId": target,
        "host": peer,
        "removed": !ended.is_empty(),
    }))
}
