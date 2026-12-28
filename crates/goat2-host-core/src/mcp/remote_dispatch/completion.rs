//! Completion watchers and wakes for launched threads, and caller fences.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;
use crate::core::actor::board_wake;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use goat2_host_ports::thread_rules::ChildResult;

pub fn spawn_remote_completion_watcher(host: Host, binding: RemoteOriginBinding) {
    let thread_id = binding.thread_id.clone();
    let wakes_on_completion =
        completion_delivered(binding.notify_on_completion, binding.report_delivery);
    // Subscribe synchronously BEFORE returning so we never miss a fast completion.
    let (mut rx, _) = host.watch_thread(&thread_id);
    let now_seq = host.inner.store.last_seq(&thread_id).unwrap_or(0);
    // A new binding starts at the log's end; a restored one resumes where delivery last stood, so
    // a completion that finished while the origin was unreachable (or this host was down) is
    // delivered again.
    let initial_seq = match binding.completion_seq {
        Some(done) => done.min(now_seq),
        None => {
            host.inner
                .mesh
                .remote_dispatch()
                .record_completion_handled(&thread_id, now_seq);
            now_seq
        }
    };
    let watched_host = host.clone();
    let watched_tid = thread_id.clone();
    let handle = tokio::spawn(async move {
        let mut last_seq = initial_seq;
        let mut seen_runs: HashSet<RunId> = HashSet::new();
        // The first pass always reads from the saved position: it replays what a restart missed
        // and releases a run end held before it once the thread has gone idle.
        let mut catch_up = true;
        loop {
            let lines = if catch_up {
                catch_up = false;
                let store = watched_host.inner.store.clone();
                let tid = watched_tid.clone();
                let after = last_seq;
                match tokio::task::spawn_blocking(move || store.read_after(&tid, after)).await {
                    Ok(Ok(lines)) => lines,
                    _ => Vec::new(),
                }
            } else {
                let wait = recheck_after(&watched_host, &watched_tid);
                match tokio::time::timeout(wait, rx.recv()).await {
                    // No line for a while: check a held run end below.
                    Err(_) => Vec::new(),
                    Ok(Ok(ThreadLive::Line(line))) => vec![Arc::unwrap_or_clone(line)],
                    Ok(Ok(_)) => continue,
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                        catch_up = true;
                        continue;
                    }
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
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
                    watched_host
                        .inner
                        .mesh
                        .remote_dispatch()
                        .record_completion_handled(&watched_tid, line.seq);
                }
            }
            if let Some(held) = due_held_completion(&watched_host, &watched_tid, last_seq) {
                deliver_remote_run_completion(&watched_host, &binding, &held).await;
                watched_host
                    .inner
                    .mesh
                    .remote_dispatch()
                    .set_held_completion(&watched_tid, None);
            }
        }
    })
    .abort_handle();
    host.inner
        .mesh
        .remote_dispatch()
        .register_watcher(thread_id, handle);
}

pub(super) async fn deliver_remote_run_completion(
    host: &Host,
    binding: &RemoteOriginBinding,
    finished: &goat2_contracts::RunFinished,
) {
    let (status, summary) = match reported_result(host, &binding.thread_id, finished).await {
        Some(reported) => reported,
        None => (
            match finished.outcome {
                RunOutcome::Completed => OriginReportStatus::Completed,
                _ => OriginReportStatus::Failed,
            },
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
pub(super) async fn reported_result(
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
pub(super) fn legacy_resume_seq(host: &Host, thread_id: &ThreadId) -> Option<u64> {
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

pub(super) async fn deliver_remote_wake(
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
                Ok(Ok(lines)) if lines.iter().any(|line| matches!(&line.event, LogEvent::RequestResolved(resolved) if &resolved.request_id == request_id)) => return,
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

/// Backoff schedule when a local launcher refuses a GOAT-observed wake (Audit #6 P1-4), stopping
/// 10 Hz catch-up/recheck spin while still retrying transient refusals promptly.
const LOCAL_WAKE_REFUSAL_BACKOFFS: [Duration; 6] = [
    Duration::from_millis(250),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

fn local_wake_backoff(attempt: usize) -> Duration {
    LOCAL_WAKE_REFUSAL_BACKOFFS
        .get(attempt)
        .copied()
        .unwrap_or(COMPLETION_WAKE_RETRY_MAX)
}

/// Test-only hook allowing `completion_gate` tests to deterministically inject a `Refusal` on
/// `deliver_local_wake` per watched thread (isolated across parallel tests).
#[cfg(test)]
pub(super) type LocalWakeTestHook =
    Arc<dyn Fn(&ThreadId, &str) -> Option<crate::api::Refusal> + Send + Sync>;

#[cfg(test)]
static LOCAL_WAKE_TEST_HOOKS: std::sync::LazyLock<
    std::sync::Mutex<HashMap<ThreadId, LocalWakeTestHook>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

#[cfg(test)]
pub(super) struct LocalWakeTestHookGuard(ThreadId);

#[cfg(test)]
impl Drop for LocalWakeTestHookGuard {
    fn drop(&mut self) {
        LOCAL_WAKE_TEST_HOOKS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.0);
    }
}

#[cfg(test)]
pub(super) fn set_local_wake_test_hook(
    thread_id: ThreadId,
    hook: LocalWakeTestHook,
) -> LocalWakeTestHookGuard {
    LOCAL_WAKE_TEST_HOOKS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(thread_id.clone(), hook);
    LocalWakeTestHookGuard(thread_id)
}

/// Outcome of attempting to deliver one GOAT-observed local wake to a launcher thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalWakeOutcome {
    /// Delivered now, already deduped in launcher log, unwatched/dropped, routed to board,
    /// answered by a live `thread.wait`, or launcher is gone (`ThreadNotFound` / missing card).
    Settled,
    /// Permanently refused by the launcher: quarantine this entry so `completion_seq` never
    /// freezes forever and `gate.held` does not spin-retry.
    PermanentRefusal,
    /// Transient refusal (actor stopping on shutdown, fenced thread, brain fence, passing TUI
    /// hold, disk stall): keep `last_seq` and `completion_seq` before this entry and retry after
    /// exponential backoff.
    TransientRefusal,
}

pub(super) fn classify_local_wake_refusal(
    refusal: &crate::api::Refusal,
    launcher_gone: bool,
) -> LocalWakeOutcome {
    use crate::api::Reason;
    if launcher_gone || refusal.code == Reason::ThreadNotFound {
        return LocalWakeOutcome::Settled;
    }
    let transient = matches!(
        refusal.code,
        Reason::Internal
            | Reason::RestartRequired
            | Reason::BrainFenced
            | Reason::NotAvailable
            | Reason::WorkspaceNotResponding
            | Reason::HandoffPending
    ) || (refusal.code == Reason::NotAllowed && refusal.passing);
    if transient {
        LocalWakeOutcome::TransientRefusal
    } else {
        LocalWakeOutcome::PermanentRefusal
    }
}

pub fn spawn_local_completion_watcher(
    host: Host,
    thread_id: ThreadId,
    launcher_thread_id: ThreadId,
    correlation_id: String,
    wakes_on_completion: bool,
    completion_seq: Option<u64>,
) {
    let (mut rx, _) = host.watch_thread(&thread_id);
    let now_seq = host.inner.store.last_seq(&thread_id).unwrap_or(0);
    // As for a remote origin: a new binding starts at the log's end, a restored one resumes where
    // delivery last stood, so a run that ended while this host stopped still wakes the launcher.
    let initial_seq = match completion_seq {
        Some(done) => done.min(now_seq),
        None => {
            host.inner
                .mesh
                .remote_dispatch()
                .record_completion_handled(&thread_id, now_seq);
            now_seq
        }
    };
    let watched = thread_id.clone();
    let watched_host = host.clone();
    let handle = tokio::spawn(async move {
        let mut last_seq = initial_seq;
        let mut seen_runs: HashSet<RunId> = HashSet::new();
        // As for a remote origin: the first pass reads from the saved position.
        let mut catch_up = true;
        let mut catch_up_retry_at: Option<tokio::time::Instant> = None;
        let mut catch_up_attempts = 0usize;
        let mut held_retry_at: Option<tokio::time::Instant> = None;
        let mut held_attempts = 0usize;
        loop {
            let lines = if catch_up {
                if let Some(at) = catch_up_retry_at.take() {
                    let sleep = tokio::time::sleep_until(at);
                    tokio::pin!(sleep);
                    loop {
                        tokio::select! {
                            _ = &mut sleep => break,
                            recv = rx.recv() => match recv {
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            }
                        }
                    }
                }
                catch_up = false;
                let store = watched_host.inner.store.clone();
                let tid = watched.clone();
                let after = last_seq;
                match tokio::task::spawn_blocking(move || store.read_after(&tid, after)).await {
                    Ok(Ok(lines)) => lines,
                    _ => Vec::new(),
                }
            } else {
                let wait = match held_retry_at {
                    Some(at) => at.saturating_duration_since(tokio::time::Instant::now()),
                    None => recheck_after(&watched_host, &watched),
                };
                match tokio::time::timeout(wait, rx.recv()).await {
                    // No line for a while: check a held run end below.
                    Err(_) => Vec::new(),
                    Ok(Ok(ThreadLive::Line(line))) => vec![Arc::unwrap_or_clone(line)],
                    Ok(Ok(_)) => continue,
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                        catch_up = true;
                        continue;
                    }
                    Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                }
            };
            let mut iter = lines.into_iter().peekable();
            while let Some(line) = iter.next() {
                if line.seq <= last_seq {
                    continue;
                }
                let mut completed_run: Option<RunId> = None;
                let outcome = match &line.event {
                    // The launcher turned completion wakes off, at the launch or later with
                    // `thread.unwatch`: a completed run end is not sent.
                    LogEvent::RunFinished(finished)
                        if finished.outcome == RunOutcome::Completed
                            && (!wakes_on_completion
                                || watched_host
                                    .inner
                                    .mesh
                                    .remote_dispatch()
                                    .local_launch_unwatched(&watched)) =>
                    {
                        completed_run = Some(finished.run_id.clone());
                        LocalWakeOutcome::Settled
                    }
                    LogEvent::RunFinished(finished) if !seen_runs.contains(&finished.run_id) => {
                        completed_run = Some(finished.run_id.clone());
                        match gate_run_end(&watched_host, &watched, finished, line.seq).await {
                            RunEndDecision::Deliver => {
                                deliver_local_run_completion(
                                    &watched_host,
                                    &watched,
                                    &launcher_thread_id,
                                    &correlation_id,
                                    finished,
                                )
                                .await
                            }
                            RunEndDecision::Hold => {
                                held_retry_at = None;
                                held_attempts = 0;
                                LocalWakeOutcome::Settled
                            }
                            RunEndDecision::Settled => LocalWakeOutcome::Settled,
                        }
                    }
                    // A question wakes the launcher at once, as it wakes a remote origin.
                    LogEvent::RequestOpened(request) => {
                        deliver_local_question(
                            &watched_host,
                            &watched,
                            &launcher_thread_id,
                            &correlation_id,
                            request,
                        )
                        .await
                    }
                    // A failed workspace preparation ends no run, so it wakes the launcher by
                    // itself, once per attempt, as it wakes a remote origin.
                    LogEvent::ItemCompleted(completed) => match &completed.item.body {
                        TurnItemBody::WorkspacePreparation {
                            error,
                            can_retry,
                            reason,
                            ..
                        } => {
                            deliver_local_wake(
                                &watched_host,
                                &watched,
                                &launcher_thread_id,
                                &correlation_id,
                                OriginReportStatus::Failed,
                                &preparation_failure_summary(error, *can_retry, reason.as_ref()),
                                format!("local-preparation:{correlation_id}:{}", completed.run_id),
                                None,
                                Some(&completed.run_id),
                            )
                            .await
                        }
                        _ => {
                            last_seq = line.seq;
                            continue;
                        }
                    },
                    _ => {
                        last_seq = line.seq;
                        continue;
                    }
                };
                match outcome {
                    LocalWakeOutcome::Settled => {
                        if let Some(run_id) = completed_run {
                            seen_runs.insert(run_id);
                        }
                        last_seq = line.seq;
                        catch_up_attempts = 0;
                        watched_host
                            .inner
                            .mesh
                            .remote_dispatch()
                            .record_completion_handled(&watched, line.seq);
                    }
                    LocalWakeOutcome::PermanentRefusal => {
                        // Quarantine this permanently refused entry: advance `last_seq` and
                        // `completion_seq` so subsequent completions are never blocked forever.
                        if let Some(run_id) = completed_run {
                            seen_runs.insert(run_id);
                        }
                        last_seq = line.seq;
                        watched_host
                            .inner
                            .mesh
                            .remote_dispatch()
                            .record_completion_handled(&watched, line.seq);
                        let delay = local_wake_backoff(catch_up_attempts);
                        catch_up_attempts = catch_up_attempts.saturating_add(1);
                        if iter.peek().is_some() {
                            catch_up = true;
                            catch_up_retry_at = Some(tokio::time::Instant::now() + delay);
                            break;
                        }
                    }
                    LocalWakeOutcome::TransientRefusal => {
                        // Leave `last_seq`, `seen_runs`, and `completion_seq` untouched so this
                        // entry is retried after exponential backoff (or on the next host start).
                        let delay = local_wake_backoff(catch_up_attempts);
                        catch_up_attempts = catch_up_attempts.saturating_add(1);
                        catch_up = true;
                        catch_up_retry_at = Some(tokio::time::Instant::now() + delay);
                        break;
                    }
                }
            }
            if !catch_up && held_retry_at.is_none_or(|at| tokio::time::Instant::now() >= at) {
                if let Some(held) = due_held_completion(&watched_host, &watched, last_seq) {
                    let clear_held = if watched_host
                        .inner
                        .mesh
                        .remote_dispatch()
                        .local_launch_unwatched(&watched)
                    {
                        true
                    } else {
                        match deliver_local_run_completion(
                            &watched_host,
                            &watched,
                            &launcher_thread_id,
                            &correlation_id,
                            &held,
                        )
                        .await
                        {
                            LocalWakeOutcome::Settled | LocalWakeOutcome::PermanentRefusal => true,
                            LocalWakeOutcome::TransientRefusal => {
                                let delay = local_wake_backoff(held_attempts);
                                held_attempts = held_attempts.saturating_add(1);
                                held_retry_at = Some(tokio::time::Instant::now() + delay);
                                false
                            }
                        }
                    };
                    if clear_held {
                        // Sent, permanently refused (quarantined), or unwatched since it was held.
                        held_retry_at = None;
                        held_attempts = 0;
                        watched_host
                            .inner
                            .mesh
                            .remote_dispatch()
                            .set_held_completion(&watched, None);
                    }
                } else if held_retry_at.is_some() {
                    // The held completion was cleared externally or is no longer due; disarm
                    // the retry deadline so the watcher never spins at `Duration::ZERO`.
                    held_retry_at = None;
                    held_attempts = 0;
                }
            }
        }
    })
    .abort_handle();
    host.inner
        .mesh
        .remote_dispatch()
        .register_watcher(thread_id, handle);
}

/// Wakes the launcher with `finished`'s run end.
pub(super) async fn deliver_local_run_completion(
    host: &Host,
    thread_id: &ThreadId,
    launcher_thread_id: &ThreadId,
    correlation_id: &str,
    finished: &goat2_contracts::RunFinished,
) -> LocalWakeOutcome {
    // Owner rule (2026-11-28): if a live `thread.wait` already received this run's outcome,
    // skip emitting a duplicate completion wake input to the launcher.
    if host
        .inner
        .mesh
        .remote_dispatch()
        .was_local_run_wait_delivered(host, thread_id, &finished.run_id)
        .await
    {
        // The launcher has this launch's result through its wait.
        host.inner
            .mesh
            .remote_dispatch()
            .settle_awaited(host, correlation_id);
        return LocalWakeOutcome::Settled;
    }
    let status = match finished.outcome {
        RunOutcome::Completed => OriginReportStatus::Completed,
        _ => OriginReportStatus::Failed,
    };
    let summary = completion_summary(host, thread_id, finished).await;
    // P0-01: a completed run the launcher's board takes is posted there instead of waking it.
    let run = Some(finished.run_id.as_str());
    let result = ChildResult::completed(launcher_thread_id, thread_id, &summary, run);
    if status == OriginReportStatus::Completed && board_wake::route(host, result, false).await {
        (host.inner.mesh.remote_dispatch()).settle_awaited(host, correlation_id);
        return LocalWakeOutcome::Settled;
    }
    let client_request_id = format!("local-complete:{correlation_id}:{}", finished.run_id);
    host.inner
        .mesh
        .remote_dispatch()
        .pause_point(&format!("local-complete-admit:{correlation_id}"))
        .await;
    let outcome = deliver_local_wake(
        host,
        thread_id,
        launcher_thread_id,
        correlation_id,
        status,
        &summary,
        client_request_id,
        None,
        Some(&finished.run_id),
    )
    .await;
    if matches!(
        outcome,
        LocalWakeOutcome::Settled | LocalWakeOutcome::PermanentRefusal
    ) {
        // The launcher has this launch's result (or permanently refused it and never will):
        // its own run end no longer waits on it.
        host.inner
            .mesh
            .remote_dispatch()
            .settle_awaited(host, correlation_id);
    }
    outcome
}

/// Wakes the launcher with a question the launched thread opened, while it is still open.
pub(super) async fn deliver_local_question(
    host: &Host,
    thread_id: &ThreadId,
    launcher_thread_id: &ThreadId,
    correlation_id: &str,
    request: &goat2_contracts::RequestOpened,
) -> LocalWakeOutcome {
    if !host.follow(thread_id).needs_person(request).await {
        return LocalWakeOutcome::Settled;
    }
    let (summary, client_request_id, legacy_dedupe_key) = local_question(correlation_id, request);
    deliver_local_wake(
        host,
        thread_id,
        launcher_thread_id,
        correlation_id,
        OriginReportStatus::NeedsInput,
        &summary,
        client_request_id,
        legacy_dedupe_key.as_deref(),
        request.run_id.as_ref(),
    )
    .await
}

/// Appends one GOAT-observed wake to the launcher.
#[expect(
    clippy::too_many_arguments,
    reason = "carries the local wake fields plus authenticated source run provenance"
)]
pub(super) async fn deliver_local_wake(
    host: &Host,
    thread_id: &ThreadId,
    launcher_thread_id: &ThreadId,
    correlation_id: &str,
    status: OriginReportStatus,
    summary: &str,
    client_request_id: String,
    legacy_dedupe_key: Option<&str>,
    source_run_id: Option<&RunId>,
) -> LocalWakeOutcome {
    let local_label = crate::api::WsHost::this_machine(host)
        .map(|m| m.name)
        .unwrap_or_else(|| "local".to_owned());
    // A restart resumes delivery from the last handled seq; a wake the launcher already took
    // before the process stopped is not appended twice.
    let store = host.inner.store.clone();
    let launcher = launcher_thread_id.clone();
    let key = client_request_id.clone();
    let legacy_key = legacy_dedupe_key.map(str::to_owned);
    if let Ok(Ok(true)) = tokio::task::spawn_blocking(move || {
        store.read_after(&launcher, 0).map(|lines| {
            lines.iter().any(|l| match &l.event {
                LogEvent::InputAccepted(i) => {
                    i.client_request_id == key
                        || legacy_key
                            .as_deref()
                            .is_some_and(|legacy| i.client_request_id == legacy)
                }
                _ => false,
            })
        })
    })
    .await
    {
        return LocalWakeOutcome::Settled;
    }
    let summary = host.relayed_text(launcher_thread_id, thread_id, summary.to_owned());
    if summary == crate::core::workspace_relay::WITHHELD {
        host.note_withheld(launcher_thread_id, &client_request_id);
    }
    let framed = frame_remote_report_block(
        &local_label,
        correlation_id,
        thread_id.as_str(),
        None,
        status,
        &summary,
        OriginReportSource::Runtime,
    );
    let wake = NewInput {
        from: InputSource::Child {
            thread_id: thread_id.clone(),
        },
        ..NewInput::system(framed, client_request_id)
    };
    if let Some(run_id) = source_run_id {
        host.inner.screen.record_pending_dispatched_input(
            launcher_thread_id,
            &wake.client_request_id,
            thread_id,
            run_id,
            host.store().last_seq(thread_id),
        );
    }
    // Every wake is admitted under the launcher's wake admission lock and checked there, right
    // before it is enqueued: once `thread.unwatch` answered, no completed run end reaches the
    // launcher, and once a detach did, nothing does.
    let dispatch = host.inner.mesh.remote_dispatch();
    let admission = dispatch.wake_admission(launcher_thread_id);
    let admitted = admission.lock().await;
    if dispatch.local_wake_dropped(thread_id, status == OriginReportStatus::Completed) {
        return LocalWakeOutcome::Settled;
    }
    host.inner
        .mesh
        .remote_dispatch()
        .pause_point(&format!("local-complete-enqueue:{correlation_id}"))
        .await;
    // Only the decision and the send to the launcher's mailbox hold the admission lock: the
    // actor's answer is awaited after it, so an unwatch never waits on a busy launcher actor.
    #[cfg(test)]
    let injected_refusal = LOCAL_WAKE_TEST_HOOKS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(thread_id)
        .cloned()
        .and_then(|hook| hook(thread_id, &wake.client_request_id));
    #[cfg(test)]
    let answer = if let Some(refusal) = injected_refusal {
        drop(admitted);
        Err(refusal)
    } else {
        let sent = crate::core::commands::ask_send(
            host,
            launcher_thread_id,
            |tx| Msg::Wake(wake, tx),
            |_| {},
        );
        drop(admitted);
        match sent {
            Ok(reply) => reply.await,
            Err(refusal) => Err(refusal),
        }
    };
    #[cfg(not(test))]
    let answer = {
        let sent = crate::core::commands::ask_send(
            host,
            launcher_thread_id,
            |tx| Msg::Wake(wake, tx),
            |_| {},
        );
        drop(admitted);
        match sent {
            Ok(reply) => reply.await,
            Err(refusal) => Err(refusal),
        }
    };
    match answer {
        Ok(_) => LocalWakeOutcome::Settled,
        Err(refusal) => {
            let gone = host.inner.store.card(launcher_thread_id).is_none();
            let outcome = classify_local_wake_refusal(&refusal, gone);
            tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch",
                thread = %thread_id,
                launcher = %launcher_thread_id,
                gone,
                permanent = outcome == LocalWakeOutcome::PermanentRefusal,
                code = ?refusal.code,
                reason = %refusal.message,
                "launcher did not take the GOAT-observed wake"
            );
            outcome
        }
    }
}

pub fn active_project_roots(host: &Host) -> Vec<String> {
    host.watch_projects()
        .map(|rx| {
            goat2_host_ports::mcp::remote_dispatch::collect_active_project_roots(&rx.borrow())
        })
        .unwrap_or_default()
}

pub(super) async fn completion_summary(
    host: &Host,
    thread_id: &ThreadId,
    finished: &goat2_contracts::RunFinished,
) -> String {
    let store = host.inner.store.clone();
    let tid = thread_id.clone();
    let run_id = finished.run_id.clone();
    let scanned = tokio::task::spawn_blocking(move || {
        store.read_after(&tid, 0).ok().map(|lines| {
            goat2_host_ports::mcp::remote_dispatch::scan_run_completion_items(lines, &run_id)
        })
    })
    .await
    .ok()
    .flatten();
    let (answer, notice, item_count) = scanned.unwrap_or((None, None, 0));
    let card = answer
        .is_none()
        .then(|| host.inner.store.card(thread_id))
        .flatten();
    let cwd_note = card.as_ref().map(|c| {
        let roots = active_project_roots(host);
        goat2_host_ports::mcp::remote_dispatch::format_remote_cwd_context(c.resolved_cwd(), &roots)
    });
    let excerpt = card.map(|c| c.latest_answer_excerpt);
    goat2_host_ports::mcp::remote_dispatch::format_remote_completion_summary(
        finished, answer, notice, item_count, excerpt, cwd_note,
    )
}

// ------------------------------------------------------------------ Helpers

pub async fn fence_caller(
    host: &Host,
    caller: &Caller,
) -> Result<tokio::sync::OwnedMutexGuard<()>, SurfaceResult> {
    host.fence(caller).await.map_err(|e| *e)
}

/// Check caller run liveness under `fence_lock` and immediately release the lock before any remote
/// network RPC, avoiding actor freeze or cross-peer AB-BA deadlock (P0-1).
pub async fn verify_caller_active(host: &Host, caller: &Caller) -> Result<(), SurfaceResult> {
    let _guard = fence_caller(host, caller).await?;
    Ok(())
}

/// The runtime mode a remote send carries as its ceiling: an outside client's token ceiling (none
/// for a read-only token, which may not send), else the calling thread's current mode.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub fn remote_send_ceiling(host: &Host, caller: &Caller) -> Result<RuntimeMode, SurfaceResult> {
    if let Some(client) = goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller) {
        return client.runtime_mode_ceiling().ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This tool changes the environment, and this MCP client was approved for read-only access.",
                false,
            )
        });
    }
    host.inner
        .store
        .card(&caller.thread_id)
        .map(|card| card.engine.runtime_mode)
        .ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                "caller thread not found",
                false,
            )
        })
}

pub fn status_json(host: &Host, card: ThreadCard) -> Value {
    let card = host.inner.with_fence(card);
    let rt = host.runtime_of(&card.id);
    let phase = match card.status {
        ThreadStatus::Idle => "idle",
        ThreadStatus::Queued => "queued",
        ThreadStatus::Running => "running",
        ThreadStatus::NeedsYou => "waiting_input",
        ThreadStatus::Failed => "failed",
        ThreadStatus::Unknown(_) => "idle",
    };
    let mut out = json!({
        "threadId": card.id,
        "title": card.title,
        "phase": phase,
        "status": card.status,
        "busy": rt.as_ref().is_some_and(|r| r.busy),
        "activeRunId": rt.as_ref().and_then(|r| r.active_run.clone()),
        "needsYou": card.needs_you,
        "lastActivityAt": card.updated_at,
        "lastExcerpt": card.latest_answer_excerpt,
        "link": format!("[{}](goat-thread://v1/{})", card.title, card.id),
    });
    if let Some(fenced) = &card.fenced {
        out["fenced"] = json!(fenced);
    }
    if let Some(wait) = &card.provider_wait {
        out["providerWait"] = json!(wait);
    }
    out
}
