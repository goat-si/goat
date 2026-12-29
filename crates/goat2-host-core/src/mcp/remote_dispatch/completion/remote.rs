//! Remote origin completion watcher and wake delivery over Pen 2.

use goat2_host_mcp::launch_lines::read_missed;

use super::super::*;
use super::{
    NextWatcherBatch, completion_summary, initial_completion_seq, local_wake_backoff,
    recv_next_batch, run_outcome_status,
};

pub fn spawn_remote_completion_watcher(host: Host, binding: RemoteOriginBinding) {
    let thread_id = binding.thread_id.clone();
    let wakes_on_completion =
        completion_delivered(binding.notify_on_completion, binding.report_delivery);
    // Subscribe synchronously BEFORE returning so we never miss a fast completion.
    let dispatch = host.inner.mesh.remote_dispatch();
    let mut rx = dispatch.lines.watch(&thread_id);
    let initial_seq = initial_completion_seq(&host, &thread_id, binding.completion_seq);
    let watched_host = host.clone();
    let watched_tid = thread_id.clone();
    let handle = tokio::spawn(async move {
        let dispatch = watched_host.inner.mesh.remote_dispatch();
        let mut last_seq = initial_seq;
        let mut seen_runs: HashSet<RunId> = HashSet::new();
        // The first pass always reads from the saved position: it replays what a restart missed
        // and releases a run end held before it once the thread has gone idle.
        let mut catch_up = true;
        loop {
            let lines = if catch_up {
                catch_up = false;
                let store = &watched_host.inner.store;
                read_missed(store, &watched_tid, last_seq, &rx, local_wake_backoff).await
            } else {
                let wait = recheck_after(&watched_host, &watched_tid);
                match recv_next_batch(&mut rx, wait).await {
                    NextWatcherBatch::Lines(lines) => lines,
                    NextWatcherBatch::CatchUp => {
                        catch_up = true;
                        continue;
                    }
                    NextWatcherBatch::Closed => break,
                }
            };
            for line in lines {
                if line.seq <= last_seq {
                    continue;
                }
                last_seq = line.seq;
                let handled = match &line.event {
                    // The origin turned completion wakes off: a completed run end is not sent.
                    LogEvent::RunFinished(finished)
                        if !wakes_on_completion && finished.outcome == RunOutcome::Completed =>
                    {
                        true
                    }
                    LogEvent::RunFinished(finished)
                        if seen_runs.insert(finished.run_id.clone()) =>
                    {
                        if gate_run_end(&watched_host, &watched_tid, finished, line.seq).await
                            == RunEndDecision::Deliver
                        {
                            deliver_remote_run_completion(&watched_host, &binding, finished).await;
                        }
                        true
                    }
                    LogEvent::RequestOpened(request)
                        if watched_host
                            .follow(&watched_tid)
                            .limit_passes(request)
                            .await =>
                    {
                        true
                    }
                    LogEvent::RequestOpened(request) => {
                        deliver_remote_wake(
                            &watched_host,
                            &binding,
                            request.run_id.clone(),
                            OriginReportStatus::NeedsInput,
                            format!(
                                "Request {} needs input: {}",
                                request.request_id, request.summary
                            ),
                            Some(format!(
                                "question:{:x}",
                                Sha256::digest(request.request_id.as_str())
                            )),
                            Some((request.request_id.clone(), line.seq)),
                        )
                        .await;
                        true
                    }
                    // A failed workspace preparation ends no run (nothing reached the engine,
                    // `worktree::wiring::prepared_events`), so it is reported by itself, once per
                    // attempt. The watcher stays: a Retry that succeeds reports its run end after
                    // it (GOAT 1 PR #4031, `preparationAttempt`).
                    LogEvent::ItemCompleted(completed) => match &completed.item.body {
                        TurnItemBody::WorkspacePreparation {
                            error,
                            can_retry,
                            reason,
                            ..
                        } => {
                            deliver_remote_wake(
                                &watched_host,
                                &binding,
                                Some(completed.run_id.clone()),
                                OriginReportStatus::Failed,
                                preparation_failure_summary(error, *can_retry, reason.as_ref()),
                                Some(format!("preparation:{}", completed.run_id)),
                                None,
                            )
                            .await;
                            true
                        }
                        _ => false,
                    },
                    _ => false,
                };
                if handled {
                    dispatch.record_completion_handled(&watched_tid, line.seq);
                }
            }
            if let Some(held) = due_held_completion(&watched_host, &watched_tid, last_seq) {
                deliver_remote_run_completion(&watched_host, &binding, &held).await;
                dispatch.set_held_completion(&watched_tid, None);
            }
        }
    })
    .abort_handle();
    dispatch.register_watcher(thread_id, handle);
}

async fn deliver_remote_run_completion(
    host: &Host,
    binding: &RemoteOriginBinding,
    finished: &goat2_contracts::RunFinished,
) {
    let (status, summary) = match reported_result(host, &binding.thread_id, finished).await {
        Some(reported) => reported,
        None => (
            run_outcome_status(&finished.outcome),
            completion_summary(host, &binding.thread_id, finished).await,
        ),
    };
    deliver_remote_wake(
        host,
        binding,
        Some(finished.run_id.clone()),
        status,
        summary,
        None,
        None,
    )
    .await;
}

/// The result a worker recorded for `finished`'s run with `thread.report_result`, as the origin
/// receives it: the report wins over the last answer and the run's own outcome, as it does for a
/// local child (`actor::after_run`; GOAT 1 settles a remote run from the worker's report,
/// `apps/server/src/remoteReports/RemoteReportService.ts:767-800` @ 916b5ccc1).
async fn reported_result(
    host: &Host,
    thread_id: &ThreadId,
    finished: &goat2_contracts::RunFinished,
) -> Option<(OriginReportStatus, String)> {
    use goat2_contracts::ThreadReportOutcome;
    let store = host.inner.store.clone();
    let tid = thread_id.clone();
    let run_id = finished.run_id.clone();
    // The run's own report from the log: when a restart or a lag replays an older run end, the
    // fold already holds a later run's report (GOAT 1 keeps one per run,
    // `apps/server/src/threadResults/ThreadResultService.ts:172-177`).
    let report = tokio::task::spawn_blocking(move || {
        store.read_after(&tid, 0).ok().and_then(|lines| {
            lines.into_iter().rev().find_map(|line| match line.event {
                LogEvent::ThreadChanged(changed) => match changed.report {
                    Some(Some(report)) if report.run_id == run_id => Some(report),
                    _ => None,
                },
                _ => None,
            })
        })
    })
    .await
    .ok()
    .flatten()?;
    Some(match report.outcome {
        ThreadReportOutcome::Succeeded => (OriginReportStatus::Completed, report.summary),
        ThreadReportOutcome::Failed => (OriginReportStatus::Failed, report.summary),
        ThreadReportOutcome::Blocked => (
            OriginReportStatus::Failed,
            format!("blocked: {}", report.summary),
        ),
        ThreadReportOutcome::Cancelled => (
            OriginReportStatus::Failed,
            format!("cancelled: {}", report.summary),
        ),
        ThreadReportOutcome::Unknown(_) => return None,
    })
}

/// Where a watcher restored from a binding saved before `completionSeq` existed resumes: just
/// before the thread's last run end or failed preparation, so the one this start settled (or an
/// upgrade found unreported) is delivered; the receiver skips a wake it already has by its key.
/// Older ones were handled by the previous process. None: nothing to report, start at the end.
pub(in crate::mcp::remote_dispatch) fn legacy_resume_seq(
    host: &Host,
    thread_id: &ThreadId,
) -> Option<u64> {
    let lines = host.inner.store.read_after(thread_id, 0).ok()?;
    lines.iter().rev().find_map(|line| {
        let reportable = match &line.event {
            LogEvent::RunFinished(_) => true,
            LogEvent::ItemCompleted(completed) => {
                matches!(
                    completed.item.body,
                    TurnItemBody::WorkspacePreparation { .. }
                )
            }
            _ => false,
        };
        reportable.then_some(line.seq.saturating_sub(1))
    })
}

async fn deliver_remote_wake(
    host: &Host,
    binding: &RemoteOriginBinding,
    run_id: Option<RunId>,
    status: OriginReportStatus,
    summary: String,
    idempotency_key: Option<String>,
    pending_request: Option<(goat2_contracts::RequestId, u64)>,
) {
    let deadline = tokio::time::Instant::now() + COMPLETION_WAKE_DEADLINE;
    let mut attempt = 0usize;
    loop {
        let pending_error = if let Some((request_id, after)) = &pending_request {
            let store = host.inner.store.clone();
            let thread_id = binding.thread_id.clone();
            let after = *after;
            match tokio::task::spawn_blocking(move || store.read_after(&thread_id, after)).await {
                Ok(Ok(lines))
                    if lines.iter().any(|line| {
                        matches!(
                            &line.event,
                            LogEvent::RequestResolved(resolved) if &resolved.request_id == request_id
                        )
                    }) =>
                {
                    return;
                }
                Ok(Ok(_)) => None,
                Ok(Err(error)) => Some(format!("cannot check pending request: {error}")),
                Err(error) => Some(format!("cannot check pending request: {error}")),
            }
        } else {
            None
        };
        let body = PeerRpcBody::DeliverOriginReport {
            correlation_id: binding.correlation_id.clone(),
            remote_thread_id: binding.thread_id.clone(),
            run_id: run_id.clone(),
            sequence: None,
            status,
            summary: summary.clone(),
            source: OriginReportSource::Runtime,
            idempotency_key: idempotency_key.clone(),
            grant: None,
            attachments: Vec::new(),
        };
        // The origin answering with a non-retryable refusal is final. Anything else (offline,
        // unknown while Pen reconnects, busy, timed out) is transient until the deadline.
        let failure = if let Some(error) = pending_error {
            error
        } else {
            match call_peer_rpc(
                host.inner.mesh.remote_dispatch(),
                &binding.origin_peer_node_id,
                body,
                // The host reports what it observed of a run: no bot's write.
                BrainStamp::NotGated,
            )
            .await
            {
                Ok((resp, _, _)) if resp.ok => return,
                Ok((resp, _, _)) if resp.error.as_ref().is_none_or(|e| !e.retryable) => {
                    tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch",
                        thread = %binding.thread_id,
                        origin_peer = %binding.origin_peer_node_id,
                        error = ?resp.error,
                        "origin peer refused remote completion wake"
                    );
                    return;
                }
                Ok((resp, _, _)) => format!("{:?}", resp.error),
                Err(err) => format!("{err:?}"),
            }
        };
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch",
                thread = %binding.thread_id,
                origin_peer = %binding.origin_peer_node_id,
                error = %failure,
                "gave up delivering remote wake after 24 h"
            );
            return;
        }
        let delay = COMPLETION_WAKE_RETRY_BACKOFFS
            .get(attempt)
            .copied()
            .unwrap_or(COMPLETION_WAKE_RETRY_MAX);
        attempt = attempt.saturating_add(1);
        tracing::debug!(target: "goat2_host_core::mcp::remote_dispatch",
            thread = %binding.thread_id,
            origin_peer = %binding.origin_peer_node_id,
            error = %failure,
            ?delay,
            "remote completion wake not delivered yet; retrying"
        );
        tokio::time::sleep(delay).await;
    }
}
