//! Local launcher completion watcher, refusal classification, and wake delivery.

use crate::core::actor::board_wake;
use goat2_host_mcp::launch_lines::{pause_until, read_missed};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use goat2_host_ports::thread_rules::ChildResult;

use super::super::*;
use super::{
    NextWatcherBatch, completion_summary, initial_completion_seq, local_wake_backoff,
    recv_next_batch, run_outcome_status,
};

/// Test-only hook allowing `completion_gate` tests to deterministically inject a `Refusal` on
/// `deliver_local_wake` per watched thread (isolated across parallel tests).
#[cfg(test)]
pub(in crate::mcp::remote_dispatch) type LocalWakeTestHook =
    Arc<dyn Fn(&ThreadId, &str) -> Option<crate::api::Refusal> + Send + Sync>;

#[cfg(test)]
static LOCAL_WAKE_TEST_HOOKS: std::sync::LazyLock<
    std::sync::Mutex<HashMap<ThreadId, LocalWakeTestHook>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

#[cfg(test)]
pub(in crate::mcp::remote_dispatch) struct LocalWakeTestHookGuard(ThreadId);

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
pub(in crate::mcp::remote_dispatch) fn set_local_wake_test_hook(
    thread_id: ThreadId,
    hook: LocalWakeTestHook,
) -> LocalWakeTestHookGuard {
    LOCAL_WAKE_TEST_HOOKS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(thread_id.clone(), hook);
    LocalWakeTestHookGuard(thread_id)
}

fn injected_local_wake_refusal(thread_id: &ThreadId, key: &str) -> Option<crate::api::Refusal> {
    #[cfg(test)]
    {
        LOCAL_WAKE_TEST_HOOKS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(thread_id)
            .cloned()
            .and_then(|hook| hook(thread_id, key))
    }
    #[cfg(not(test))]
    {
        let _ = (thread_id, key);
        None
    }
}

/// Outcome of attempting to deliver one GOAT-observed local wake to a launcher thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::mcp::remote_dispatch) enum LocalWakeOutcome {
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

pub(in crate::mcp::remote_dispatch) fn classify_local_wake_refusal(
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
    let dispatch = host.inner.mesh.remote_dispatch();
    let mut rx = dispatch.lines.watch(&thread_id);
    // As for a remote origin: a new binding starts at the log's end, a restored one resumes where
    // delivery last stood, so a run that ended while this host stopped still wakes the launcher.
    let initial_seq = initial_completion_seq(&host, &thread_id, completion_seq);
    let watched = thread_id.clone();
    let watched_host = host.clone();
    let handle = tokio::spawn(async move {
        let dispatch = watched_host.inner.mesh.remote_dispatch();
        let mut last_seq = initial_seq;
        let mut seen_runs: HashSet<RunId> = HashSet::new();
        // As for a remote origin: the first pass reads from the saved position.
        let mut catch_up = true;
        let mut catch_up_retry_at: Option<tokio::time::Instant> = None;
        let mut catch_up_attempts = 0usize;
        let mut held_retry_at: Option<tokio::time::Instant> = None;
        let mut held_attempts = 0usize;
        let next_retry_at = |attempts: &mut usize| {
            let delay = local_wake_backoff(*attempts);
            *attempts = attempts.saturating_add(1);
            tokio::time::Instant::now() + delay
        };
        loop {
            let lines = if catch_up {
                if let Some(at) = catch_up_retry_at.take()
                    && !pause_until(at, &mut rx).await
                {
                    return;
                }
                catch_up = false;
                let store = &watched_host.inner.store;
                read_missed(store, &watched, last_seq, &rx, local_wake_backoff).await
            } else {
                let wait = match held_retry_at {
                    Some(at) => at.saturating_duration_since(tokio::time::Instant::now()),
                    None => recheck_after(&watched_host, &watched),
                };
                match recv_next_batch(&mut rx, wait).await {
                    NextWatcherBatch::Lines(lines) => lines,
                    NextWatcherBatch::CatchUp => {
                        catch_up = true;
                        continue;
                    }
                    NextWatcherBatch::Closed => break,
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
                                || dispatch.local_launch_unwatched(&watched)) =>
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
                    LocalWakeOutcome::Settled | LocalWakeOutcome::PermanentRefusal => {
                        // Settled or quarantined (permanent refusal): advance `last_seq` and
                        // `completion_seq` so subsequent completions are never blocked forever.
                        if let Some(run_id) = completed_run {
                            seen_runs.insert(run_id);
                        }
                        last_seq = line.seq;
                        dispatch.record_completion_handled(&watched, line.seq);
                        if outcome == LocalWakeOutcome::Settled {
                            catch_up_attempts = 0;
                        } else {
                            let retry_at = next_retry_at(&mut catch_up_attempts);
                            if iter.peek().is_some() {
                                catch_up = true;
                                catch_up_retry_at = Some(retry_at);
                                break;
                            }
                        }
                    }
                    LocalWakeOutcome::TransientRefusal => {
                        // Leave `last_seq`, `seen_runs`, and `completion_seq` untouched so this
                        // entry is retried after exponential backoff (or on the next host start).
                        catch_up = true;
                        catch_up_retry_at = Some(next_retry_at(&mut catch_up_attempts));
                        break;
                    }
                }
            }
            if !catch_up && held_retry_at.is_none_or(|at| tokio::time::Instant::now() >= at) {
                if let Some(held) = due_held_completion(&watched_host, &watched, last_seq) {
                    let clear_held = if dispatch.local_launch_unwatched(&watched) {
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
                                held_retry_at = Some(next_retry_at(&mut held_attempts));
                                false
                            }
                        }
                    };
                    if clear_held {
                        // Sent, permanently refused (quarantined), or unwatched since it was held.
                        held_retry_at = None;
                        held_attempts = 0;
                        dispatch.set_held_completion(&watched, None);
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
    dispatch.register_watcher(thread_id, handle);
}

/// Wakes the launcher with `finished`'s run end.
async fn deliver_local_run_completion(
    host: &Host,
    thread_id: &ThreadId,
    launcher_thread_id: &ThreadId,
    correlation_id: &str,
    finished: &goat2_contracts::RunFinished,
) -> LocalWakeOutcome {
    let dispatch = host.inner.mesh.remote_dispatch();
    // Owner rule (2026-11-28): if a live `thread.wait` already received this run's outcome,
    // skip emitting a duplicate completion wake input to the launcher.
    if dispatch
        .was_local_run_wait_delivered(host, thread_id, &finished.run_id)
        .await
    {
        // The launcher has this launch's result through its wait.
        dispatch.settle_awaited(host, correlation_id);
        return LocalWakeOutcome::Settled;
    }
    let status = run_outcome_status(&finished.outcome);
    let summary = completion_summary(host, thread_id, finished).await;
    // P0-01: a completed run the launcher's board takes is posted there instead of waking it.
    let run = Some(finished.run_id.as_str());
    let result = ChildResult::completed(launcher_thread_id, thread_id, &summary, run);
    if status == OriginReportStatus::Completed && board_wake::route(host, result, false).await {
        dispatch.settle_awaited(host, correlation_id);
        return LocalWakeOutcome::Settled;
    }
    let client_request_id = format!("local-complete:{correlation_id}:{}", finished.run_id);
    dispatch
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
        dispatch.settle_awaited(host, correlation_id);
    }
    outcome
}

/// Wakes the launcher with a question the launched thread opened, while it is still open.
async fn deliver_local_question(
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
async fn deliver_local_wake(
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
    let answer =
        if let Some(refusal) = injected_local_wake_refusal(thread_id, &wake.client_request_id) {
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
