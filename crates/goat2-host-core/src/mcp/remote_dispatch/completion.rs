//! Completion watchers and wakes for launched threads, and caller fences.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 5); items keep their `remote_dispatch::` paths.

use super::*;
use crate::core::actor::board_wake;
use goat2_host_ports::thread_rules::ChildResult;

pub(super) fn spawn_remote_completion_watcher(host: Host, binding: RemoteOriginBinding) {
    let thread_id = binding.thread_id.clone();
    let wakes_on_completion =
        completion_wakes(binding.notify_on_completion, binding.report_delivery);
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

/// What the origin reads when a delegated task's workspace preparation failed on this machine: the
/// reason (`folder_io_error` for a stalled volume, #4106), the error and whether Retry can help.
pub(super) fn preparation_failure_summary(
    error: &str,
    can_retry: bool,
    reason: Option<&goat2_contracts::PreparationFailureReason>,
) -> String {
    let failed = match reason {
        Some(reason) => format!(
            "Workspace preparation failed ({}): {error}",
            reason.as_str()
        ),
        None => format!("Workspace preparation failed: {error}"),
    };
    if can_retry {
        format!(
            "{failed}\nNothing was sent to the agent. Retry on this machine prepares it again and runs the same task; its run end is reported then."
        )
    } else {
        format!("{failed}\nNothing was sent to the agent, and this preparation cannot be retried.")
    }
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
        // Once a wake was not taken, the saved position stays before it for the rest of this
        // process: later run ends are still delivered, and the next start replays from there
        // (wakes the launcher already has are skipped by their key).
        let mut position_held = false;
        loop {
            let lines = if catch_up {
                catch_up = false;
                let store = watched_host.inner.store.clone();
                let tid = watched.clone();
                let after = last_seq;
                match tokio::task::spawn_blocking(move || store.read_after(&tid, after)).await {
                    Ok(Ok(lines)) => lines,
                    _ => Vec::new(),
                }
            } else {
                let wait = recheck_after(&watched_host, &watched);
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
                let delivered = match &line.event {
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
                        true
                    }
                    LogEvent::RunFinished(finished)
                        if seen_runs.insert(finished.run_id.clone()) =>
                    {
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
                            RunEndDecision::Hold | RunEndDecision::Settled => true,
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
                        _ => continue,
                    },
                    _ => continue,
                };
                position_held |= !delivered;
                if !position_held {
                    watched_host
                        .inner
                        .mesh
                        .remote_dispatch()
                        .record_completion_handled(&watched, line.seq);
                }
            }
            if let Some(held) = due_held_completion(&watched_host, &watched, last_seq)
                && (watched_host
                    .inner
                    .mesh
                    .remote_dispatch()
                    .local_launch_unwatched(&watched)
                    || deliver_local_run_completion(
                        &watched_host,
                        &watched,
                        &launcher_thread_id,
                        &correlation_id,
                        &held,
                    )
                    .await)
            {
                // Sent, or the launcher unwatched the thread since it was held: drop it.
                watched_host
                    .inner
                    .mesh
                    .remote_dispatch()
                    .set_held_completion(&watched, None);
            }
        }
    })
    .abort_handle();
    host.inner
        .mesh
        .remote_dispatch()
        .register_watcher(thread_id, handle);
}

/// Wakes the launcher with `finished`'s run end. True when that is settled: woken now or before,
/// answered by a live `thread.wait`, or the launcher is gone. False when the wake was not taken
/// (the host is stopping, the launcher refused): the position stays, so the next start retries.
pub(super) async fn deliver_local_run_completion(
    host: &Host,
    thread_id: &ThreadId,
    launcher_thread_id: &ThreadId,
    correlation_id: &str,
    finished: &goat2_contracts::RunFinished,
) -> bool {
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
        return true;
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
        return true;
    }
    let client_request_id = format!("local-complete:{correlation_id}:{}", finished.run_id);
    host.inner
        .mesh
        .remote_dispatch()
        .pause_point(&format!("local-complete-admit:{correlation_id}"))
        .await;
    let settled = deliver_local_wake(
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
    if settled {
        // The launcher has this launch's result: its own run end no longer waits on it.
        host.inner
            .mesh
            .remote_dispatch()
            .settle_awaited(host, correlation_id);
    }
    settled
}

/// Wakes the launcher with a question the launched thread opened, while it is still open.
pub(super) async fn deliver_local_question(
    host: &Host,
    thread_id: &ThreadId,
    launcher_thread_id: &ThreadId,
    correlation_id: &str,
    request: &goat2_contracts::RequestOpened,
) -> bool {
    let open = host.inner.store.fold(thread_id).is_some_and(|fold| {
        fold.open_requests
            .iter()
            .any(|open| open.request_id == request.request_id)
    });
    if !open {
        return true;
    }
    let summary = format!(
        "Request {} needs input: {}",
        request.request_id, request.summary
    );
    let request_hash = format!("{:x}", Sha256::digest(request.request_id.as_str()));
    let legacy_client_request_id = format!("local-question:{correlation_id}:{request_hash}");
    let (client_request_id, legacy_dedupe_key) = match request.run_id.as_ref() {
        Some(run_id) if !run_id.as_str().is_empty() => (
            format!(
                "local-question:{correlation_id}:{}:{request_hash}",
                run_id.as_str()
            ),
            Some(legacy_client_request_id),
        ),
        _ => (legacy_client_request_id, None),
    };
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

/// Appends one GOAT-observed wake to the launcher. True when settled: woken now or before, or
/// the launcher is gone; false when the launcher did not take it.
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
) -> bool {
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
        return true;
    }
    let framed = frame_remote_report_block(
        &local_label,
        correlation_id,
        thread_id.as_str(),
        None,
        status,
        summary,
        OriginReportSource::Runtime,
    );
    let wake = NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::Child {
            thread_id: thread_id.clone(),
        },
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text: framed,
        attachments: Vec::new(),
        mode: None,
        client_request_id,
        model_override: None,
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
    // A completed run end is admitted under the launcher's wake admission lock and checked there,
    // right before it is enqueued: once `thread.unwatch` answered, none reaches the launcher.
    let admission = (status == OriginReportStatus::Completed).then(|| {
        host.inner
            .mesh
            .remote_dispatch()
            .wake_admission(launcher_thread_id)
    });
    let admitted = match &admission {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    if admitted.is_some()
        && host
            .inner
            .mesh
            .remote_dispatch()
            .local_launch_unwatched(thread_id)
    {
        return true;
    }
    host.inner
        .mesh
        .remote_dispatch()
        .pause_point(&format!("local-complete-enqueue:{correlation_id}"))
        .await;
    // Only the decision and the send to the launcher's mailbox hold the admission lock: the
    // actor's answer is awaited after it, so an unwatch never waits on a busy launcher actor.
    let sent = crate::core::commands::ask_send(host, launcher_thread_id, |tx| Msg::Wake(wake, tx));
    drop(admitted);
    let answer = match sent {
        Ok(reply) => reply.await,
        Err(refusal) => Err(refusal),
    };
    match answer {
        Ok(_) => true,
        Err(refusal) => {
            let gone = host.inner.store.card(launcher_thread_id).is_none();
            tracing::warn!(target: "goat2_host_core::mcp::remote_dispatch",
                thread = %thread_id,
                launcher = %launcher_thread_id,
                gone,
                reason = %refusal.message,
                "launcher did not take the GOAT-observed wake"
            );
            gone
        }
    }
}

pub(super) fn active_project_roots(host: &Host) -> Vec<String> {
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

pub(super) async fn fence_caller(
    host: &Host,
    caller: &Caller,
) -> Result<tokio::sync::OwnedMutexGuard<()>, SurfaceResult> {
    host.fence(caller).await.map_err(|e| *e)
}

/// Check caller run liveness under `fence_lock` and immediately release the lock before any remote
/// network RPC, avoiding actor freeze or cross-peer AB-BA deadlock (P0-1).
pub(super) async fn verify_caller_active(
    host: &Host,
    caller: &Caller,
) -> Result<(), SurfaceResult> {
    let _guard = fence_caller(host, caller).await?;
    Ok(())
}

/// The runtime mode a remote send carries as its ceiling: an outside client's token ceiling (none
/// for a read-only token, which may not send), else the calling thread's current mode.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub(super) fn remote_send_ceiling(
    host: &Host,
    caller: &Caller,
) -> Result<RuntimeMode, SurfaceResult> {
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

pub(super) fn status_json(host: &Host, card: ThreadCard) -> Value {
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
