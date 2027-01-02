//! The run watcher that settles a dispatched firing once its run ends. Split out of
//! scheduled_tasks/runner.rs (Wave F).

use goat2_contracts::{ChildResultStatus, NotifiedWork, NotifiedWorkKind, account_move};

use super::*;
use goat2_contracts::inline_marks::strip_inline_marks;

impl Runner {
    #[allow(clippy::too_many_arguments)] // reason: one watcher task owns the firing, its input, run id and both live receivers; a struct would only rename them
    pub(super) fn spawn_run_watcher(
        &self,
        host: &Host,
        firing: WatchedFiring,
        mut input_id: InputId,
        initial_run_id: Option<RunId>,
        mut live_rx: broadcast::Receiver<ThreadLive>,
        mut card_rx: broadcast::Receiver<CardUpdate>,
        active_run_guard: ActiveRunGuard,
    ) {
        let runner = self.clone();
        let watch_host = host.clone();
        let thread_id = firing.thread_id.clone();
        let handle = tokio::spawn(async move {
            let active_guard = active_run_guard;
            let mut tracked_run_id = initial_run_id;

            // An idle card only tells us when to check. It can already describe a
            // later turn, even if we saw this firing's RunStarted.
            let settle_from_store = async |input_id: &InputId, tracked: Option<&RunId>| {
                let log = watch_host.store().clone();
                let providers = watch_host.providers_service();
                providers.failover_decided(&thread_id).await;
                if check_already_settled(log.as_ref(), &thread_id, input_id, tracked).is_none() {
                    return false;
                }
                let thread = thread_id.clone();
                let input = input_id.clone();
                let run = tracked.cloned();
                let recovered = tokio::task::spawn_blocking(move || {
                    recover_settlement(log.as_ref(), &thread, &input, run.as_ref())
                })
                .await;
                let (run_id, outcome) = match recovered {
                    Ok(Ok(Some(end))) => end,
                    Ok(Ok(None)) => return false,
                    Ok(Err(err)) => {
                        tracing::warn!(%err, %thread_id, "failed to read scheduled firing");
                        return false;
                    }
                    Err(err) => {
                        tracing::warn!(%err, %thread_id, "scheduled firing lookup failed");
                        return false;
                    }
                };
                finish_watched_run(
                    &watch_host,
                    &runner,
                    &firing,
                    run_id.as_ref(),
                    outcome,
                )
                .await;
                true
            };
            if settle_from_store(&input_id, tracked_run_id.as_ref()).await {
                return;
            }

            loop {
                if watch_host.is_shutting_down() {
                    return;
                }

                tokio::select! {
                    live = live_rx.recv() => {
                        match live {
                            Ok(ThreadLive::Line(line)) => {
                                match &line.event {
                                    LogEvent::RunStarted(rs)
                                        if tracked_run_id.is_none()
                                            && rs.input_ids.contains(&input_id) =>
                                    {
                                        active_guard.set_run_id(&rs.run_id);
                                        tracked_run_id = Some(rs.run_id.clone());
                                    }
                                    LogEvent::InputDelivered(delivered)
                                        if delivered.input_id == input_id =>
                                    {
                                        if tracked_run_id.is_none() {
                                            active_guard.set_run_id(&delivered.run_id);
                                            tracked_run_id = Some(delivered.run_id.clone());
                                        }
                                        if delivered.outcome == DeliveryOutcome::Refused {
                                            finish_watched_run(
                                                &watch_host,
                                                &runner,
                                                &firing,
                                                tracked_run_id.as_ref(),
                                                FiringOutcome::Failed(
                                                    "scheduled input delivery was refused".into(),
                                                ),
                                            )
                                            .await;
                                            return;
                                        }
                                    }
                                    LogEvent::InputChanged(changed)
                                        if changed.input_id == input_id
                                            && changed.cancelled == Some(true) =>
                                    {
                                        finish_watched_run(
                                            &watch_host,
                                            &runner,
                                            &firing,
                                            tracked_run_id.as_ref(),
                                            FiringOutcome::Cancelled,
                                        )
                                        .await;
                                        return;
                                    }
                                    LogEvent::RunFinished(finished)
                                        if tracked_run_id.as_ref() == Some(&finished.run_id) =>
                                    {
                                        // With another account the firing ends with the run that carries it on.
                                        let ended = (&finished.run_id, &finished.outcome);
                                        let next = watch_host.providers_service().carried_on(
                                            watch_host.store(),
                                            &thread_id,
                                            ended,
                                            Some(&input_id),
                                        );
                                        if let Some(next) = next.await {
                                            input_id = next;
                                            tracked_run_id = None;
                                            continue;
                                        }
                                        let outcome = finish_outcome(finished);
                                        finish_watched_run(
                                            &watch_host,
                                            &runner,
                                            &firing,
                                            Some(&finished.run_id),
                                            outcome,
                                        )
                                        .await;
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                            Ok(_) => {}
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                if settle_from_store(&input_id, tracked_run_id.as_ref()).await {
                                    return;
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                settle_from_store(&input_id, tracked_run_id.as_ref()).await;
                                return;
                            }
                        }
                    }
                    card_ev = card_rx.recv() => {
                        match card_ev {
                            Ok(CardUpdate::Removed { thread_id: removed_tid, .. })
                                if removed_tid == thread_id =>
                            {
                                finish_watched_run(
                                    &watch_host,
                                    &runner,
                                    &firing,
                                    tracked_run_id.as_ref(),
                                    FiringOutcome::Failed("target thread was deleted".into()),
                                )
                                .await;
                                return;
                            }
                            Ok(update) => {
                                let mut cards = update.cards().iter();
                                let Some(card) = cards.find(|card| card.id == thread_id) else {
                                    continue;
                                };
                                if card.active_run_id.is_some()
                                    && tracked_run_id.is_none()
                                    && let Some(fold) = watch_host.store().fold(&thread_id)
                                    && fold.active_run_input_ids.contains(&input_id)
                                {
                                    if let Some(ref rid) = fold.active_run_id {
                                        active_guard.set_run_id(rid);
                                    }
                                    tracked_run_id = fold.active_run_id;
                                }
                                // Lag can hide RunStarted. An idle card also triggers
                                // recovery by input when the run id is still unknown.
                                if card.active_run_id.is_none()
                                    && !matches!(
                                        card.status,
                                        ThreadStatus::Running | ThreadStatus::Queued
                                    )
                                    // A queued card update can predate the run we just saw.
                                    && settle_from_store(&input_id, tracked_run_id.as_ref()).await
                                {
                                    return;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => return,
                        }
                    }
                }
            }
        });
        host.track(&handle);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum FiringOutcome {
    Succeeded,
    Failed(String),
    /// Someone stopped the run: recorded as failed, but nobody has to hear of it.
    Stopped(String),
    Cancelled,
}

fn finish_outcome(finished: &goat2_contracts::RunFinished) -> FiringOutcome {
    if finished.outcome == RunOutcome::Completed {
        return FiringOutcome::Succeeded;
    }
    let reason = finished
        .reason
        .clone()
        .unwrap_or_else(|| format!("run ended with outcome {}", finished.outcome.as_str()));
    if finished.outcome == RunOutcome::Interrupted {
        FiringOutcome::Stopped(reason)
    } else {
        FiringOutcome::Failed(reason)
    }
}

type Settlement = (Option<RunId>, FiringOutcome);

/// Match a known run directly or recover a missed start by input. A queued
/// cancellation has no run. Never borrow the outcome of another firing.
fn recover_settlement(
    store: &dyn goat2_host_store::ThreadStore,
    thread: &ThreadId,
    input: &InputId,
    tracked: Option<&RunId>,
) -> goat2_host_store::StoreResult<Option<Settlement>> {
    let settled = own_settlement(store, thread, input, tracked)?;
    let Some((Some(run), FiringOutcome::Failed(_) | FiringOutcome::Stopped(_))) = &settled else {
        return Ok(settled);
    };
    // The run failed or was stopped. When its thread moved to another account, the firing ends with the run there.
    let lines = store.read_after(thread, 0)?;
    match account_move::carried_on(&lines, run, Some(input)) {
        Some(next) => recover_settlement(store, thread, &next, None),
        None => Ok(settled),
    }
}

fn own_settlement(
    store: &dyn goat2_host_store::ThreadStore,
    thread: &ThreadId,
    input: &InputId,
    tracked: Option<&RunId>,
) -> goat2_host_store::StoreResult<Option<Settlement>> {
    use goat2_host_ports::scheduled_tasks::run_log::RUN_READ_PAGE;
    let Some(head) = store.last_seq(thread) else {
        return Ok(Some((
            tracked.cloned(),
            FiringOutcome::Failed("target thread was deleted".into()),
        )));
    };
    let mut before = head.saturating_add(1);
    // Runs on one thread do not overlap. Scanning backwards, the last finish
    // seen before the matching start must belong to that start.
    let mut finished = None;
    loop {
        let (lines, more, first) = store.read_page_cursor(thread, before, RUN_READ_PAGE)?;
        for line in lines.into_iter().rev() {
            let run = match line.event {
                LogEvent::RunFinished(end) => {
                    let outcome = finish_outcome(&end);
                    if tracked == Some(&end.run_id) {
                        return Ok(Some((Some(end.run_id), outcome)));
                    }
                    finished = Some((Some(end.run_id), outcome));
                    continue;
                }
                LogEvent::InputChanged(c) if &c.input_id == input && c.cancelled == Some(true) => {
                    return Ok(Some((None, FiringOutcome::Cancelled)));
                }
                LogEvent::RunStarted(start) if start.input_ids.contains(input) => start.run_id,
                LogEvent::InputDelivered(d) if &d.input_id == input => {
                    if d.outcome == DeliveryOutcome::Refused {
                        return Ok(Some((
                            Some(d.run_id),
                            FiringOutcome::Failed("scheduled input delivery was refused".into()),
                        )));
                    }
                    d.run_id
                }
                LogEvent::InputAccepted(a) if &a.input_id == input => return Ok(None),
                _ => continue,
            };
            return Ok(finished
                .filter(|(id, _)| id.as_ref() == Some(&run) && tracked.is_none_or(|r| r == &run)));
        }
        let Some(next) = first.filter(|seq| more && *seq < before) else {
            return Ok(None);
        };
        before = next;
    }
}

/// Tells the person's phone how a firing ended, when the thread it belongs to still exists.
pub(super) fn ring_routine(host: &Host, thread: &ThreadId, end: RoutineEnd<'_>) {
    if let (Some(doorbell), Some(card)) = (host.doorbell(), host.store().card(thread)) {
        // A firing that never started wrote nothing to the thread, so reading the thread says nothing about it: 0 goes by
        // time.
        let seq = match end.run_id {
            Some(_) => host.store().last_seq(thread).unwrap_or(card.applied_seq),
            None => 0,
        };
        ring_for_routine(doorbell, &card, end, seq);
    }
}

async fn finish_watched_run(
    host: &Host,
    runner: &Runner,
    firing: &WatchedFiring,
    run_id: Option<&RunId>,
    outcome: FiringOutcome,
) {
    let succeeded = outcome == FiringOutcome::Succeeded;
    let cancelled = outcome == FiringOutcome::Cancelled;
    let stopped = matches!(outcome, FiringOutcome::Stopped(_));
    let error = match outcome {
        FiringOutcome::Succeeded => None,
        FiringOutcome::Failed(reason) | FiringOutcome::Stopped(reason) => Some(reason),
        FiringOutcome::Cancelled => Some("scheduled input was cancelled".into()),
    };
    let thread_id = &firing.thread_id;
    let task_id = firing.task_id.as_str();
    let firing_id = firing.firing_id.as_str();
    // The actor publishes RunFinished while still holding this fence. Let the Bot guard
    // deliver its result first, then keep the check and fallback together (including
    // when several firings shared one run). Never hold the fence over schedule storage.
    let bot = host.is_bot_conversation(thread_id);
    let fence = if bot {
        Some(host.fence_lock(thread_id).lock_owned().await)
    } else {
        None
    };
    let (reply_text, already_notified) = read_run_reply_and_notified(host, thread_id, run_id).await;
    let visible = reply_text.as_deref().and_then(|text| {
        if bot {
            goat2_host_kit::push::silence::visible_bot_reply(text)
        } else {
            Some(std::borrow::Cow::Borrowed(text))
        }
    });
    let nothing_to_do = succeeded
        && (reply_text.as_deref().is_some_and(|t| !t.trim().is_empty()) && visible.is_none()
            || visible.as_deref().is_some_and(quiet::is_silent_reply));
    let withheld =
        bot && run_id.is_some_and(|id| host.scheduled_tasks().bot_result_withheld(firing_id, id));
    let notify = !cancelled
        && !nothing_to_do
        && !withheld
        && should_notify_for_run(firing.notification_policy, succeeded, visible.as_deref());
    let notification_suppressed = Some(!notify);

    if notify && !already_notified && host.store().card(thread_id).is_some() {
        let reply = visible.as_deref().map(str::trim).filter(|s| !s.is_empty());
        // The run's own answer is a message. Only the lines written here name the task.
        let work = (!succeeded || reply.is_none()).then(|| NotifiedWork {
            kind: NotifiedWorkKind::Schedule,
            title: firing.task_title.clone(),
            state: if succeeded {
                ChildResultStatus::Completed
            } else {
                ChildResultStatus::Failed
            },
            thread_id: None,
            run_id: run_id.cloned(),
            task_id: Some(task_id.to_string()),
        });
        let text = if succeeded {
            reply
                .map(|s| {
                    if bot {
                        s.to_owned()
                    } else {
                        clamp_chars(&strip_inline_marks(s), 400)
                    }
                })
                .unwrap_or_else(|| format!("Scheduled task '{}' completed.", firing.task_title))
        } else {
            let reason = error.as_deref().unwrap_or("run failed");
            clamp_chars(
                &format!("Scheduled task '{}' failed: {reason}", firing.task_title),
                400,
            )
        };
        let event = LogEvent::UserNotified(UserNotified {
            work,
            stall: None,
            webhook: None,
            run_id: run_id.cloned(),
            kind: NotifyKind::Result,
            text,
            source: Some(NotificationSource::Fallback),
        });
        if let Err(err) = host.append(thread_id, vec![event]) {
            tracing::warn!(
                task_id,
                firing_id,
                thread = %thread_id,
                %err,
                "failed to append scheduled task notification event"
            );
        }
    }
    drop(fence);
    if notify && !stopped {
        let result = match &error {
            Some(reason) => Err(reason.as_str()),
            None => Ok(visible.as_deref()),
        };
        let end = RoutineEnd {
            title: &firing.task_title,
            run_id,
            result,
            important_updates: firing.notification_policy
                == StoredNotificationPolicy::ImportantUpdates,
        };
        ring_routine(host, thread_id, end);
    }
    if nothing_to_do {
        quiet::keep_read_after_silent_run(host, thread_id, firing_id, run_id).await;
    }

    let finished_at_ms = runner.now_ms();
    let counts_as_failure = !succeeded && !cancelled && !stopped;
    let settlement_outcome = {
        let mut guard = runner.store().lock().unwrap_or_else(|p| p.into_inner());
        let outcome = match guard.record_run_settled(
            task_id,
            firing_id,
            run_id.map(RunId::as_str),
            RunSettlement {
                succeeded,
                nothing_to_do,
                finished_at_ms,
                error,
                notification_suppressed,
                counts_as_failure,
            },
        ) {
            Ok(outcome) => outcome,
            Err(err) => {
                tracing::warn!(task_id, firing_id, %err, "failed to record scheduled task run completion");
                goat2_host_ports::scheduled_tasks::SettlementOutcome::default()
            }
        };
        if !succeeded && !cancelled && firing.automatic {
            let (schedule, timing) = &firing.fired_with;
            quiet::apply_failure_backoff(&mut guard, task_id, finished_at_ms, (schedule, timing));
        }
        outcome
    };
    runner.handle_settlement_effects(host, task_id, finished_at_ms, &settlement_outcome);
}

pub(super) async fn read_run_reply_and_notified(
    host: &Host,
    thread_id: &ThreadId,
    run_id: Option<&RunId>,
) -> (Option<String>, bool) {
    let Some(rid) = run_id.cloned() else {
        return (None, false);
    };
    let thread_store = host.store().clone();
    let tid = thread_id.clone();
    tokio::task::spawn_blocking(move || run_reply_and_notified(thread_store.as_ref(), &tid, &rid))
        .await
        .unwrap_or((None, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ThreadStore;
    use crate::test_store::{Counting, created, filler};
    use goat2_contracts::{RunFinished, RunStarted};

    #[test]
    fn missed_start_recovers_the_firing_even_after_a_later_run() {
        let dir = tempfile::tempdir().unwrap();
        let store = Counting::open(dir.path());
        let thread = ThreadId::new("thread");
        store.create(&thread, created()).unwrap();
        let start = |name: &str| {
            LogEvent::RunStarted(RunStarted {
                run_id: RunId::new(name),
                input_ids: vec![InputId::new(name)],
                generation: 1,
                engine_ref: None,
            })
        };
        let finish = |name: &str, outcome| {
            LogEvent::RunFinished(RunFinished {
                run_id: RunId::new(name),
                outcome,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            })
        };
        store.append(&thread, vec![start("routine")]).unwrap();
        for chunk in filler(300).chunks(100) {
            store.append(&thread, chunk.to_vec()).unwrap();
        }
        store
            .append(
                &thread,
                vec![
                    finish("routine", RunOutcome::Completed),
                    start("later"),
                    finish("later", RunOutcome::Failed),
                ],
            )
            .unwrap();
        let known = RunId::new("routine");
        for tracked in [Some(&known), None] {
            assert_eq!(
                recover_settlement(&store, &thread, &InputId::new("routine"), tracked).unwrap(),
                Some((Some(known.clone()), FiringOutcome::Succeeded)),
                "a later failure must not turn the scheduled success into a retry"
            );
        }
        let queued = InputId::new("queued");
        assert!(
            recover_settlement(&store, &thread, &queued, None)
                .unwrap()
                .is_none()
        );
        store
            .append(
                &thread,
                vec![
                    start("success"),
                    finish("success", RunOutcome::Completed),
                    LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                        input_id: queued.clone(),
                        from: InputSource::System,
                        mode: InputMode::Followup,
                        text: "Report".into(),
                        attachments: vec![],
                        context_records: vec![],
                        client_request_id: "fire_queued".into(),
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        kind: None,
                        source: None,
                        request_hash: None,
                        starts_run: false,
                        model_override: None,
                        quoted_message: None,
                        trigger: None,
                    }),
                    LogEvent::InputChanged(goat2_contracts::InputChanged {
                        input_id: queued.clone(),
                        text: None,
                        mode: None,
                        cancelled: Some(true),
                        position: None,
                        starts_run: None,
                    }),
                ],
            )
            .unwrap();
        assert_eq!(
            recover_settlement(&store, &thread, &queued, None).unwrap(),
            Some((None, FiringOutcome::Cancelled))
        );
    }
}
